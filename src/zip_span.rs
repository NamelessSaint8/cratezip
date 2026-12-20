use anyhow::{Context, Result, ensure};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const END: &[u8] = b"PK\x05\x06";
const CENTRAL: &[u8] = b"PK\x01\x02";
const LOCAL: &[u8] = b"PK\x03\x04";

pub(crate) struct Span {
    disks: Vec<Disk>,
    active: Option<(usize, BufReader<File>)>,
    length: u64,
    position: u64,
    patches: BTreeMap<u64, Vec<u8>>,
}

struct Disk {
    path: PathBuf,
    start: u64,
    end: u64,
}

struct EndRecord {
    disk: u16,
    cd_disk: u16,
    cd_entries: u16,
    cd_size: u32,
    cd_offset: u32,
    position: u64,
}

impl EndRecord {
    fn read(path: &Path, selected: Option<u16>) -> Result<Option<Self>> {
        let mut tail = File::open(path)?;
        let last_size = tail.metadata()?.len();
        let len = last_size.min(65_557);
        let tail_start = last_size - len;
        tail.seek(SeekFrom::Start(tail_start))?;
        let mut bytes = vec![0; len as usize];
        tail.read_exact(&mut bytes)?;
        let end = (0..bytes.len().saturating_sub(21)).rev().find(|&i| {
            bytes[i..].starts_with(END) && i + 22 + u16_at(&bytes[i..], 20) as usize == bytes.len()
        });
        let Some(end) = end else {
            ensure!(
                selected.is_none(),
                "Cannot find classic ZIP end record in final disk"
            );
            return Ok(None);
        };
        let data = &bytes[end..];
        let record = Self {
            disk: u16_at(data, 4),
            cd_disk: u16_at(data, 6),
            cd_entries: u16_at(data, 10),
            cd_size: u32_at(data, 12),
            cd_offset: u32_at(data, 16),
            position: tail_start + end as u64,
        };
        if record.disk == 0 && selected.is_none() {
            return Ok(None);
        }
        ensure!(
            ![record.disk, record.cd_disk, record.cd_entries].contains(&u16::MAX)
                && ![record.cd_size, record.cd_offset].contains(&u32::MAX),
            "Spanned ZIP64 is not supported"
        );
        ensure!(
            (1..=4096).contains(&record.disk) && record.cd_disk <= record.disk,
            "Invalid classic ZIP disk metadata"
        );
        ensure!(
            selected.is_none_or(|n| n <= record.disk),
            "Selected part is outside the ZIP disk set"
        );
        Ok(Some(record))
    }
}

impl Span {
    pub(crate) fn open(path: &Path) -> Result<Option<(Self, usize, u64)>> {
        let Some((stem, suffix)) = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|name| name.rsplit_once('.'))
        else {
            return Ok(None);
        };
        let selected = disk_number(suffix);
        if selected.is_none() && !suffix.eq_ignore_ascii_case("zip") {
            return Ok(None);
        }
        let (final_path, mut parts) = if let Some(number) = selected {
            let (parts, mut finals) = siblings(path, stem)?;
            ensure!(finals.len() == 1, "Expected one final .zip disk for {stem}");
            ensure!(
                parts
                    .get(&number)
                    .is_some_and(|p| p.file_name() == path.file_name()),
                "Selected ZIP disk does not exist"
            );
            (finals.remove(0), parts)
        } else {
            (path.to_owned(), BTreeMap::new())
        };
        let Some(end) = EndRecord::read(&final_path, selected)? else {
            return Ok(None);
        };
        if selected.is_none() {
            parts = siblings(path, stem)?.0;
        }
        let mut span = Self {
            disks: Vec::new(),
            active: None,
            length: 0,
            position: 0,
            patches: BTreeMap::new(),
        };
        for number in 1..=end.disk {
            let part = parts
                .remove(&number)
                .with_context(|| format!("Missing ZIP disk .z{number:02}"))?;
            span.append(part)?;
        }
        ensure!(parts.is_empty(), "Unexpected extra ZIP disk");
        span.append(final_path)?;
        span.normalize_directory(&end)?;
        span.position = 0;
        let length = span.length;
        Ok(Some((span, usize::from(end.disk) + 1, length)))
    }

    fn normalize_directory(&mut self, end: &EndRecord) -> Result<()> {
        // The locator can be present even when all classic fields fit.
        let end_pos = self.disks[end.disk as usize].start + end.position;
        if end_pos >= 20 {
            self.seek(SeekFrom::Start(end_pos - 20))?;
            let mut marker = [0; 4];
            self.read_exact(&mut marker)?;
            ensure!(&marker != b"PK\x06\x07", "Spanned ZIP64 is not supported");
        }
        let cd_start = self.absolute(end.cd_disk, end.cd_offset)?;
        ensure!(
            cd_start.checked_add(end.cd_size.into()) == Some(end_pos),
            "Unexpected classic ZIP central directory layout"
        );
        let mut pos = cd_start;
        for _ in 0..end.cd_entries {
            ensure!(
                pos.checked_add(46).is_some_and(|v| v <= end_pos),
                "Truncated ZIP directory"
            );
            pos = self.normalize_member(pos, cd_start)?;
        }
        ensure!(
            pos == end_pos,
            "ZIP central directory entry count does not match"
        );
        let dir_offset = u32::try_from(cd_start)
            .context("Classic ZIP spans larger than 4 GiB require ZIP64 support")?;
        let mut end_patch = vec![0; 4];
        end_patch.extend_from_slice(&end.cd_entries.to_le_bytes());
        end_patch.extend_from_slice(&end.cd_entries.to_le_bytes());
        end_patch.extend_from_slice(&end.cd_size.to_le_bytes());
        end_patch.extend_from_slice(&dir_offset.to_le_bytes());
        self.patches.insert(end_pos + 4, end_patch);
        Ok(())
    }

    fn normalize_member(&mut self, pos: u64, cd_start: u64) -> Result<u64> {
        self.seek(SeekFrom::Start(pos))?;
        let mut header = [0; 46];
        self.read_exact(&mut header)?;
        ensure!(header.starts_with(CENTRAL), "Invalid ZIP central header");
        let local_offset = u32_at(&header, 42);
        let local_disk = u16_at(&header, 34);
        ensure!(
            local_disk != u16::MAX
                && ![local_offset, u32_at(&header, 20), u32_at(&header, 24)].contains(&u32::MAX),
            "Spanned ZIP64 is not supported"
        );
        let local_pos = self.absolute(local_disk, local_offset)?;
        ensure!(
            local_pos.checked_add(4).is_some_and(|v| v <= cd_start),
            "ZIP local header is outside the data area"
        );
        self.seek(SeekFrom::Start(local_pos))?;
        let mut local = [0; 4];
        self.read_exact(&mut local)?;
        ensure!(
            local.starts_with(LOCAL),
            "ZIP disk or member offset does not match"
        );
        let normalized = u32::try_from(local_pos)
            .context("Classic ZIP spans larger than 4 GiB require ZIP64 support")?;
        self.patches.insert(pos + 34, 0u16.to_le_bytes().to_vec());
        self.patches
            .insert(pos + 42, normalized.to_le_bytes().to_vec());
        Ok(pos
            + 46
            + u64::from(u16_at(&header, 28))
            + u64::from(u16_at(&header, 30))
            + u64::from(u16_at(&header, 32)))
    }

    fn append(&mut self, path: PathBuf) -> Result<()> {
        let meta = fs::metadata(&path)?;
        ensure!(
            meta.is_file() && meta.len() > 0,
            "ZIP disk must be a nonempty regular file"
        );
        let start = self.length;
        self.length = start
            .checked_add(meta.len())
            .context("ZIP disk set too large")?;
        self.disks.push(Disk {
            path,
            start,
            end: self.length,
        });
        Ok(())
    }

    fn absolute(&self, disk: u16, offset: u32) -> Result<u64> {
        let part = self
            .disks
            .get(disk as usize)
            .context("ZIP entry references a nonexistent disk")?;
        ensure!(
            u64::from(offset) < part.end - part.start,
            "ZIP entry offset is outside its disk"
        );
        Ok(part.start + u64::from(offset))
    }
}

