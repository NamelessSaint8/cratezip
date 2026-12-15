use super::{ArchiveSource, Entry, EntryKind, safe_path};
use anyhow::{Context, Result, bail, ensure};
use atlas_dmg::udif::UdifSource;
use atlas_fs_core::{
    error::{Error, IoContext},
    fs::{DirBatch, DirProgress, EntryFlags, FileSystem, NodeId, NodeKind, Stream},
    io::block::{BlockSource, check_range},
};
use atlas_hfsplus::HfsPlus;
use atlas_partition::TypeHint;
use std::{
    collections::HashSet,
    io::{self, Read, Seek, SeekFrom},
    sync::{Arc, Mutex},
};

const MAX_METADATA: u64 = 16 << 20;
const MAX_ENTRIES: usize = 100_000;
const MAX_PATH_BYTES: usize = 32 << 20;
const MAX_DEPTH: usize = 64;

struct ImageSource {
    source: Mutex<ArchiveSource>,
    len: u64,
}

impl BlockSource for ImageSource {
    fn len(&self) -> u64 {
        self.len
    }

    fn sector_size(&self) -> u32 {
        512
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> atlas_fs_core::error::Result<()> {
        check_range(offset, buf.len(), self.len)?;
        let mut source = self
            .source
            .lock()
            .map_err(|_| Error::unsupported("unavailable DMG reader"))?;
        source
            .seek(SeekFrom::Start(offset))
            .and_then(|_| source.read_exact(buf))
            .map_err(|err| {
                Error::io(
                    IoContext::Read {
                        offset,
                        len: buf.len() as u64,
                    },
                    err,
                )
            })
    }
}

struct Member {
    source: Arc<dyn BlockSource>,
    offset: u64,
}

impl Read for Member {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = buf
            .len()
            .min(usize::try_from(self.source.len() - self.offset).unwrap_or(usize::MAX));
        if n == 0 {
            return Ok(0);
        }
        self.source
            .read_at(self.offset, &mut buf[..n])
            .map_err(io::Error::other)?;
        self.offset += n as u64;
        Ok(n)
    }
}

pub(super) fn detects(source: &mut ArchiveSource) -> Result<bool> {
    if source.length() < 512 {
        return Ok(false);
    }
    let mut sig = [0; 4];
    source.seek(SeekFrom::End(-512))?;
    source.read_exact(&mut sig)?;
    source.seek(SeekFrom::Start(0))?;
    Ok(&sig == b"koly")
}

fn filesystem_signature(source: &dyn BlockSource) -> Result<Option<&'static str>> {
    if source.len() < 1026 {
        return Ok(None);
    }
    let mut apfs = [0; 4];
    source.read_at(32, &mut apfs)?;
    let mut hfs = [0; 2];
    source.read_at(1024, &mut hfs)?;
    Ok(match (&apfs, &hfs) {
        (b"NXSB", _) => Some("APFS"),
        (_, b"H+" | b"HX") => Some("HFS+"),
        _ => None,
    })
}

fn hfs_volume(disk: Arc<dyn BlockSource>) -> Result<Arc<dyn BlockSource>> {
    if let Some(sig) = filesystem_signature(disk.as_ref())? {
        ensure!(sig == "HFS+", "APFS inside DMG is not yet supported");
        return Ok(disk);
    }
    let map = atlas_partition::read(disk.as_ref())
        .context("Read DMG partition map")?
        .context("Unsupported filesystem inside DMG (expected HFS+)")?;
    ensure!(map.damage.is_empty(), "Damaged DMG partition map");
    let mut hfs = None;
    let mut apfs = false;
    for part in &map.partitions {
        match part.hint {
            TypeHint::Hfs => {
                let slice = part.slice(disk.clone())?;
                if filesystem_signature(&slice)? == Some("HFS+") {
                    ensure!(hfs.is_none(), "DMG contains multiple HFS+ volumes");
                    hfs = Some(Arc::new(slice) as Arc<dyn BlockSource>);
                }
            }
            TypeHint::Apfs => apfs = true,
            _ => {}
        }
    }
    ensure!(!apfs, "APFS inside DMG is not yet supported");
    hfs.context("Unsupported filesystem inside DMG (expected HFS+)")
}

pub(super) struct DmgArchive {
    filesystem: HfsPlus,
    nodes: Vec<NodeId>,
    pub(super) entries: Vec<Entry>,
}

