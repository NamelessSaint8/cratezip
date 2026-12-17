use crate::{
    InputEntry, WimCaptureOptions, WimImageOptions,
    edit::validate_layout,
    wim_image::{
        EditDentry, EditImage, EditMetadata, MAX_METADATA, MAX_WRITE_IMAGES, VERSION, WimArchive,
        numbered_member,
    },
};
use anyhow::{Context, Result, ensure};
use burnout_wim::{
    ATTRIBUTE_DIRECTORY, ATTRIBUTE_REPARSE_POINT, Dentry, ExtraStream, HEADER_BYTES, Resource,
    sha1::{Digest, Sha1, sha1},
};
use quick_xml::{
    Reader, Writer,
    events::{BytesText, Event},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

const DENTRY_SIZE: usize = 0x66;
const MAX_RESOURCE_BYTES: u64 = (1 << 56) - 1;
const NORMAL_FILE: u32 = 0x80;

pub(crate) fn create(
    items: &[InputEntry],
    output: &mut File,
    options: WimImageOptions,
    capture: WimCaptureOptions,
) -> Result<()> {
    ensure!(
        options
            .number
            .is_none_or(|number| number.get() <= MAX_WRITE_IMAGES),
        "WIM image number exceeds the write limit"
    );
    let paths: Vec<_> = items
        .iter()
        .map(|item| {
            if options.show_number {
                let (image, name) = numbered_member(&item.name)?;
                ensure!(
                    options
                        .number
                        .is_none_or(|number| number.get() == image + 1),
                    "Edit paths must stay in the selected WIM image"
                );
                Ok((image, name))
            } else {
                Ok((0, item.name.as_str()))
            }
        })
        .collect::<Result<_>>()?;
    let count = paths.iter().map(|(image, _)| image + 1).max().unwrap_or(1);
    let mut guid = [0; 16];
    getrandom::fill(&mut guid).context("Generate WIM image identifier")?;
    let mut writer = WimWriter::new(
        output,
        EditMetadata {
            guid,
            flags: 0,
            boot_index: 0,
            integrity: false,
            xml: Vec::new(),
            images: (0..count).map(|_| empty_image()).collect(),
        },
        capture,
    )?;
    for (item, (image, name)) in items.iter().zip(paths) {
        writer.add(image, item, name, None)?;
    }
    writer.finish()
}

pub(crate) fn empty_image() -> EditImage {
    EditImage {
        original_number: None,
        security: [8, 0, 0, 0, 0, 0, 0, 0].to_vec(),
        root: entry(String::new(), true, 0),
        items: Vec::new(),
    }
}

pub(crate) struct WimWriter<'a> {
    output: &'a mut File,
    guid: [u8; 16],
    flags: u32,
    boot_index: u32,
    integrity: bool,
    xml: Vec<u8>,
    images: Vec<ImageWriter>,
    blobs: BTreeMap<Digest, (Resource, u32)>,
    capture: WimCaptureOptions,
}

struct CapturedLink {
    group: u64,
    hash: Digest,
    streams: Vec<ExtraStream>,
}

struct ImageWriter {
    original_number: Option<usize>,
    root: EditDentry,
    security: Vec<u8>,
    items: BTreeMap<String, EditDentry>,
    captured_links: BTreeMap<(u64, u64), CapturedLink>,
    moved_links: BTreeMap<(usize, u64), u64>,
    moved_security: BTreeMap<(usize, u32), u32>,
    last_link_group: u64,
}

impl<'a> WimWriter<'a> {
    pub(crate) fn new(
        output: &'a mut File,
        metadata: EditMetadata,
        capture: WimCaptureOptions,
    ) -> Result<Self> {
        output.write_all(&[0; HEADER_BYTES])?;
        Ok(Self {
            output,
            guid: metadata.guid,
            flags: metadata.flags,
            boot_index: metadata.boot_index,
            integrity: metadata.integrity,
            xml: metadata.xml,
            images: metadata
                .images
                .into_iter()
                .map(|image| ImageWriter {
                    original_number: image.original_number,
                    root: image.root,
                    security: image.security,
                    items: BTreeMap::new(),
                    captured_links: BTreeMap::new(),
                    moved_links: BTreeMap::new(),
                    moved_security: BTreeMap::new(),
                    last_link_group: 0,
                })
                .collect(),
            blobs: BTreeMap::new(),
            capture,
        })
    }

