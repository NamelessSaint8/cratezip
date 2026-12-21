use super::{ArchiveSource, Entry, EntryKind, Format, safe_path};
use anyhow::{Context, Result, bail, ensure};
use atlas_dmg::udif::UdifSource;
use atlas_fs_core::{
    error::{Error, IoContext},
    fs::{
        DirBatch, DirEntry, DirProgress, EntryFlags, FileSystem, NodeId, NodeKind, Stream,
        VolumeState,
    },
    io::block::{BlockSource, check_range},
};
use atlas_partition::TypeHint;
use std::{
    collections::HashSet,
    io::{self, Read, Seek, SeekFrom},
    sync::{Arc, Mutex},
};

const UDIF_TRAILER_BYTES: u64 = 512;
const MAX_METADATA: u64 = 16 << 20;
const MAX_ENTRIES: usize = 100_000;
const MAX_PATH_BYTES: usize = 32 << 20;
const MAX_DEPTH: usize = 64;
const MAX_VOLUMES: usize = 32;

pub(super) struct ImageSource<R> {
    reader: Mutex<R>,
    len: u64,
    unavailable: &'static str,
}

impl<R> ImageSource<R> {
    pub(super) fn new(reader: R, len: u64, unavailable: &'static str) -> Self {
        Self {
            reader: Mutex::new(reader),
            len,
            unavailable,
        }
    }
}

impl<R: Read + Seek + Send> BlockSource for ImageSource<R> {
    fn len(&self) -> u64 {
        self.len
    }

