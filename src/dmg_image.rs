use super::{ArchiveSource, Entry, EntryKind, Format, safe_path};
use anyhow::{Context, Result, bail, ensure};
use atlas_dmg::udif::UdifSource;
use atlas_fs_core::{
    error::{Error, IoContext},
    fs::{DirBatch, DirProgress, EntryFlags, FileSystem, NodeId, NodeKind, Stream, VolumeState},
    io::block::{BlockSource, check_range},
};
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
const MAX_VOLUMES: usize = 32;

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

fn read_udif(file: Arc<dyn BlockSource>) -> Result<Arc<dyn BlockSource>> {
    let offset = file
        .len()
        .checked_sub(512)
        .context("Truncated UDIF image")?;
    let mut bytes = [0; 8];
    file.read_at(offset + 224, &mut bytes)?;
    ensure!(
        u64::from_be_bytes(bytes) <= MAX_METADATA,
        "DMG metadata exceeds preview limit"
    );
    Ok(Arc::new(
        UdifSource::new(file).context("Read UDIF disk image")?,
    ))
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

struct ImageVolume {
    name: String,
    filesystem: Arc<dyn FileSystem>,
}

fn open_filesystems(disk: Arc<dyn BlockSource>) -> Result<Vec<ImageVolume>> {
    let (sig, volume) = if let Some(sig) = filesystem_signature(disk.as_ref())? {
        (sig, disk)
    } else {
        let map = atlas_partition::read(disk.as_ref())
            .context("Read Apple image partition map")?
            .context("Unsupported filesystem inside Apple disk image (expected HFS+ or APFS)")?;
        ensure!(map.damage.is_empty(), "Damaged Apple image partition map");
        let mut found = None;
        for part in &map.partitions {
            if !matches!(part.hint, TypeHint::Hfs | TypeHint::Apfs) {
                continue;
            }
            let slice = part.slice(disk.clone())?;
            if let Some(sig) = filesystem_signature(&slice)? {
                ensure!(
                    found.is_none(),
                    "Apple disk image contains multiple filesystem partitions"
                );
                found = Some((sig, Arc::new(slice) as Arc<dyn BlockSource>));
            }
        }
        found.context("Unsupported filesystem inside Apple disk image (expected HFS+ or APFS)")?
    };
    if sig == "HFS+" {
        // Initializes a reader, not an OS mount or attached device.
        let filesystem = atlas_hfsplus::mount(volume).context("Read HFS+ volume")?;
        return Ok(vec![ImageVolume {
            name: filesystem.info().name,
            filesystem: Arc::new(filesystem),
        }]);
    }
    let volumes = atlas_apfs::mount(volume).context("Read APFS container")?;
    ensure!(
        !volumes.is_empty() && volumes.len() <= MAX_VOLUMES,
        "Unsupported APFS volume count"
    );
    volumes
        .into_iter()
        .enumerate()
        .map(|(index, volume)| {
            let number = index + 1;
            let filesystem = match volume.state {
                VolumeState::Ready(filesystem) => filesystem,
                VolumeState::Locked(_) => bail!(
                    "APFS volume {number} is encrypted; filesystem encryption is not supported"
                ),
                VolumeState::Failed(error) => {
                    return Err(error).with_context(|| format!("Read APFS volume {number}"));
                }
                _ => bail!("Unsupported APFS volume {number} state"),
            };
            Ok(ImageVolume {
                name: volume.name,
                filesystem,
            })
        })
        .collect()
}

pub(super) struct DmgArchive {
    filesystems: Vec<ImageVolume>,
    nodes: Vec<(usize, NodeId)>,
    pub(super) entries: Vec<Entry>,
    pub(super) format: Format,
    pub(super) encrypted: bool,
}

impl DmgArchive {
    pub(super) fn open(source: ArchiveSource) -> Result<Self> {
        let len = source.length();
        let file = Arc::new(ImageSource {
            source: Mutex::new(source),
            len,
        });
        Self::from_disk(read_udif(file)?, Format::Dmg)
    }

    pub(super) fn from_decrypted(mut disk: Arc<dyn BlockSource>) -> Result<Self> {
        let at = disk
            .len()
            .checked_sub(512)
            .context("Truncated encrypted DMG")?;
        let mut sig = [0; 4];
        disk.read_at(at, &mut sig)?;
        if &sig == b"koly" {
            disk = read_udif(disk)?;
        }
        let mut archive =
            Self::from_disk(disk, Format::Dmg).context("Read decrypted DMG filesystem")?;
        archive.encrypted = true;
        Ok(archive)
    }

    pub(super) fn from_disk(disk: Arc<dyn BlockSource>, format: Format) -> Result<Self> {
        let filesystems = open_filesystems(disk)?;
        let mut result = Self {
            filesystems,
            nodes: Vec::new(),
            entries: Vec::new(),
            format,
            encrypted: false,
        };
        let mut path_bytes = 0usize;
        let mut total = 0u64;
        for index in 0..result.filesystems.len() {
            result.catalogue(index, &mut path_bytes, &mut total)?;
        }
        Ok(result)
    }

    pub(super) fn volume_names(&self) -> Vec<String> {
        if self.filesystems.len() > 1 {
            self.filesystems
                .iter()
                .map(|volume| volume.name.clone())
                .collect()
        } else {
            Vec::new()
        }
    }

    pub(super) fn select_volume(&mut self, number: usize) -> Result<()> {
        ensure!(
            (1..=self.filesystems.len()).contains(&number),
            "Apple image volume {number} does not exist"
        );
        let mut selected = Vec::new();
        let mut nodes = Vec::new();
        for (entry, node) in self.entries.drain(..).zip(self.nodes.drain(..)) {
            if node.0 == number - 1 {
                selected.push(entry);
                nodes.push(node);
            }
        }
        self.entries = selected;
        self.nodes = nodes;
        Ok(())
    }

    fn catalogue(&mut self, index: usize, path_bytes: &mut usize, total: &mut u64) -> Result<()> {
        let filesystem = self.filesystems[index].filesystem.clone();
        let root = filesystem.root();
        let prefix = if self.filesystems.len() > 1 {
            let entry_index = self.entries.len();
            let name = format!("Volume {}", index + 1);
            *path_bytes += name.len();
            ensure!(
                *path_bytes <= MAX_PATH_BYTES && entry_index < MAX_ENTRIES,
                "DMG catalogue limit exceeded"
            );
            self.nodes.push((index, root));
            self.entries.push(Entry {
                name,
                kind: EntryKind::Directory,
                size: 0,
                has_stream: false,
                metadata: Default::default(),
            });
            Some(entry_index)
        } else {
            None
        };
        let mut pending: Vec<(NodeId, Option<usize>, usize)> = vec![(root, prefix, 0usize)];
        let mut directories = HashSet::from([root]);
        let mut names = HashSet::new();
        let mut batch = DirBatch::with_capacity(64, 8192);
        while let Some((node, parent, depth)) = pending.pop() {
            let mut stream = filesystem
                .read_dir(node)
                .context("Read Apple image directory")?;
            loop {
                batch.clear();
                let status = stream.next_batch(&mut batch, 64)?;
                for child in batch.iter() {
                    ensure!(self.entries.len() < MAX_ENTRIES, "DMG entry limit exceeded");
                    ensure!(
                        !child.name.is_empty()
                            && !matches!(child.name, "." | "..")
                            && !child.name.contains(['/', '\\', ':', '\0']),
                        "Unsupported Apple image filename: {:?}",
                        child.name
                    );
                    let name = match parent {
                        Some(index) => format!("{}/{}", self.entries[index].name, child.name),
                        None => child.name.to_owned(),
                    };
                    safe_path(&name)?;
                    *path_bytes += name.len();
                    ensure!(
                        name.len() <= 4096 && *path_bytes <= MAX_PATH_BYTES,
                        "DMG path limit exceeded"
                    );
                    ensure!(
                        names.insert(name.clone()),
                        "Duplicate Apple image path: {name}"
                    );
                    let kind = match child.kind {
                        NodeKind::Directory => {
                            ensure!(depth < MAX_DEPTH, "DMG directory depth limit exceeded");
                            ensure!(
                                directories.insert(child.node),
                                "Repeated Apple image directory: {name}"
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
                            .with_context(|| format!("Cannot read Apple image file size: {name}"))?
                    } else {
                        0
                    };
                    *total = total
                        .checked_add(size)
                        .context("DMG output size overflow")?;
                    ensure!(*total <= 1 << 40, "DMG output exceeds 1 TiB preview limit");
                    self.nodes.push((index, child.node));
                    self.entries.push(Entry {
                        name,
                        kind,
                        size,
                        has_stream: kind == EntryKind::File,
                        metadata: Default::default(),
                    });
                }
                match status {
                    DirProgress::Done => break,
                    DirProgress::More if batch.is_empty() => {
                        bail!("Apple image directory reader did not advance")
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
        for (&(index, node), entry) in self.nodes.iter().zip(&self.entries) {
            if entry.kind != EntryKind::File {
                visit(entry, &mut io::empty())?;
                continue;
            }
            let source = self.filesystems[index]
                .filesystem
                .open(node, Stream::Data)
                .with_context(|| format!("Read Apple image file {}", entry.name))?;
            ensure!(
                source.len() == entry.size,
                "Unexpected Apple image file size: {}",
                entry.name
            );
            let mut member = Member { source, offset: 0 };
            visit(entry, &mut member)?;
            ensure!(
                member.offset == entry.size,
                "Incomplete Apple image read: {}",
                entry.name
            );
        }
        Ok(self.entries.len())
    }
}