    pub(crate) fn add(
        &mut self,
        image: usize,
        item: &InputEntry,
        name: &str,
        previous: Option<EditDentry>,
    ) -> Result<()> {
        let source = if item.symlink && !self.capture.security {
            None
        } else {
            Some(open_capture_source(
                &item.path,
                item.directory || item.symlink,
                self.capture.security,
            )?)
        };
        let metadata = match &source {
            Some(source) => source.metadata()?,
            None => item.path.symlink_metadata()?,
        };
        ensure!(
            if item.symlink {
                self.capture.symlinks && metadata.is_symlink()
            } else if item.directory {
                metadata.is_dir()
            } else {
                metadata.is_file()
            } && (item.symlink || !is_reparse(&metadata)),
            "WIM source type changed: {}",
            item.path.display()
        );
        if name.is_empty() {
            ensure!(
                item.directory,
                "A numbered WIM image root must be a directory"
            );
        }
        let mut record = previous.unwrap_or_else(|| {
            if name.is_empty() {
                self.images[image].root.clone()
            } else {
                entry(name.to_owned(), item.directory, 0)
            }
        });
        let entry = &mut record.entry;
        ensure!(
            entry.reparse_tag.is_none() || item.symlink,
            "Replacing a WIM reparse point is unsupported"
        );
        if entry.creation_time == 0 {
            entry.creation_time = metadata.created().ok().map_or(0, filetime);
        }
        entry.last_access_time = metadata.accessed().ok().map_or(0, filetime);
        entry.last_write_time = metadata.modified().ok().map_or(0, filetime);
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            const PORTABLE_ATTRIBUTES: u32 = 0x0000_2027; // Read-only, hidden, system, archive, not content indexed.
            entry.attributes |= metadata.file_attributes() & PORTABLE_ATTRIBUTES;
            if entry.attributes != NORMAL_FILE {
                entry.attributes &= !NORMAL_FILE;
            }
            if self.capture.security {
                let descriptor = crate::wim_native::capture_security(
                    source.as_ref().context("Missing WIM source handle")?,
                )?;
                entry.security_id = Some(self.images[image].intern_security(&descriptor)?);
            }
        }
        #[cfg(unix)]
        if self.capture.unix_data {
            capture_unix_tag(&metadata, &mut record.extra.tagged)?;
        }
        if item.symlink {
            let data = crate::wim_links::encode(Path::new(name), &fs::read_link(&item.path)?)?;
            entry.attributes = ATTRIBUTE_REPARSE_POINT;
            entry.reparse_tag = Some(crate::wim_links::SYMLINK_TAG);
            record.extra.reparse_tail = [0; 4];
            entry.hard_link_group = 0;
            entry.streams.clear();
            entry.hash = self.store_file(data.as_slice(), data.len() as u64)?;
            return self.insert_member(image, record, name);
        }
        let source = source.context("Missing WIM source handle")?;
        #[cfg(windows)]
        if self.capture.streams {
            entry.streams.clear();
            if item.directory {
                entry.hash = [0; 20];
            }
            let identity = crate::wim_native::source_identity(&source)?.0;
            for (name, bytes) in crate::wim_native::named_streams(&item.path)? {
                let path = crate::wim_restore::stream_path(&item.path, &name)?;
                let stream = open_capture_source(Path::new(&path), false, false)?;
                ensure!(
                    crate::wim_native::source_identity(&stream)?.0 == identity,
                    "WIM named stream source changed during capture"
                );
                entry.streams.push(ExtraStream {
                    name,
                    hash: self.store_file(stream, bytes)?,
                });
            }
        }
        if name.is_empty() {
            self.images[image].root = record;
            return Ok(());
        }
        if !item.directory {
            entry.hard_link_group = 0;
            let hard_link = if self.capture.hard_links {
                capture_link_identity(&source, &metadata)?
            } else {
                None
            };
            let hash = self.store_file(source, item.size)?;
            entry.streams.retain(|stream| !stream.name.is_empty());
            entry.hash = if entry.streams.is_empty() {
                hash
            } else {
                entry.streams.insert(
                    0,
                    ExtraStream {
                        name: String::new(),
                        hash,
                    },
                );
                [0; 20]
            };
            if let Some(identity) = hard_link {
                entry.hard_link_group =
                    self.images[image].capture_link(identity, hash, &entry.streams)?;
            }
        }
        self.insert_member(image, record, name)
    }

    pub(crate) fn retain_member(
        &mut self,
        archive: &mut WimArchive,
        image: usize,
        entry: EditDentry,
        name: &str,
    ) -> Result<()> {
        self.retain_resources(archive, &entry.entry, false)?;
        self.insert_member(image, entry, name)
    }

    pub(crate) fn move_member(
        &mut self,
        archive: &mut WimArchive,
        source: usize,
        image: usize,
        mut item: EditDentry,
        name: &str,
    ) -> Result<()> {
        if let Some(id) = item.entry.security_id {
            let key = (source, id);
            let translated = if let Some(&translated) = self.images[image].moved_security.get(&key)
            {
                translated
            } else {
                let descriptor = self.images[source].security_descriptor(id)?.to_vec();
                let destination = &mut self.images[image];
                let translated = destination.intern_security(&descriptor)?;
                destination.moved_security.insert(key, translated);
                translated
            };
            item.entry.security_id = Some(translated);
        }
        // The hard-link ID is local to the source image. Allocate moved
        // groups after inserting the destination's retained members.
        let destination = &mut self.images[image];
        let group = item.entry.hard_link_group;
        if group != 0 {
            let key = (source, group);
            let group = match destination.moved_links.get(&key) {
                Some(&group) => group,
                None => {
                    destination.last_link_group = destination
                        .last_link_group
                        .checked_add(1)
                        .context("WIM hard-link group limit exceeded")?;
                    destination
                        .moved_links
                        .insert(key, destination.last_link_group);
                    destination.last_link_group
                }
            };
            item.entry.hard_link_group = group;
        }
        self.retain_member(archive, image, item, name)
    }

    pub(crate) fn retain_roots(
        &mut self,
        archive: &mut WimArchive,
        replace_streams: &BTreeSet<usize>,
    ) -> Result<()> {
        for index in 0..self.images.len() {
            if !replace_streams.contains(&index) {
                let root = self.images[index].root.entry.clone();
                self.retain_resources(archive, &root, false)?;
            }
        }
        Ok(())
    }

    pub(crate) fn retain_resources(
        &mut self,
        archive: &mut WimArchive,
        entry: &Dentry,
        replaced: bool,
    ) -> Result<()> {
        let hashes = std::iter::once(&entry.hash)
            .filter(|_| !replaced || entry.is_directory())
            .chain(
                entry
                    .streams
                    .iter()
                    .filter(|stream| !replaced || entry.is_directory() || !stream.name.is_empty())
                    .map(|stream| &stream.hash),
            );
        for hash in hashes.filter(|&&hash| hash != [0; 20]) {
            if let Some((_, references)) = self.blobs.get_mut(hash) {
                *references = references
                    .checked_add(1)
                    .context("WIM resource reference limit exceeded")?;
            } else {
                let size = archive.edit_blob_size(hash)?;
                ensure!(
                    size <= MAX_RESOURCE_BYTES,
                    "WIM member exceeds the format size limit"
                );
                let offset = self.output.stream_position()?;
                archive.copy_edit_blob(hash, &mut *self.output)?;
                self.blobs.insert(*hash, (resource(offset, size, 0), 1));
            }
        }
        Ok(())
    }

    fn insert_member(&mut self, image: usize, mut record: EditDentry, name: &str) -> Result<()> {
        ensure!(
            !name.contains('\\')
                && !name.chars().any(char::is_control)
                && name.split('/').count() <= 128
                && name.len() <= 8192,
            "Unsupported WIM member path {name:?}"
        );
        let entry = &mut record.entry;
        if entry.path.rsplit('/').next() != name.rsplit('/').next() {
            entry.short_name.clear();
        }
        entry.path = name.to_owned();
        let image = &mut self.images[image];
        image.last_link_group = image.last_link_group.max(entry.hard_link_group);
        ensure!(
            image.items.insert(name.to_owned(), record).is_none(),
            "Duplicate WIM member {name:?}"
        );
        Ok(())
    }

    fn store_file(&mut self, input: impl Read, bytes: u64) -> Result<Digest> {
        ensure!(
            bytes <= MAX_RESOURCE_BYTES,
            "WIM member exceeds the format size limit"
        );
        let offset = self.output.stream_position()?;
        let mut output = HashedOutput {
            output: self.output,
            hash: Sha1::new(),
        };
        let count = io::copy(&mut input.take(bytes + 1), &mut output)?;
        ensure!(count == bytes, "WIM source changed size");
        if bytes == 0 {
            return Ok([0; 20]);
        }
        let hash = output.hash.finish();
        ensure!(hash != [0; 20], "WIM reserves this digest for empty files");
        if let Some((resource, references)) = self.blobs.get_mut(&hash) {
            ensure!(
                resource.original_bytes == bytes,
                "Conflicting WIM resource sizes for the same digest"
            );
            compare_regions(self.output, resource.offset, offset, bytes)?;
            self.output.set_len(offset)?;
            self.output.seek(SeekFrom::Start(offset))?;
            *references = references
                .checked_add(1)
                .context("WIM resource reference limit exceeded")?;
        } else {
            self.blobs.insert(hash, (resource(offset, bytes, 0), 1));
        }
        Ok(hash)
    }

    pub(crate) fn finish(mut self) -> Result<()> {
        let mut directories = Vec::with_capacity(self.images.len());
        let mut stats = Vec::with_capacity(self.images.len());
        for image in &mut self.images {
            let (directory, image_stats) = image.finish(&self.blobs)?;
            let resource = write_resource(self.output, &directory, Resource::METADATA)?;
            directories.push((resource, sha1(&directory)));
            stats.push((image.original_number, image_stats));
        }
        let table_offset = self.output.stream_position()?;
        for (&hash, &(entry, references)) in &self.blobs {
            write_blob(self.output, entry, references, hash)?;
        }
        for &(resource, hash) in &directories {
            write_blob(self.output, resource, 1, hash)?;
        }
        let xml_offset = self.output.stream_position()?;
        let table = resource(table_offset, xml_offset - table_offset, Resource::METADATA);
        let xml = write_resource(
            self.output,
            &xml_metadata(&self.xml, xml_offset, &stats)?,
            Resource::METADATA,
        )?;

        let mut header = [0; HEADER_BYTES];
        header[..8].copy_from_slice(b"MSWIM\0\0\0");
        header[8..12].copy_from_slice(&(HEADER_BYTES as u32).to_le_bytes());
        header[0x0c..0x10].copy_from_slice(&VERSION.to_le_bytes());
        header[0x10..0x14].copy_from_slice(&self.flags.to_le_bytes());
        header[0x18..0x28].copy_from_slice(&self.guid);
        header[0x28..0x2c].copy_from_slice(&[1, 0, 1, 0]);
        header[0x2c..0x30].copy_from_slice(&u32::try_from(directories.len())?.to_le_bytes());
        header[0x30..0x48].copy_from_slice(&resource_header(table));
        header[0x48..0x60].copy_from_slice(&resource_header(xml));
        if self.boot_index != 0 {
            let (resource, _) = directories[self.boot_index as usize - 1];
            header[0x60..0x78].copy_from_slice(&resource_header(resource));
            header[0x78..0x7c].copy_from_slice(&self.boot_index.to_le_bytes());
        }
        if self.integrity {
            let offset = self.output.stream_position()?;
            let integrity = crate::wim_integrity::create(self.output, xml_offset)?;
            self.output.seek(SeekFrom::Start(offset))?;
            let resource = write_resource(self.output, &integrity, Resource::METADATA)?;
            header[0x7c..0x94].copy_from_slice(&resource_header(resource));
        }
        self.output.rewind()?;
        self.output.write_all(&header)?;
        Ok(())
    }
}

