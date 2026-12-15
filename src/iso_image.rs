use super::{ArchiveSource, Entry, EntryKind};
use anyhow::{Context, Result, bail, ensure};
use std::collections::HashSet;
use std::io::{self, Read, Seek, SeekFrom};

const SECTOR: u64 = 2048;
const START: u64 = 16 * SECTOR;

pub(super) struct IsoArchive {
    source: ArchiveSource,
    pub(super) entries: Vec<Entry>,
    offsets: Vec<u64>,
}

pub(super) fn is_iso(source: &mut ArchiveSource) -> Result<bool> {
    if source.length() < START + SECTOR {
        return Ok(false);
    }
    source.seek(SeekFrom::Start(START))?;
    let mut magic = [0; 7];
    source.read_exact(&mut magic)?;
    source.seek(SeekFrom::Start(0))?;
    Ok(magic[1..] == *b"CD001\x01")
}

fn both32(bytes: &[u8]) -> Result<u64> {
    let a = u32::from_le_bytes(bytes[..4].try_into()?);
    let b = u32::from_be_bytes(bytes[4..8].try_into()?);
    ensure!(a == b, "ISO9660 byte-order copies disagree");
    Ok(a.into())
}

fn both16(bytes: &[u8]) -> Result<u16> {
    let a = u16::from_le_bytes(bytes[..2].try_into()?);
    let b = u16::from_be_bytes(bytes[2..4].try_into()?);
    ensure!(a == b, "ISO9660 byte-order copies disagree");
    Ok(a)
}

struct Record<'a> {
    offset: u64,
    size: u64,
    dir: bool,
    name: &'a [u8],
    system: &'a [u8],
}

fn record(data: &[u8], volume: u64) -> Result<Record<'_>> {
    ensure!(data.len() >= 34, "Short ISO9660 directory record");
    ensure!(
        data[26] == 0 && data[27] == 0 && data[25] & 0x80 == 0,
        "Interleaved and multi-extent ISO9660 members are not supported"
    );
    ensure!(
        both16(&data[28..32])? == 1,
        "ISO9660 volume sets are not supported"
    );
    let offset = (both32(&data[2..10])? + u64::from(data[1])) * SECTOR;
    let size = both32(&data[10..18])?;
    ensure!(
        offset <= volume && size <= volume - offset,
        "ISO9660 member exceeds volume size"
    );
    let n = usize::from(data[32]);
    let end = 33 + n;
    let system = end + usize::from(n % 2 == 0);
    ensure!(
        n > 0 && system <= data.len(),
        "Truncated ISO9660 member name"
    );
    Ok(Record {
        offset,
        size,
        dir: data[25] & 2 != 0,
        name: &data[33..end],
        system: &data[system..],
    })
}

// Finder's ISO producer adds SUSP and POSIX metadata even to plain images.
// Ignore benign attribute records but fail closed on alternate names, links,
// relocated directories and continuation areas rather than guessing.
fn check_system(mut bytes: &[u8], dir: bool) -> Result<()> {
    while bytes.iter().any(|&byte| byte != 0) {
        ensure!(bytes.len() >= 4, "Truncated ISO9660 system-use record");
        let len = usize::from(bytes[2]);
        ensure!(
            len >= 4 && len <= bytes.len(),
            "Invalid ISO9660 system-use record"
        );
        match &bytes[..2] {
            b"ST" => {
                ensure!(
                    bytes[len..].iter().all(|&b| b == 0),
                    "Data after SUSP terminator"
                );
                break;
            }
            b"SP" | b"ER" | b"AA" | b"TF" | b"RR" | b"PD" => (),
            b"PX" => {
                ensure!(len >= 12, "Short ISO9660 POSIX attribute record");
                let mode = both32(&bytes[4..12])? & 0o170000;
                ensure!(
                    mode == if dir { 0o040000 } else { 0o100000 },
                    "ISO9660 special files are not supported"
                );
            }
            _ => bail!("Unsupported ISO9660 system-use record or Rock Ridge feature"),
        }
        bytes = &bytes[len..];
    }
    Ok(())
}