    fn sector_size(&self) -> u32 {
        512
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> atlas_fs_core::error::Result<()> {
        check_range(offset, buf.len(), self.len)?;
        let mut source = self
            .reader
            .lock()
            .map_err(|_| Error::unsupported(self.unavailable))?;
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

/// An offset admitted by the disk's checked trailer range.
pub(crate) struct UdifTrailer(u64);

pub(crate) fn probe_udif(source: &mut ArchiveSource) -> Result<Option<UdifTrailer>> {
    let Some(offset) = source.length().checked_sub(UDIF_TRAILER_BYTES) else {
        return Ok(None);
    };
    let mut sig = [0; 4];
    source.seek(SeekFrom::Start(offset))?;
    source.read_exact(&mut sig)?;
    source.rewind()?;
    Ok((&sig == b"koly").then_some(UdifTrailer(offset)))
}

fn read_udif(file: Arc<dyn BlockSource>, trailer: UdifTrailer) -> Result<Arc<dyn BlockSource>> {
    let mut bytes = [0; 8];
    file.read_at(trailer.0 + 224, &mut bytes)?;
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

pub(crate) struct DmgArchive {
    filesystems: Vec<ImageVolume>,
    nodes: Vec<(usize, NodeId)>,
    pub(super) entries: Vec<Entry>,
    pub(super) format: Format,
    pub(super) encrypted: bool,
}

impl DmgArchive {
    pub(crate) fn open(source: ArchiveSource, trailer: UdifTrailer) -> Result<Self> {
        let len = source.length();
        let file = Arc::new(ImageSource::new(source, len, "unavailable DMG reader"));
        Self::from_disk(read_udif(file, trailer)?, Format::Dmg)
    }

    pub(crate) fn from_decrypted(mut disk: Arc<dyn BlockSource>) -> Result<Self> {
        let at = disk
            .len()
            .checked_sub(UDIF_TRAILER_BYTES)
            .context("Truncated encrypted DMG")?;
        let mut sig = [0; 4];
        disk.read_at(at, &mut sig)?;
        if &sig == b"koly" {
            disk = read_udif(disk, UdifTrailer(at))?;
        }
        let mut archive =
            Self::from_disk(disk, Format::Dmg).context("Read decrypted DMG filesystem")?;
        archive.encrypted = true;
        Ok(archive)
    }

    pub(crate) fn from_disk(disk: Arc<dyn BlockSource>, format: Format) -> Result<Self> {
        let filesystems = open_filesystems(disk)?;
        let mut catalogue = Catalogue::default();
        for (index, volume) in filesystems.iter().enumerate() {
            catalogue.volume(index, volume.filesystem.as_ref(), filesystems.len() > 1)?;
        }
        Ok(Self {
            filesystems,
            nodes: catalogue.nodes,
            entries: catalogue.entries,
            format,
            encrypted: false,
        })
    }

    pub(crate) fn volume_names(&self) -> Vec<String> {
        if self.filesystems.len() > 1 {
            self.filesystems
                .iter()
                .map(|volume| volume.name.clone())
                .collect()
        } else {
            Vec::new()
        }
    }

    pub(crate) fn select_volume(&mut self, number: usize) -> Result<()> {
        ensure!(
            (1..=self.filesystems.len()).contains(&number),
            "Apple image volume {number} does not exist"
        );
        let selected = self
            .entries
            .drain(..)
            .zip(self.nodes.drain(..))
            .filter(|(_, node)| node.0 == number - 1)
            .unzip();
        (self.entries, self.nodes) = selected;
        Ok(())
    }

    pub(crate) fn process(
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

#[derive(Default)]
struct Catalogue {
    entries: Vec<Entry>,
    nodes: Vec<(usize, NodeId)>,
    path_bytes: usize,
    total: u64,
}

impl Catalogue {
    fn push(&mut self, node: (usize, NodeId), entry: Entry) -> Result<()> {
        ensure!(self.entries.len() < MAX_ENTRIES, "DMG entry limit exceeded");
        self.path_bytes += entry.name.len();
        ensure!(
            entry.name.len() <= 4096 && self.path_bytes <= MAX_PATH_BYTES,
            "DMG path limit exceeded"
        );
        self.total = self
            .total
            .checked_add(entry.size)
            .context("DMG output size overflow")?;
        ensure!(
            self.total <= 1 << 40,
            "DMG output exceeds 1 TiB preview limit"
        );
        self.nodes.push(node);
        self.entries.push(entry);
        Ok(())
    }

    fn volume(&mut self, index: usize, filesystem: &dyn FileSystem, numbered: bool) -> Result<()> {
        let root = filesystem.root();
        let prefix = if numbered {
            let entry_index = self.entries.len();
            self.push(
                (index, root),
                Entry {
                    name: format!("Volume {}", index + 1),
                    kind: EntryKind::Directory,
                    size: 0,
                    has_stream: false,
                    metadata: Default::default(),
                },
            )?;
            Some(entry_index)
        } else {
            None
        };
        let mut walk = VolumeWalk {
            index,
            filesystem,
            pending: vec![Directory {
                node: root,
                parent: prefix,
                depth: 0,
            }],
            directories: HashSet::from([root]),
            names: HashSet::new(),
        };
        let mut batch = DirBatch::with_capacity(64, 8192);
        while let Some(dir) = walk.pending.pop() {
            walk.directory(self, &dir, &mut batch)?;
        }
        Ok(())
    }
}

struct Directory {
    node: NodeId,
    parent: Option<usize>,
    depth: usize,
}

struct VolumeWalk<'a> {
    index: usize,
    filesystem: &'a dyn FileSystem,
    pending: Vec<Directory>,
    directories: HashSet<NodeId>,
    names: HashSet<String>,
}

impl VolumeWalk<'_> {
    fn directory(
        &mut self,
        catalogue: &mut Catalogue,
        dir: &Directory,
        batch: &mut DirBatch,
    ) -> Result<()> {
        let mut stream = self
            .filesystem
            .read_dir(dir.node)
            .context("Read Apple image directory")?;
        loop {
            batch.clear();
            let status = stream.next_batch(batch, 64)?;
            batch
                .iter()
                .try_for_each(|child| self.child(catalogue, child, dir))?;
            if status == DirProgress::Done {
                return Ok(());
            }
            ensure!(
                !batch.is_empty(),
                "Apple image directory reader did not advance"
            );
        }
    }

    fn child(
        &mut self,
        catalogue: &mut Catalogue,
        child: DirEntry<'_>,
        dir: &Directory,
    ) -> Result<()> {
        ensure!(
            !["", ".", ".."].contains(&child.name) && !child.name.contains(['/', '\\', ':', '\0']),
            "Unsupported Apple image filename: {:?}",
            child.name
        );
        let name = match dir.parent {
            Some(index) => format!("{}/{}", catalogue.entries[index].name, child.name),
            None => child.name.to_owned(),
        };
        safe_path(&name)?;
        ensure!(
            self.names.insert(name.clone()),
            "Duplicate Apple image path: {name}"
        );
        let (kind, size) = match child.kind {
            NodeKind::Directory => {
                ensure!(dir.depth < MAX_DEPTH, "DMG directory depth limit exceeded");
                ensure!(
                    self.directories.insert(child.node),
                    "Repeated Apple image directory: {name}"
                );
                self.pending.push(Directory {
                    node: child.node,
                    parent: Some(catalogue.entries.len()),
                    depth: dir.depth + 1,
                });
                (EntryKind::Directory, 0)
            }
            NodeKind::File if !child.flags.contains(EntryFlags::ALIAS) => {
                let size = child
                    .size
                    .with_context(|| format!("Cannot read Apple image file size: {name}"))?;
                (EntryKind::File, size)
            }
            _ => (EntryKind::Special, 0),
        };
        catalogue.push(
            (self.index, child.node),
            Entry {
                name,
                kind,
                size,
                has_stream: kind == EntryKind::File,
                metadata: Default::default(),
            },
        )
    }
}