impl ImageWriter {
    fn capture_link(
        &mut self,
        identity: (u64, u64),
        hash: Digest,
        streams: &[ExtraStream],
    ) -> Result<u64> {
        if let Some(existing) = self.captured_links.get(&identity) {
            ensure!(
                existing.hash == hash && existing.streams == streams,
                "WIM hard-link source changed during capture"
            );
            return Ok(existing.group);
        }
        self.last_link_group = self
            .last_link_group
            .checked_add(1)
            .context("WIM hard-link group limit exceeded")?;
        self.captured_links.insert(
            identity,
            CapturedLink {
                group: self.last_link_group,
                hash,
                streams: streams.to_vec(),
            },
        );
        Ok(self.last_link_group)
    }

    fn security_descriptor(&self, id: u32) -> Result<&[u8]> {
        let count = u32::from_le_bytes(self.security[4..8].try_into().unwrap());
        ensure!(id < count, "Invalid WIM security descriptor index");
        let table_end = 8 + count as usize * 8;
        let mut offset = table_end;
        for (index, size) in self.security[8..table_end].chunks_exact(8).enumerate() {
            let size = usize::try_from(u64::from_le_bytes(size.try_into().unwrap()))?;
            let end = offset
                .checked_add(size)
                .context("Invalid WIM security descriptor range")?;
            if index == id as usize {
                return self
                    .security
                    .get(offset..end)
                    .context("Invalid WIM security descriptor range");
            }
            offset = end;
        }
        anyhow::bail!("Invalid WIM security descriptor index")
    }