impl IsoArchive {
    pub(super) fn open(mut source: ArchiveSource) -> Result<Self> {
        let mut sector = [0; SECTOR as usize];
        let mut primary = None;
        let mut terminated = false;
        source.seek(SeekFrom::Start(START))?;
        for _ in 0..64 {
            source
                .read_exact(&mut sector)
                .context("Read ISO9660 volume descriptor")?;
            ensure!(
                sector[1..7] == *b"CD001\x01",
                "Invalid ISO9660 volume descriptor"
            );
            match sector[0] {
                1 => {
                    ensure!(
                        primary.is_none()
                            && both16(&sector[128..132])? == SECTOR as u16
                            && both16(&sector[120..124])? == 1
                            && both16(&sector[124..128])? == 1,
                        "Unsupported ISO9660 volume geometry"
                    );
                    let volume = both32(&sector[80..88])? * SECTOR;
                    ensure!(
                        volume >= START + SECTOR && volume <= source.length(),
                        "Truncated ISO9660 volume"
                    );
                    let len = usize::from(sector[156]);
                    let root = record(&sector[156..156 + len], volume)?;
                    ensure!(root.dir && root.name == [0], "Invalid ISO9660 root record");
                    primary = Some((volume, root.offset, root.size));
                }
                255 => {
                    terminated = true;
                    break;
                }
                0 | 2 | 3 => {}
                _ => bail!("Unsupported ISO9660 volume descriptor"),
            }
        }
        ensure!(terminated, "Missing ISO9660 descriptor terminator");
        let (volume, root_offset, root_size) = primary.context("No ISO9660 primary descriptor")?;
        let mut entries = Vec::new();
        let mut offsets = Vec::new();
        let mut pending = vec![(root_offset, root_size, String::new(), 0usize)];
        let mut directories = HashSet::new();
        let mut names = HashSet::new();
        let mut directory_bytes = 0;
        let mut name_bytes = 0;
        while let Some((offset, size, prefix, depth)) = pending.pop() {
            ensure!(
                depth <= 64 && size > 0 && size % SECTOR == 0 && directories.insert(offset),
                "Invalid, repeated or overly deep ISO9660 directory"
            );
            directory_bytes += size;
            ensure!(
                directory_bytes <= 64 * 1024 * 1024,
                "ISO9660 directory data limit exceeded"
            );
            source.seek(SeekFrom::Start(offset))?;
            for _ in 0..size / SECTOR {
                source.read_exact(&mut sector)?;
                let mut index = 0;
                while index < sector.len() && sector[index] != 0 {
                    let end = index + usize::from(sector[index]);
                    ensure!(
                        end <= sector.len(),
                        "ISO9660 record crosses a sector boundary"
                    );
                    let r = record(&sector[index..end], volume)?;
                    index = end;
                    check_system(r.system, r.dir)?;
                    if r.name == [0] || r.name == [1] {
                        continue;
                    }
                    let name = std::str::from_utf8(r.name).context("ISO9660 name is not UTF-8")?;
                    ensure!(
                        name.is_ascii()
                            && !name.contains(['/', '\\', ':'])
                            && !name.chars().any(char::is_control),
                        "Invalid ISO9660 name"
                    );
                    let name = if !r.dir {
                        name.rsplit_once(';')
                            .filter(|(_, suffix)| {
                                !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit())
                            })
                            .map_or(name, |(part, _)| part)
                            .trim_end_matches('.')
                    } else {
                        name
                    };
                    ensure!(
                        !name.is_empty() && name != "." && name != "..",
                        "Invalid ISO9660 name"
                    );
                    let path = if prefix.is_empty() {
                        name.to_owned()
                    } else {
                        format!("{prefix}/{name}")
                    };
                    name_bytes += path.len();
                    ensure!(
                        entries.len() < 200_000
                            && name_bytes <= 16 * 1024 * 1024
                            && names.insert(path.clone()),
                        "ISO9660 name limit or duplicate member"
                    );
                    if r.dir {
                        pending.push((r.offset, r.size, path.clone(), depth + 1));
                    }
                    entries.push(Entry {
                        name: path,
                        kind: if r.dir {
                            EntryKind::Directory
                        } else {
                            EntryKind::File
                        },
                        size: if r.dir { 0 } else { r.size },
                        has_stream: !r.dir,
                        metadata: Default::default(),
                    });
                    offsets.push(r.offset);
                }
            }
        }
        Ok(Self {
            source,
            entries,
            offsets,
        })
    }

    pub(super) fn process(
        &mut self,
        mut visit: impl FnMut(&Entry, &mut dyn Read) -> Result<()>,
    ) -> Result<usize> {
        for (entry, offset) in self.entries.iter().zip(&self.offsets) {
            if entry.kind == EntryKind::Directory {
                visit(entry, &mut io::empty())?;
            } else {
                self.source.seek(SeekFrom::Start(*offset))?;
                let mut member = (&mut self.source).take(entry.size);
                visit(entry, &mut member)?;
                io::copy(&mut member, &mut io::sink())?;
                ensure!(member.limit() == 0, "Truncated ISO9660 member");
            }
        }
        Ok(self.entries.len())
    }
}
