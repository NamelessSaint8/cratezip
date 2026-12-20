use super::{ArchiveSource, Entry, EntryKind, Format};
use anyhow::{Context, Result, ensure};
use backhand::{FilesystemReader, InnerNode};
use std::collections::HashSet;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::{Component, Path};

pub(crate) struct SquashArchive {
    filesystem: FilesystemReader<'static>,
    pub(super) format: Format,
    pub(super) entries: Vec<Entry>,
}

struct Region {
    source: ArchiveSource,
    start: u64,
    len: u64,
    at: u64,
}
impl Read for Region {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let count = out
            .len()
            .min(usize::try_from(self.len - self.at).unwrap_or(usize::MAX));
        if count == 0 {
            return Ok(0);
        }
        let got = self.source.read(&mut out[..count])?;
        self.at += got as u64;
        Ok(got)
    }
}
impl Seek for Region {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        let at = match from {
            SeekFrom::Start(pos) => Some(pos),
            SeekFrom::End(d) => self.len.checked_add_signed(d),
            SeekFrom::Current(d) => self.at.checked_add_signed(d),
        }
        .filter(|&p| p <= self.len)
        .ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "Seek outside SquashFS image")
        })?;
        self.source.seek(SeekFrom::Start(self.start + at))?;
        self.at = at;
        Ok(at)
    }
}
fn u16le(s: &[u8], i: usize) -> u16 {
    u16::from_le_bytes(s[i..i + 2].try_into().unwrap())
}
fn u32le(s: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(s[i..i + 4].try_into().unwrap())
}
fn u64le(s: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(s[i..i + 8].try_into().unwrap())
}

// Type 2 appends its filesystem after the ELF section table.
fn appimage_offset(head: &[u8], length: u64) -> Result<u64> {
    ensure!(
        head[5..7] == [1, 1],
        "Unsupported AppImage ELF byte order/version"
    );
    let (start, entry_size, count, expected) = match head[4] {
        1 if head.len() >= 52 => (
            u64::from(u32le(head, 32)),
            u16le(head, 46),
            u16le(head, 48),
            40,
        ),
        2 if head.len() >= 64 => (u64le(head, 40), u16le(head, 58), u16le(head, 60), 64),
        _ => anyhow::bail!("Unsupported AppImage ELF class"),
    };
    ensure!(
        start >= 52 && entry_size == expected && count != 0,
        "Unsupported AppImage section table"
    );
    let offset = start
        .checked_add(u64::from(entry_size) * u64::from(count))
        .context("AppImage offset overflow")?;
    ensure!(
        offset.checked_add(96).is_some_and(|end| end <= length),
        "Missing AppImage SquashFS"
    );
    Ok(offset)
}

fn read_region(mut source: ArchiveSource, start: u64) -> Result<Region> {
    source.seek(SeekFrom::Start(start))?;
    let mut header = [0; 96];
    source
        .read_exact(&mut header)
        .context("Read SquashFS superblock")?;
    let version = (u16le(&header, 28), u16le(&header, 30));
    ensure!(
        &header[..4] == b"hsqs" && version == (4, 0),
        "Only little-endian SquashFS 4.0 is supported"
    );
    let len = u64le(&header, 40);
    let block = u32le(&header, 12);
    let block_log = u16le(&header, 22);
    ensure!(
        (96..=source.length().saturating_sub(start)).contains(&len)
            && (12..=20).contains(&block_log)
            && block == 1u32 << block_log,
        "Invalid SquashFS geometry"
    );
    ensure!(
        u32le(&header, 4) <= 200000 && u32le(&header, 16) <= 200000,
        "SquashFS metadata count limit exceeded"
    );
    let inode_table = u64le(&header, 64);
    let dir_table = u64le(&header, 72);
    ensure!(
        (96..dir_table).contains(&inode_table)
            && (dir_table..=inode_table.saturating_add(32 * 1024 * 1024)).contains(&len),
        "SquashFS metadata exceeds limits"
    );
    source.seek(SeekFrom::Start(start))?;
    Ok(Region {
        source,
        start,
        len,
        at: 0,
    })
}