    fn intern_security(&mut self, descriptor: &[u8]) -> Result<u32> {
        let security = &mut self.security;
        let count = u32::from_le_bytes(security[4..8].try_into().unwrap());
        let table_end = 8 + count as usize * 8;
        let mut descriptor_offset = table_end;
        for (index, size) in security[8..table_end].chunks_exact(8).enumerate() {
            let size = usize::try_from(u64::from_le_bytes(size.try_into().unwrap()))?;
            let end = descriptor_offset
                .checked_add(size)
                .context("Invalid WIM security descriptor range")?;
            if security
                .get(descriptor_offset..end)
                .context("Invalid WIM security descriptor range")?
                == descriptor
            {
                return Ok(u32::try_from(index)?);
            }
            descriptor_offset = end;
        }
        let size = (descriptor_offset + 8 + descriptor.len()).next_multiple_of(8);
        ensure!(
            size <= MAX_METADATA as usize,
            "WIM security table exceeds its size limit"
        );
        security.truncate(descriptor_offset);
        security.splice(
            table_end..table_end,
            (descriptor.len() as u64).to_le_bytes(),
        );
        security.extend_from_slice(descriptor);
        security.resize(size, 0);
        security[..4].copy_from_slice(&(size as u32).to_le_bytes());
        security[4..8].copy_from_slice(&(count + 1).to_le_bytes());
        Ok(count)
    }