impl DmgArchive {
    pub(super) fn open(mut source: ArchiveSource) -> Result<Self> {
        let len = source.length();
        source.seek(SeekFrom::End(-512 + 224))?;
        let mut bytes = [0; 8];
        source.read_exact(&mut bytes)?;
        ensure!(
            u64::from_be_bytes(bytes) <= MAX_METADATA,
            "DMG metadata exceeds preview limit"
        );
        let file = Arc::new(ImageSource {
            source: Mutex::new(source),
            len,
        });
        let disk = Arc::new(UdifSource::new(file).context("Read UDIF disk image")?);
        // This initializes a Rust reader. It does not attach an OS device or mount a volume.
        let filesystem = atlas_hfsplus::mount(hfs_volume(disk)?).context("Read DMG HFS+ volume")?;
        let mut result = Self {
            filesystem,
            nodes: Vec::new(),
            entries: Vec::new(),
        };
        result.catalogue()?;
        Ok(result)
    }

    fn catalogue(&mut self) -> Result<()> {
        let root = self.filesystem.root();
        let mut pending: Vec<(NodeId, Option<usize>, usize)> = vec![(root, None, 0usize)];
        let mut directories = HashSet::from([root]);
        let mut names = HashSet::new();
        let mut path_bytes = 0usize;
        let mut total = 0u64;
        let mut batch = DirBatch::with_capacity(64, 8192);
        while let Some((node, parent, depth)) = pending.pop() {
            let mut stream = self
                .filesystem
                .read_dir(node)
                .context("Read HFS+ directory")?;
            loop {
                batch.clear();
                let status = stream.next_batch(&mut batch, 64)?;
                for child in batch.iter() {
                    ensure!(self.entries.len() < MAX_ENTRIES, "DMG entry limit exceeded");
                    ensure!(
                        !child.name.is_empty()
                            && !matches!(child.name, "." | "..")
                            && !child.name.contains(['/', '\\', ':', '\0']),
                        "Unsupported HFS+ filename: {:?}",
                        child.name
                    );
                    let name = match parent {
                        Some(index) => format!("{}/{}", self.entries[index].name, child.name),
                        None => child.name.to_owned(),
                    };
                    safe_path(&name)?;
                    path_bytes += name.len();
                    ensure!(
                        name.len() <= 4096 && path_bytes <= MAX_PATH_BYTES,
                        "DMG path limit exceeded"
                    );
                    ensure!(names.insert(name.clone()), "Duplicate HFS+ path: {name}");
                    let kind = match child.kind {
                        NodeKind::Directory => {
                            ensure!(depth < MAX_DEPTH, "DMG directory depth limit exceeded");
                            ensure!(
                                directories.insert(child.node),
                                "Repeated HFS+ directory: {name}"
                            );
                            pending.push((child.node, Some(self.entries.len()), depth + 1));
                            EntryKind::Directory
                        }
                        NodeKind::File if !child.flags.contains(EntryFlags::ALIAS) => {
                            EntryKind::File
                        }
                        _ => EntryKind::Special,
                    };
                    let size = if kind == EntryKind::File {
                        child
                            .size
                            .with_context(|| format!("Cannot read HFS+ file size: {name}"))?
                    } else {
                        0
                    };
                    total = total
                        .checked_add(size)
                        .context("DMG output size overflow")?;
                    ensure!(total <= 1 << 40, "DMG output exceeds 1 TiB preview limit");
                    self.nodes.push(child.node);
                    self.entries.push(Entry {
                        name,
                        kind,
                        size,
                        has_stream: kind == EntryKind::File,
                    });
                }
                match status {
                    DirProgress::Done => break,
                    DirProgress::More if batch.is_empty() => {
                        bail!("HFS+ directory reader did not advance")
                    }
                    DirProgress::More => {}
                }
            }
        }
        Ok(())
    }

    pub(super) fn process(
        &self,
        mut visit: impl FnMut(&Entry, &mut dyn Read) -> Result<()>,
    ) -> Result<usize> {
        for (&node, entry) in self.nodes.iter().zip(&self.entries) {
            if entry.kind != EntryKind::File {
                visit(entry, &mut io::empty())?;
                continue;
            }
            let source = self
                .filesystem
                .open(node, Stream::Data)
                .with_context(|| format!("Read HFS+ file {}", entry.name))?;
            ensure!(
                source.len() == entry.size,
                "Unexpected HFS+ file size: {}",
                entry.name
            );
            let mut member = Member { source, offset: 0 };
            visit(entry, &mut member)?;
            ensure!(
                member.offset == entry.size,
                "Incomplete HFS+ read: {}",
                entry.name
            );
        }
        Ok(self.entries.len())
    }
}