fn read_filesystem(region: Region) -> Result<FilesystemReader<'static>> {
    use backhand::v4::inode::InodeInner;

    let raw = backhand::Squashfs::from_reader(BufReader::new(region))
        .context("Read SquashFS filesystem")?;
    ensure!(
        raw.inodes.len() <= 200_000
            && raw
                .inodes
                .values()
                .filter(|inode| matches!(
                    inode.inner,
                    InodeInner::BasicDirectory(_) | InodeInner::ExtendedDirectory(_)
                ))
                .count()
                <= 256,
        "SquashFS directory complexity limit exceeded"
    );
    raw.into_filesystem_reader()
        .context("Read SquashFS directory tree")
}

fn path_name(path: &Path) -> Result<String> {
    let mut name = String::new();
    for part in path.components() {
        let Component::Normal(part) = part else {
            anyhow::bail!("Unexpected SquashFS path");
        };
        let part = part.to_str().context("Non-UTF-8 SquashFS path")?;
        ensure!(
            !part.contains(['\\', ':']),
            "Unsupported SquashFS path separator"
        );
        if !name.is_empty() {
            name.push('/');
        }
        name.push_str(part);
    }
    Ok(name)
}

fn collect_entries(filesystem: &FilesystemReader<'_>) -> Result<Vec<Entry>> {
    let mut entries = Vec::new();
    let mut seen = HashSet::new();
    let mut total = 0u64;
    for node in filesystem.files() {
        let path = node
            .fullpath
            .strip_prefix("/")
            .context("Unexpected SquashFS root")?;
        if path.as_os_str().is_empty() {
            continue;
        }
        let name = path_name(path)?;
        ensure!(
            name.len() <= 4096 && seen.insert(name.clone()),
            "Duplicate or excessive SquashFS path"
        );
        let (kind, size) = match &node.inner {
            InnerNode::File(file) => (EntryKind::File, file.file_len() as u64),
            InnerNode::Dir(_) => (EntryKind::Directory, 0),
            _ => (EntryKind::Special, 0),
        };
        total = total.checked_add(size).context("SquashFS size overflow")?;
        ensure!(
            entries.len() < 200000 && total <= 256 << 30,
            "SquashFS output exceeds limits"
        );
        entries.push(Entry {
            name,
            kind,
            size,
            has_stream: kind == EntryKind::File,
            metadata: Default::default(),
        });
    }
    Ok(entries)
}

impl SquashArchive {
    pub(crate) fn probe(source: &mut ArchiveSource) -> Result<Option<(Format, u64)>> {
        source.seek(SeekFrom::Start(0))?;
        let mut head = [0u8; 64];
        let n = usize::try_from(source.length().min(64))?;
        source.read_exact(&mut head[..n])?;
        let head = &head[..n];
        let result = if head.starts_with(b"hsqs") {
            Some((Format::Squashfs, 0))
        } else if head.starts_with(b"\x7fELF") && head.get(8..11) == Some(b"AI\x02") {
            Some((Format::AppImage, appimage_offset(head, source.length())?))
        } else {
            None
        };
        source.seek(SeekFrom::Start(0))?;
        Ok(result)
    }

    pub(crate) fn open(source: ArchiveSource, format: Format, start: u64) -> Result<Self> {
        let filesystem = read_filesystem(read_region(source, start)?)?;
        let entries = collect_entries(&filesystem)?;
        Ok(Self {
            filesystem,
            format,
            entries,
        })
    }

    pub(crate) fn process(
        &mut self,
        mut visit: impl FnMut(&Entry, &mut dyn Read) -> Result<()>,
    ) -> Result<usize> {
        for (node, entry) in self
            .filesystem
            .files()
            .filter(|n| n.fullpath != std::path::Path::new("/"))
            .zip(&self.entries)
        {
            if let InnerNode::File(file) = &node.inner {
                let handle = self.filesystem.file(file);
                let mut payload = handle.reader_checked()?;
                let mut limited = (&mut payload).take(entry.size);
                visit(entry, &mut limited)?;
                io::copy(&mut limited, &mut io::sink())?;
                ensure!(
                    limited.limit() == 0 && payload.read(&mut [0; 1])? == 0,
                    "Invalid SquashFS member size"
                );
            } else {
                visit(entry, &mut io::empty())?;
            }
        }
        Ok(self.entries.len())
    }
}