    fn finish(
        &mut self,
        blobs: &BTreeMap<Digest, (Resource, u32)>,
    ) -> Result<(Vec<u8>, ImageStats)> {
        let names: Vec<_> = self.items.keys().cloned().collect();
        for name in &names {
            let mut path = name.as_str();
            while let Some((parent, _)) = path.rsplit_once('/') {
                self.items
                    .entry(parent.to_owned())
                    .or_insert_with(|| entry(parent.to_owned(), true, 0));
                path = parent;
            }
        }
        validate_layout(
            self.items
                .values()
                .map(|record| (record.entry.path.as_str(), record.entry.is_directory())),
        )?;
        let dirs = self
            .items
            .values()
            .filter(|item| item.entry.is_directory())
            .count();
        let mut stats = ImageStats {
            files: self.items.len() - dirs,
            dirs,
            bytes: 0,
            hard_link_bytes: 0,
        };
        let mut link_groups = BTreeSet::new();
        for record in std::iter::once(&self.root).chain(self.items.values()) {
            let entry = &record.entry;
            let hashes =
                std::iter::once(&entry.hash).chain(entry.streams.iter().map(|stream| &stream.hash));
            let size = hashes
                .filter(|&&hash| hash != [0; 20])
                .try_fold(0u64, |size, hash| {
                    let (resource, _) = blobs.get(hash).context("Missing WIM resource in image")?;
                    size.checked_add(resource.original_bytes)
                        .context("WIM file size total overflow")
                })?;
            stats.bytes = stats
                .bytes
                .checked_add(size)
                .context("WIM file size total overflow")?;
            if entry.hard_link_group != 0 && !link_groups.insert(entry.hard_link_group) {
                stats.hard_link_bytes = stats
                    .hard_link_bytes
                    .checked_add(size)
                    .context("WIM hard-link size total overflow")?;
            }
        }
        Ok((
            directory_metadata(&self.security, &self.root, &self.items)?,
            stats,
        ))
    }
}

#[cfg(windows)]
fn open_capture_source(path: &Path, directory: bool, security: bool) -> Result<File> {
    Ok(crate::wim_native::open_source(path, directory, security)?)
}

#[cfg(any(target_vendor = "apple", target_os = "linux", target_os = "android"))]
fn open_capture_source(path: &Path, _directory: bool, _security: bool) -> Result<File> {
    use rustix::fs::{Mode, OFlags};
    Ok(rustix::fs::open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?
    .into())
}

#[cfg(not(any(
    windows,
    target_vendor = "apple",
    target_os = "linux",
    target_os = "android"
)))]
fn open_capture_source(path: &Path, _directory: bool, _security: bool) -> Result<File> {
    Ok(File::open(path)?)
}

#[cfg(windows)]
fn is_reparse(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    metadata.file_attributes() & ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_reparse(metadata: &fs::Metadata) -> bool {
    metadata.is_symlink()
}

fn capture_link_identity(_file: &File, _metadata: &fs::Metadata) -> Result<Option<(u64, u64)>> {
    #[cfg(windows)]
    let (identity, count) = crate::wim_native::source_identity(_file)?;
    #[cfg(unix)]
    let (identity, count) = {
        use std::os::unix::fs::MetadataExt;
        ((_metadata.dev(), _metadata.ino()), _metadata.nlink())
    };
    #[cfg(not(any(windows, unix)))]
    let (identity, count) = ((0, 0), 0);
    Ok((count > 1).then_some(identity))
}

#[cfg(unix)]
fn capture_unix_tag(metadata: &fs::Metadata, tagged: &mut Vec<u8>) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    const UNIX_DATA: u32 = 0x337d_d873;
    let mut output = Vec::with_capacity(tagged.len() + 24);
    let mut remaining = tagged.as_slice();
    while !remaining.is_empty() {
        let header = remaining
            .get(..8)
            .context("Incomplete WIM tagged metadata")?;
        let tag = u32::from_le_bytes(header[..4].try_into().unwrap());
        let length = u32::from_le_bytes(header[4..].try_into().unwrap()) as usize;
        let total = 8 + length.next_multiple_of(8);
        let record = remaining
            .get(..total)
            .context("Invalid WIM tagged metadata length")?;
        if tag != UNIX_DATA {
            output.extend_from_slice(record);
        }
        remaining = &remaining[total..];
    }
    for value in [
        UNIX_DATA,
        16,
        metadata.uid(),
        metadata.gid(),
        metadata.mode(),
        u32::try_from(metadata.rdev())?,
    ] {
        output.extend_from_slice(&value.to_le_bytes());
    }
    *tagged = output;
    Ok(())
}