fn siblings(path: &Path, stem: &str) -> Result<(BTreeMap<u16, PathBuf>, Vec<PathBuf>)> {
    let dir = crate::split::parent_dir(path);
    let mut parts = BTreeMap::new();
    let mut finals = Vec::new();
    for sibling in fs::read_dir(dir)? {
        let sibling = sibling?;
        let name = sibling.file_name();
        let Some((base, ext)) = name.to_str().and_then(|n| n.rsplit_once('.')) else {
            continue;
        };
        if base != stem {
            continue;
        }
        if ext.eq_ignore_ascii_case("zip") {
            finals.push(sibling.path());
            continue;
        }
        if let Some(number) = disk_number(ext) {
            ensure!(
                parts.insert(number, sibling.path()).is_none(),
                "Duplicate ZIP disk {number}"
            );
        }
    }
    Ok((parts, finals))
}

fn disk_number(ext: &str) -> Option<u16> {
    let digits = ext.strip_prefix(['z', 'Z'])?;
    if !(2..=4).contains(&digits.len()) || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let value = digits.parse().ok()?;
    (value > 0).then_some(value)
}

fn u16_at(data: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([data[offset], data[offset + 1]])
}

fn u32_at(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap())
}

impl Read for Span {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || self.position >= self.length {
            return Ok(0);
        }
        let index = self.disks.partition_point(|d| d.end <= self.position);
        let disk = &self.disks[index];
        if self.active.as_ref().is_none_or(|(i, _)| *i != index) {
            self.active = Some((
                index,
                BufReader::with_capacity(128 * 1024, File::open(&disk.path)?),
            ));
        }
        let (_, reader) = self.active.as_mut().unwrap();
        let len = usize::try_from((disk.end - self.position).min(buf.len() as u64)).unwrap();
        let offset = self.position - disk.start;
        if reader.stream_position()? != offset {
            reader.seek(SeekFrom::Start(offset))?;
        }
        let n = reader.read(&mut buf[..len])?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "ZIP disk was truncated",
            ));
        }
        let start = self.position;
        let end = start + n as u64;
        for (&pos, patch) in self.patches.range(start.saturating_sub(15)..end) {
            let from = start.max(pos);
            let to = end.min(pos + patch.len() as u64);
            if from < to {
                buf[(from - start) as usize..(to - start) as usize]
                    .copy_from_slice(&patch[(from - pos) as usize..(to - pos) as usize]);
            }
        }
        self.position = end;
        Ok(n)
    }
}

impl Seek for Span {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        self.position = match from {
            SeekFrom::Start(pos) => Some(pos),
            SeekFrom::Current(offset) => self.position.checked_add_signed(offset),
            SeekFrom::End(offset) => self.length.checked_add_signed(offset),
        }
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Invalid ZIP seek"))?;
        Ok(self.position)
    }
}
