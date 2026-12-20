use super::{ArchiveSource, Entry, EntryKind};
use anyhow::{Context, Result, bail, ensure};
use std::collections::HashSet;
use std::io::{self, Read, Seek, SeekFrom};

const SECTOR: u64 = 2048;
const START: u64 = 16 * SECTOR;

pub(crate) struct IsoArchive {
    source: ArchiveSource,
    pub(super) entries: Vec<Entry>,
    offsets: Vec<u64>,
}

pub(crate) fn is_iso(source: &mut ArchiveSource) -> Result<bool> {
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

fn read_primary(source: &mut ArchiveSource) -> Result<(u64, u64, u64)> {
    let mut sector = [0; SECTOR as usize];
    let mut primary = None;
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
                ensure!(primary.is_none(), "Unsupported ISO9660 volume geometry");
                primary = Some(primary_geometry(&sector, source.length())?);
            }
            255 => return primary.context("No ISO9660 primary descriptor"),
            0 | 2 | 3 => {}
            _ => bail!("Unsupported ISO9660 volume descriptor"),
        }
    }
    bail!("Missing ISO9660 descriptor terminator")
}

fn primary_geometry(sector: &[u8; SECTOR as usize], length: u64) -> Result<(u64, u64, u64)> {
    ensure!(
        both16(&sector[128..132])? == SECTOR as u16
            && both16(&sector[120..124])? == 1
            && both16(&sector[124..128])? == 1,
        "Unsupported ISO9660 volume geometry"
    );
    let volume = both32(&sector[80..88])? * SECTOR;
    ensure!(
        (START + SECTOR..=length).contains(&volume),
        "Truncated ISO9660 volume"
    );
    let len = usize::from(sector[156]);
    let root = record(&sector[156..156 + len], volume)?;
    ensure!(root.dir && root.name == [0], "Invalid ISO9660 root record");
    Ok((volume, root.offset, root.size))
}

struct Directory {
    offset: u64,
    size: u64,
    prefix: String,
    depth: usize,
}

#[derive(Default)]
struct Index {
    entries: Vec<Entry>,
    offsets: Vec<u64>,
    pending: Vec<Directory>,
    directories: HashSet<u64>,
    names: HashSet<String>,
    directory_bytes: u64,
    name_bytes: usize,
}

impl Index {
    fn read_directory(
        &mut self,
        source: &mut ArchiveSource,
        dir: Directory,
        volume: u64,
    ) -> Result<()> {
        ensure!(
            dir.depth <= 64
                && dir.size > 0
                && dir.size % SECTOR == 0
                && self.directories.insert(dir.offset),
            "Invalid, repeated or overly deep ISO9660 directory"
        );
        self.directory_bytes += dir.size;
        ensure!(
            self.directory_bytes <= 64 * 1024 * 1024,
            "ISO9660 directory data limit exceeded"
        );
        source.seek(SeekFrom::Start(dir.offset))?;
        let mut sector = [0; SECTOR as usize];
        for _ in 0..dir.size / SECTOR {
            source.read_exact(&mut sector)?;
            self.read_sector(&sector, &dir, volume)?;
        }
        Ok(())
    }

    fn read_sector(&mut self, mut sector: &[u8], dir: &Directory, volume: u64) -> Result<()> {
        while let Some(&len) = sector.first().filter(|&&len| len != 0) {
            let size = usize::from(len);
            ensure!(
                size <= sector.len(),
                "ISO9660 record crosses a sector boundary"
            );
            let r = record(&sector[..size], volume)?;
            sector = &sector[size..];
            check_system(r.system, r.dir)?;
            if !matches!(r.name, [0] | [1]) {
                self.add_member(r, dir)?;
            }
        }
        Ok(())
    }

    fn add_member(&mut self, r: Record<'_>, dir: &Directory) -> Result<()> {
        let name = member_name(&r)?;
        let path = if dir.prefix.is_empty() {
            name.to_owned()
        } else {
            format!("{}/{name}", dir.prefix)
        };
        self.name_bytes += path.len();
        ensure!(
            self.entries.len() < 200_000
                && self.name_bytes <= 16 * 1024 * 1024
                && self.names.insert(path.clone()),
            "ISO9660 name limit or duplicate member"
        );
        let (kind, size) = if r.dir {
            self.pending.push(Directory {
                offset: r.offset,
                size: r.size,
                prefix: path.clone(),
                depth: dir.depth + 1,
            });
            (EntryKind::Directory, 0)
        } else {
            (EntryKind::File, r.size)
        };
        self.entries.push(Entry {
            name: path,
            kind,
            size,
            has_stream: !r.dir,
            metadata: Default::default(),
        });
        self.offsets.push(r.offset);
        Ok(())
    }
}

fn member_name<'a>(r: &Record<'a>) -> Result<&'a str> {
    let name = std::str::from_utf8(r.name).context("ISO9660 name is not UTF-8")?;
    ensure!(
        name.bytes()
            .all(|b| (b' '..=b'~').contains(&b) && !b"/\\:".contains(&b)),
        "Invalid ISO9660 name"
    );
    let name = if !r.dir {
        name.rsplit_once(';')
            .filter(|(_, suffix)| !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()))
            .map_or(name, |(part, _)| part)
            .trim_end_matches('.')
    } else {
        name
    };
    ensure!(!["", ".", ".."].contains(&name), "Invalid ISO9660 name");
    Ok(name)
}

impl IsoArchive {
    pub(crate) fn open(mut source: ArchiveSource) -> Result<Self> {
        let (volume, offset, size) = read_primary(&mut source)?;
        let mut index = Index::default();
        index.pending.push(Directory {
            offset,
            size,
            prefix: String::new(),
            depth: 0,
        });
        while let Some(dir) = index.pending.pop() {
            index.read_directory(&mut source, dir, volume)?;
        }
        Ok(Self {
            source,
            entries: index.entries,
            offsets: index.offsets,
        })
    }

    pub(crate) fn process(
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