fn entry(path: String, directory: bool, modified: u64) -> EditDentry {
    let entry = Dentry {
        path,
        short_name: String::new(),
        attributes: if directory {
            ATTRIBUTE_DIRECTORY
        } else {
            NORMAL_FILE
        },
        security_id: None,
        creation_time: 0,
        last_access_time: 0,
        last_write_time: modified,
        hash: [0; 20],
        reparse_tag: None,
        hard_link_group: 0,
        streams: Vec::new(),
    };
    EditDentry {
        entry,
        extra: Default::default(),
    }
}

fn filetime(time: SystemTime) -> u64 {
    const WINDOWS_EPOCH_SECONDS: i128 = 11_644_473_600;
    let from_epoch = match time.duration_since(UNIX_EPOCH) {
        Ok(offset) => offset.as_nanos() as i128,
        Err(error) => -(error.duration().as_nanos() as i128),
    };
    u64::try_from(WINDOWS_EPOCH_SECONDS * 10_000_000 + from_epoch / 100).unwrap_or(0)
}

fn directory_metadata(
    security: &[u8],
    root: &EditDentry,
    items: &BTreeMap<String, EditDentry>,
) -> Result<Vec<u8>> {
    let mut groups = BTreeMap::<&str, Vec<&EditDentry>>::new();
    for record in items.values() {
        let parent = record
            .entry
            .path
            .rsplit_once('/')
            .map_or("", |(parent, _)| parent);
        groups.entry(parent).or_default().push(record);
    }
    let mut bytes = security.to_vec();
    bytes.resize(bytes.len().next_multiple_of(8), 0);
    let root_at = bytes.len();
    write_dentry(&mut bytes, root, "")?;
    bytes.extend([0; 8]);
    let mut pending = vec![("", root_at)];
    while let Some((parent, entry_at)) = pending.pop() {
        let Some(children) = groups.remove(parent) else {
            continue;
        };
        let child_at = bytes.len() as u64;
        bytes[entry_at + 0x10..entry_at + 0x18].copy_from_slice(&child_at.to_le_bytes());
        for child in children {
            let entry_at = bytes.len();
            let name = child
                .entry
                .path
                .rsplit('/')
                .next()
                .expect("member has a name");
            write_dentry(&mut bytes, child, name)?;
            if child.entry.is_directory() {
                pending.push((&child.entry.path, entry_at));
            }
        }
        bytes.extend([0; 8]);
    }
    ensure!(groups.is_empty(), "A WIM member has no parent directory");
    Ok(bytes)
}

fn write_dentry(bytes: &mut Vec<u8>, record: &EditDentry, name: &str) -> Result<()> {
    let entry = &record.entry;
    let long = name.encode_utf16().count() * 2;
    let short = entry.short_name.encode_utf16().count() * 2;
    let names_length =
        (DENTRY_SIZE + long + short + 2 * usize::from(long != 0) + 2 * usize::from(short != 0))
            .next_multiple_of(8);
    let length = (names_length + record.extra.tagged.len()).next_multiple_of(8);
    let start = bytes.len();
    ensure!(
        start + length + 8 <= MAX_METADATA as usize,
        "WIM directory metadata exceeds its size limit"
    );
    let mut dentry = [0; DENTRY_SIZE];
    dentry[..8].copy_from_slice(&(length as u64).to_le_bytes());
    dentry[8..12].copy_from_slice(&entry.attributes.to_le_bytes());
    dentry[12..16].copy_from_slice(&entry.security_id.unwrap_or(u32::MAX).to_le_bytes());
    dentry[0x18..0x28].copy_from_slice(&record.extra.reserved);
    dentry[0x28..0x30].copy_from_slice(&entry.creation_time.to_le_bytes());
    dentry[0x30..0x38].copy_from_slice(&entry.last_access_time.to_le_bytes());
    dentry[0x38..0x40].copy_from_slice(&entry.last_write_time.to_le_bytes());
    dentry[0x40..0x54].copy_from_slice(&entry.hash);
    dentry[0x54..0x58].copy_from_slice(&record.extra.reserved_tail);
    if let Some(tag) = entry.reparse_tag {
        dentry[0x58..0x5c].copy_from_slice(&tag.to_le_bytes());
        dentry[0x5c..0x60].copy_from_slice(&record.extra.reparse_tail);
    } else {
        dentry[0x58..0x60].copy_from_slice(&entry.hard_link_group.to_le_bytes());
    }
    dentry[0x60..0x62].copy_from_slice(&u16::try_from(entry.streams.len())?.to_le_bytes());
    dentry[0x62..0x64].copy_from_slice(&u16::try_from(short)?.to_le_bytes());
    dentry[0x64..0x66].copy_from_slice(&u16::try_from(long)?.to_le_bytes());
    bytes.extend(dentry);
    for part in [name, &entry.short_name] {
        if !part.is_empty() {
            for code in part.encode_utf16().chain([0]) {
                bytes.extend(code.to_le_bytes());
            }
        }
    }
    bytes.resize(start + names_length, 0);
    bytes.extend_from_slice(&record.extra.tagged);
    bytes.resize(start + length, 0);
    for stream in &entry.streams {
        let name_bytes = u16::try_from(stream.name.encode_utf16().count() * 2)?;
        let length =
            (0x26 + usize::from(name_bytes) + 2 * usize::from(name_bytes != 0)).next_multiple_of(8);
        let start = bytes.len();
        ensure!(
            start + length + 8 <= MAX_METADATA as usize,
            "WIM directory metadata exceeds its size limit"
        );
        bytes.extend_from_slice(&(length as u64).to_le_bytes());
        bytes.extend_from_slice(&[0; 8]);
        bytes.extend_from_slice(&stream.hash);
        bytes.extend_from_slice(&name_bytes.to_le_bytes());
        if name_bytes != 0 {
            for code in stream.name.encode_utf16().chain([0]) {
                bytes.extend_from_slice(&code.to_le_bytes());
            }
        }
        bytes.resize(start + length, 0);
    }
    Ok(())
}

fn resource(offset: u64, bytes: u64, flags: u8) -> Resource {
    Resource {
        offset,
        stored_bytes: bytes,
        original_bytes: bytes,
        flags,
    }
}

fn resource_header(resource: Resource) -> [u8; 24] {
    let mut bytes = [0; 24];
    bytes[..8].copy_from_slice(&resource.stored_bytes.to_le_bytes());
    bytes[7] = resource.flags;
    bytes[8..16].copy_from_slice(&resource.offset.to_le_bytes());
    bytes[16..24].copy_from_slice(&resource.original_bytes.to_le_bytes());
    bytes
}

fn write_resource(output: &mut File, bytes: &[u8], flags: u8) -> Result<Resource> {
    let entry = resource(output.stream_position()?, bytes.len() as u64, flags);
    output.write_all(bytes)?;
    Ok(entry)
}

fn write_blob(output: &mut File, resource: Resource, references: u32, hash: Digest) -> Result<()> {
    output.write_all(&resource_header(resource))?;
    output.write_all(&1u16.to_le_bytes())?;
    output.write_all(&references.to_le_bytes())?;
    output.write_all(&hash)?;
    Ok(())
}

struct HashedOutput<'a> {
    output: &'a mut File,
    hash: Sha1,
}

impl Write for HashedOutput<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.output.write(bytes)?;
        self.hash.update(&bytes[..written]);
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.output.flush()
    }
}

fn compare_regions(file: &mut File, first: u64, second: u64, length: u64) -> Result<()> {
    let mut left = [0; 8192];
    let mut right = [0; 8192];
    let mut offset = 0;
    while offset < length {
        let bytes = (length - offset).min(left.len() as u64) as usize;
        file.seek(SeekFrom::Start(first + offset))?;
        file.read_exact(&mut left[..bytes])?;
        file.seek(SeekFrom::Start(second + offset))?;
        file.read_exact(&mut right[..bytes])?;
        ensure!(
            left[..bytes] == right[..bytes],
            "Different WIM files have the same digest"
        );
        offset += bytes as u64;
    }
    Ok(())
}

struct ImageStats {
    files: usize,
    dirs: usize,
    bytes: u64,
    hard_link_bytes: u64,
}

fn xml_metadata(
    existing: &[u8],
    packed: u64,
    images: &[(Option<usize>, ImageStats)],
) -> Result<Vec<u8>> {
    let xml = if existing.is_empty() {
        ensure!(
            images.iter().all(|(number, _)| number.is_none()),
            "WIM XML is missing image metadata"
        );
        let mut xml = format!("<WIM><TOTALBYTES>{packed}</TOTALBYTES>");
        for (index, (_, stats)) in images.iter().enumerate() {
            xml.push_str(&new_image_xml(index + 1, stats));
        }
        xml.push_str("</WIM>");
        xml
    } else {
        let source = existing.strip_prefix(&[0xff, 0xfe]).unwrap_or(existing);
        ensure!(
            source.len().is_multiple_of(2),
            "Invalid WIM XML byte length"
        );
        let units: Vec<_> = source
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        update_xml(&String::from_utf16(&units)?, packed, images)?
    };
    let mut output = vec![0xff, 0xfe];
    output.extend(xml.encode_utf16().flat_map(u16::to_le_bytes));
    ensure!(
        output.len() as u64 <= MAX_METADATA,
        "WIM XML exceeds its size limit"
    );
    Ok(output)
}

fn new_image_xml(number: usize, stats: &ImageStats) -> String {
    let now = filetime(SystemTime::now());
    let time = format!(
        "<HIGHPART>0x{:08X}</HIGHPART><LOWPART>0x{:08X}</LOWPART>",
        now >> 32,
        now as u32
    );
    format!(
        "<IMAGE INDEX=\"{number}\"><NAME>{number}</NAME><DIRCOUNT>{}</DIRCOUNT><FILECOUNT>{}</FILECOUNT><TOTALBYTES>{}</TOTALBYTES><HARDLINKBYTES>{}</HARDLINKBYTES><CREATIONTIME>{time}</CREATIONTIME><LASTMODIFICATIONTIME>{time}</LASTMODIFICATIONTIME></IMAGE>",
        stats.dirs, stats.files, stats.bytes, stats.hard_link_bytes
    )
}

fn update_xml(xml: &str, packed: u64, images: &[(Option<usize>, ImageStats)]) -> Result<String> {
    let mut reader = Reader::from_str(xml);
    let mut writer = Writer::new(Vec::with_capacity(xml.len()));
    let mut parents: Vec<Vec<u8>> = Vec::new();
    let mut replacement = None;
    let mut current_image = None;
    let mut seen = BTreeSet::new();
    loop {
        let event = reader.read_event()?;
        match &event {
            Event::Start(start) => {
                ensure!(
                    replacement.is_none() && parents.len() < 128,
                    "Invalid WIM XML structure"
                );
                let name = start.name();
                if parents.len() == 1 && parents[0] == b"WIM" {
                    match name.as_ref() {
                        b"TOTALBYTES" => replacement = Some(packed),
                        b"IMAGE" => {
                            let index = start
                                .try_get_attribute("INDEX")?
                                .context("Missing WIM XML image index")?;
                            let index = std::str::from_utf8(&index.value)?.parse::<usize>()?;
                            ensure!(
                                (1..=MAX_WRITE_IMAGES).contains(&index),
                                "Invalid WIM XML image index"
                            );
                            ensure!(seen.insert(index), "Duplicate WIM XML image index");
                            let Some((target, (_, stats))) = images
                                .iter()
                                .enumerate()
                                .find(|(_, (original, _))| *original == Some(index))
                            else {
                                reader.read_to_end(start.name())?;
                                continue;
                            };
                            current_image = Some(stats);
                            if target + 1 != index {
                                let mut renamed = start.to_owned();
                                renamed.clear_attributes();
                                let number = (target + 1).to_string();
                                renamed.push_attribute(("INDEX", number.as_str()));
                                for attribute in start.attributes() {
                                    let attribute = attribute?;
                                    if attribute.key.as_ref() != b"INDEX" {
                                        renamed.push_attribute(attribute);
                                    }
                                }
                                writer.write_event(Event::Start(renamed))?;
                                parents.push(b"IMAGE".to_vec());
                                continue;
                            }
                        }
                        _ => {}
                    }
                }
                if parents.len() == 2
                    && let Some(stats) = current_image
                {
                    replacement = match name.as_ref() {
                        b"TOTALBYTES" => Some(stats.bytes),
                        b"DIRCOUNT" => Some(stats.dirs as u64),
                        b"FILECOUNT" => Some(stats.files as u64),
                        b"HARDLINKBYTES" => Some(stats.hard_link_bytes),
                        _ => None,
                    };
                }
                parents.push(name.as_ref().to_vec());
            }
            Event::End(_) => {
                if let Some(value) = replacement.take() {
                    writer.write_event(Event::Text(BytesText::new(&value.to_string())))?;
                }
                if parents.len() == 2 {
                    current_image = None;
                }
                if parents.len() == 1 && parents[0] == b"WIM" {
                    for (index, (number, stats)) in images.iter().enumerate() {
                        if number.is_none() {
                            writer
                                .get_mut()
                                .extend_from_slice(new_image_xml(index + 1, stats).as_bytes());
                        }
                    }
                }
                parents.pop();
            }
            Event::Eof => {
                ensure!(
                    parents.is_empty()
                        && images
                            .iter()
                            .filter_map(|(index, _)| index.as_ref())
                            .all(|index| seen.contains(index)),
                    "Incomplete WIM XML"
                );
                break;
            }
            _ if replacement.is_some() => continue,
            _ => {}
        }
        writer.write_event(event)?;
    }
    Ok(String::from_utf8(writer.into_inner())?)
}
