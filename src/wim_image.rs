use crate::{
    ArchiveSource, Entry, EntryKind, MemberMetadata, MemberTime, WimImageOptions, safe_path,
};
use anyhow::{Context, Result, ensure};
use burnout_wim::sha1::{Digest, Sha1, sha1};
use burnout_wim::{
    Blob, BlobReader, Dentry, HEADER_BYTES, Header, Resource, parse_blobs, parse_metadata,
    read_resource,
};
use std::collections::{HashMap, HashSet};
use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::{
    Arc,
    mpsc::{Receiver, SyncSender, sync_channel},
};

pub(crate) const MAX_METADATA: u64 = 64 * 1024 * 1024;
pub(crate) const MAX_WRITE_IMAGES: usize = 1024;
pub(crate) const VERSION: u32 = 0x10d00;
const READ_ONLY: u32 = 0x04;
const WRITE_IN_PROGRESS: u32 = 0x40;
pub(crate) const REPARSE_FIXUP: u32 = 0x80;
const MAX_CHUNK: u64 = 64 * 1024 * 1024;
const MAX_CHUNKS: u64 = 1_000_000;
const MAX_ENTRIES: usize = 1_000_000;

pub(crate) struct WimArchive {
    parts: Vec<Part>,
    blobs: Vec<Blob>,
    members: Vec<Option<MemberStream>>,
    edit_blobs: HashMap<Digest, usize>,
    pub(crate) entries: Vec<Entry>,
    pub(crate) restore: Vec<crate::wim_restore::RestoreEntry>,
}

#[derive(Clone, Copy)]
enum MemberStream {
    Blob(usize),
    Xml(usize),
}

pub(crate) struct EditMetadata {
    pub guid: [u8; 16],
    pub flags: u32,
    pub boot_index: u32,
    pub integrity: bool,
    pub xml: Vec<u8>,
    pub images: Vec<EditImage>,
}

pub(crate) struct EditImage {
    pub original_number: Option<usize>,
    pub security: Vec<u8>,
    pub root: EditDentry,
    pub items: Vec<EditDentry>,
}

#[derive(Clone)]
pub(crate) struct EditDentry {
    pub entry: Dentry,
    pub extra: ExtraDentryMetadata,
}

#[derive(Clone, Default)]
pub(crate) struct ExtraDentryMetadata {
    pub reserved: [u8; 16],
    pub reserved_tail: [u8; 4],
    pub reparse_tail: [u8; 4],
    pub tagged: Vec<u8>,
}

pub(crate) fn numbered_member(name: &str) -> Result<(usize, &str)> {
    let (number, member) = name.split_once('/').unwrap_or((name, ""));
    let image = number
        .parse::<usize>()
        .ok()
        .filter(|&image| {
            (1..=MAX_WRITE_IMAGES).contains(&image)
                && number.as_bytes()[0].is_ascii_digit()
                && !number.starts_with('0')
        })
        .context("Use a numbered WIM member path such as 2/file.txt")?;
    Ok((image - 1, member))
}

struct Part {
    source: ArchiveSource,
    name: String,
    header: Header,
    guid: [u8; 16],
    reader: BlobReader,
    solid_size: Option<u64>,
    integrity_verified: bool,
}

impl WimArchive {
    pub(crate) fn open(
        source: ArchiveSource,
        path: &Path,
        options: crate::ArchiveReadOptions<'_>,
        extraction: bool,
    ) -> Result<(Self, usize, u64)> {
        Self::read(source, path, options, extraction, None)
    }

    pub(crate) fn open_for_edit(
        source: ArchiveSource,
        path: &Path,
    ) -> Result<(Self, EditMetadata)> {
        let mut metadata = None;
        let (archive, _, _) = Self::read(
            source,
            path,
            crate::ArchiveReadOptions {
                wim: Some(WimImageOptions {
                    show_number: true,
                    ..Default::default()
                }),
                ..Default::default()
            },
            false,
            Some(&mut metadata),
        )?;
        Ok((archive, metadata.context("Missing editable WIM metadata")?))
    }

    fn read(
        source: ArchiveSource,
        path: &Path,
        options: crate::ArchiveReadOptions<'_>,
        extraction: bool,
        edit: Option<&mut Option<EditMetadata>>,
    ) -> Result<(Self, usize, u64)> {
        let wim = options.wim.unwrap_or_default();
        let restore_security = options.wim_security_enabled();
        let mut selected = Part::open(source, path)?;
        let mut edit_metadata = if edit.is_some() {
            ensure!(
                selected.header.parts == 1
                    && selected.source.volume_count() == 1
                    && selected.header.version == VERSION,
                "Editing requires a single-file WIM 1.13 archive"
            );
            ensure!(
                selected.header.flags & (READ_ONLY | WRITE_IN_PROGRESS) == 0,
                "This WIM is read-only or an update is in progress"
            );
            selected.verify_integrity(|| Ok(()))?;
            ensure!(
                selected.header.boot_index <= selected.header.image_count,
                "Invalid WIM boot index"
            );
            ensure!(
                selected.header.image_count as usize <= MAX_WRITE_IMAGES,
                "WIM contains too many images to edit"
            );
            Some(EditMetadata {
                guid: selected.guid,
                flags: selected.header.flags & REPARSE_FIXUP,
                boot_index: selected.header.boot_index,
                integrity: selected.header.integrity.stored_bytes != 0,
                xml: selected.read_metadata(selected.header.xml)?,
                images: Vec::new(),
            })
        } else {
            None
        };
        let mut parts = open_parts(selected, path)?;
        let count = parts.iter().map(|part| part.source.volume_count()).sum();
        let length = parts.iter().try_fold(0u64, |length, part| {
            length
                .checked_add(part.source.length())
                .context("WIM size overflow")
        })?;
        let mut blobs = Vec::new();
        for part in &mut parts {
            let table = part.read_metadata(part.header.offset_table)?;
            for blob in parse_blobs(&table, &part.name)? {
                // Split tables can reference resources in another part.
                ensure!(
                    blob.part > 0 && blob.part <= part.header.parts,
                    "Invalid WIM resource part"
                );
                if blob.part == part.header.part && blob.resource.flags & Resource::FREE == 0 {
                    ensure!(blobs.len() < MAX_ENTRIES, "Too many WIM resources");
                    blobs.push(blob);
                }
            }
        }

        let mut by_hash: HashMap<Digest, usize> = HashMap::new();
        let mut images = Vec::new();
        for (index, blob) in blobs.iter().enumerate() {
            if blob.is_metadata() {
                images.push(index);
            } else if let Some(&other) = by_hash.get(&blob.hash) {
                ensure!(
                    blobs[other].bytes() == blob.bytes(),
                    "Conflicting WIM resource sizes"
                );
            } else {
                by_hash.insert(blob.hash, index);
            }
        }
        ensure!(
            images.len() == parts[0].header.image_count as usize,
            "WIM image metadata is incomplete"
        );

        let mut entries = Vec::new();
        let mut members = Vec::new();
        let mut restore = Vec::new();
        let mut path_bytes = 0usize;
        let mut retained_metadata_bytes = 0usize;
        let mut restore_metadata_bytes = 0usize;
        let numbered = wim.show_number || (images.len() != 1 && wim.number.is_none());
        for (index, image) in images.into_iter().enumerate() {
            let image_number = index + 1;
            if wim
                .number
                .is_some_and(|number| number.get() != image_number)
            {
                continue;
            }
            let blob = &blobs[image];
            ensure!(
                blob.solid.is_none(),
                "Unsupported solid WIM directory metadata"
            );
            let part = &mut parts[usize::from(blob.part) - 1];
            let bytes = part.read_metadata(blob.resource)?;
            ensure!(sha1(&bytes) == blob.hash, "WIM directory checksum mismatch");
            let mut extra = HashMap::new();
            let fix_links =
                extraction && options.wim_links && part.header.flags & REPARSE_FIXUP != 0;
            let retain_fields = edit_metadata.is_some();
            validate_tree(
                &bytes,
                (retain_fields || fix_links).then_some(&mut extra),
                retain_fields,
            )?;
            let metadata = parse_metadata(&bytes).map_err(anyhow::Error::msg)?;
            let security: Vec<Arc<[u8]>> = if extraction && restore_security {
                restore_metadata_bytes += metadata.security.iter().map(Vec::len).sum::<usize>();
                ensure!(
                    restore_metadata_bytes <= MAX_METADATA as usize,
                    "WIM extraction security metadata exceeds its size limit"
                );
                metadata.security.into_iter().map(Arc::from).collect()
            } else {
                Vec::new()
            };
            let mut seen = HashSet::new();
            for item in &metadata.entries {
                if item.path.is_empty() && !numbered {
                    continue;
                }
                path_bytes += item.path.len();
                ensure!(
                    entries.len() < MAX_ENTRIES && path_bytes <= 128 * 1024 * 1024,
                    "WIM directory metadata exceeds the entry or path limit"
                );
                let name = if numbered {
                    if item.path.is_empty() {
                        image_number.to_string()
                    } else {
                        format!("{image_number}/{}", item.path)
                    }
                } else {
                    item.path.clone()
                };
                let normalized = safe_path(&name)?;
                ensure!(
                    !normalized.as_os_str().is_empty()
                        && !name.contains('\\')
                        && !name.split('/').any(|part| part == ".")
                        && seen.insert(normalized),
                    "Invalid or duplicate WIM member {name:?}"
                );
                let kind = if item.reparse_tag.is_some() {
                    EntryKind::Special
                } else if item.is_directory() {
                    EntryKind::Directory
                } else {
                    EntryKind::File
                };
                let mut member = None;
                if kind == EntryKind::File
                    && let Some(hash) = item.data_hash()
                {
                    member = Some(*by_hash.get(hash).context("Missing WIM file resource")?);
                }
                let mtime = (item.last_write_time != 0).then(|| {
                    MemberTime::Unix((item.last_write_time / 10_000_000) as i64 - 11_644_473_600)
                });
                if extraction {
                    restore_metadata_bytes += item
                        .streams
                        .iter()
                        .map(|stream| stream.name.len() + std::mem::size_of_val(stream))
                        .sum::<usize>();
                    ensure!(
                        restore_metadata_bytes <= MAX_METADATA as usize,
                        "WIM extraction stream metadata exceeds its size limit"
                    );
                    let descriptor = if restore_security {
                        item.security_id
                            .map(|id| {
                                security
                                    .get(id as usize)
                                    .cloned()
                                    .context("Invalid WIM security descriptor index")
                            })
                            .transpose()?
                    } else {
                        None
                    };
                    restore.push(crate::wim_restore::RestoreEntry::new(
                        entries.len(),
                        image_number,
                        numbered,
                        item,
                        descriptor,
                        fix_links
                            && extra
                                .get(&item.path)
                                .is_none_or(|fields| fields.reparse_tail[2..] == [0, 0]),
                    ));
                }
                entries.push(Entry {
                    name,
                    kind,
                    size: member.map_or(0, |member| blobs[member].bytes()),
                    has_stream: kind == EntryKind::File,
                    metadata: MemberMetadata { mtime, mode: None },
                });
                members.push(member.map(MemberStream::Blob));
            }
            if let Some(edit) = &mut edit_metadata {
                let security_size = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
                retained_metadata_bytes += security_size
                    + extra
                        .values()
                        .map(|extra| extra.tagged.len())
                        .sum::<usize>();
                ensure!(
                    retained_metadata_bytes <= MAX_METADATA as usize,
                    "WIM retained metadata exceeds its size limit"
                );
                let mut items = metadata.entries.into_iter();
                let root = items
                    .next()
                    .filter(|item| item.path.is_empty() && item.is_directory())
                    .context("Invalid WIM root directory")?;
                let mut preserve = |entry: Dentry| EditDentry {
                    extra: extra.remove(&entry.path).unwrap_or_default(),
                    entry,
                };
                edit.images.push(EditImage {
                    original_number: Some(image_number),
                    security: bytes[..security_size].to_vec(),
                    root: preserve(root),
                    items: items.map(preserve).collect(),
                });
            }
        }
        if options.wim_xml && numbered {
            for (index, part) in parts.iter().enumerate() {
                let size = part.header.xml.original_bytes;
                if size != 0 {
                    ensure!(size <= MAX_METADATA, "WIM XML exceeds its size limit");
                    entries.push(Entry {
                        name: format!("[{}].xml", part.header.part),
                        kind: EntryKind::File,
                        size,
                        has_stream: true,
                        metadata: MemberMetadata::default(),
                    });
                    members.push(Some(MemberStream::Xml(index)));
                }
            }
        }
        let edit_blobs = if edit.is_some() || extraction {
            by_hash
        } else {
            HashMap::new()
        };
        if let Some(edit) = edit {
            *edit = edit_metadata;
        }
        Ok((
            Self {
                parts,
                blobs,
                members,
                edit_blobs,
                entries,
                restore,
            },
            count,
            length,
        ))
    }

    pub(crate) fn process(
        &mut self,
        mut visit: impl FnMut(&Entry, &mut dyn Read) -> Result<()>,
    ) -> Result<usize> {
        self.verify_integrity(|| Ok(()))?;
        // Burnout writes decoded bytes. A one-packet queue provides Read to the
        // extractor without buffering an entire file or writing it to disk.
        std::thread::scope(|scope| {
            let (send, receive) = sync_channel(1);
            let entries = &self.entries;
            let members = &self.members;
            let parts = &mut self.parts;
            let blobs = &self.blobs;
            let worker = std::thread::Builder::new().spawn_scoped(scope, move || {
                for &member in members.iter().flatten() {
                    let mut output = ChannelWriter(&send);
                    let result = match member {
                        MemberStream::Blob(index) => {
                            let blob = &blobs[index];
                            let part = &mut parts[usize::from(blob.part) - 1];
                            part.copy(blob, output)
                        }
                        MemberStream::Xml(index) => {
                            let part = &mut parts[index];
                            part.read_metadata(part.header.xml)
                                .and_then(|xml| Ok(output.write_all(&xml)?))
                        }
                    }
                    .map(|()| Vec::new());
                    let failed = result.is_err();
                    if send.send(result.map_err(io::Error::other)).is_err() || failed {
                        break;
                    }
                }
            })?;
            let result = (|| {
                for (entry, member) in entries.iter().zip(members) {
                    if member.is_some() {
                        let mut stream = MemberReader {
                            receive: &receive,
                            packet: Cursor::new(Vec::new()),
                            done: false,
                        };
                        visit(entry, &mut stream)?;
                        io::copy(&mut stream, &mut io::sink())?;
                    } else {
                        visit(entry, &mut io::empty())?;
                    }
                }
                Ok(entries.len())
            })();
            drop(receive);
            worker
                .join()
                .map_err(|_| anyhow::anyhow!("WIM decoder stopped unexpectedly"))?;
            result
        })
    }

    pub(crate) fn verify_integrity(&mut self, mut check: impl FnMut() -> Result<()>) -> Result<()> {
        for part in &mut self.parts {
            part.verify_integrity(&mut check)?;
        }
        Ok(())
    }

    pub(crate) fn edit_blob_size(&self, hash: &Digest) -> Result<u64> {
        let index = self
            .edit_blobs
            .get(hash)
            .context("Missing WIM file resource")?;
        Ok(self.blobs[*index].bytes())
    }

    pub(crate) fn copy_edit_blob(&mut self, hash: &Digest, output: impl Write) -> Result<()> {
        let index = self
            .edit_blobs
            .get(hash)
            .context("Missing WIM file resource")?;
        let blob = &self.blobs[*index];
        self.parts[usize::from(blob.part) - 1].copy(blob, output)
    }
}

pub(crate) fn split_identity(path: &Path) -> Option<(&str, [u8; 16], u16)> {
    if !path.extension()?.to_str()?.eq_ignore_ascii_case("swm") {
        return None;
    }
    let part = Part::open(ArchiveSource::open(path).ok()?, path).ok()?;
    (part.header.parts > 1).then_some((
        split_stem(path, part.header.part)?,
        part.guid,
        part.header.parts,
    ))
}

fn split_stem(path: &Path, part: u16) -> Option<&str> {
    let stem = path.file_stem()?.to_str()?;
    if part == 1 {
        Some(stem)
    } else {
        stem.strip_suffix(&part.to_string())
            .filter(|stem| !stem.is_empty())
    }
}

fn open_parts(selected: Part, path: &Path) -> Result<Vec<Part>> {
    let count = selected.header.parts;
    if count == 1 {
        return Ok(vec![selected]);
    }
    ensure!(count <= 256, "Too many split WIM parts");
    let current = selected.header.part;
    let extension = path
        .extension()
        .and_then(|part| part.to_str())
        .context("Invalid SWM extension")?;
    let base = split_stem(path, current).context("SWM filename does not match its part number")?;
    let mut parts = Vec::with_capacity(count as usize);
    let mut selected = Some(selected);
    let guid = selected.as_ref().unwrap().guid;
    let version = selected.as_ref().unwrap().header.version;
    for number in 1..=count {
        let part = if number == current {
            selected.take().unwrap()
        } else {
            let suffix = if number == 1 {
                String::new()
            } else {
                number.to_string()
            };
            let sibling = path.with_file_name(format!("{base}{suffix}.{extension}"));
            let source =
                ArchiveSource::open(&sibling).with_context(|| format!("Open SWM part {number}"))?;
            Part::open(source, &sibling)?
        };
        ensure!(
            part.guid == guid
                && part.header.version == version
                && part.header.part == number
                && part.header.parts == count,
            "SWM part {number} belongs to a different image set"
        );
        parts.push(part);
    }
    Ok(parts)
}

impl Part {
    fn open(mut source: ArchiveSource, path: &Path) -> Result<Self> {
        let mut bytes = [0; HEADER_BYTES];
        source.read_exact(&mut bytes).context("Read WIM header")?;
        let name = path.display().to_string();
        let header = Header::parse(&bytes, &name)?;
        for resource in [header.xml, header.boot_metadata, header.integrity] {
            if resource.stored_bytes != 0 {
                ensure!(
                    resource.offset >= HEADER_BYTES as u64
                        && resource
                            .offset
                            .checked_add(resource.stored_bytes)
                            .is_some_and(|end| end <= source.length()),
                    "WIM header resource exceeds its part"
                );
            }
        }
        Ok(Self {
            source,
            name,
            header,
            guid: bytes[0x18..0x28].try_into().unwrap(),
            reader: BlobReader::new(),
            solid_size: None,
            integrity_verified: false,
        })
    }

    fn read_metadata(&mut self, resource: Resource) -> Result<Vec<u8>> {
        ensure!(
            resource.original_bytes <= MAX_METADATA && resource.stored_bytes <= MAX_METADATA,
            "WIM metadata exceeds the 64 MiB limit"
        );
        self.validate_resource(resource)?;
        Ok(read_resource(
            &mut self.source,
            &self.header,
            &resource,
            &self.name,
        )?)
    }

    fn verify_integrity(&mut self, check: impl FnMut() -> Result<()>) -> Result<()> {
        if self.header.integrity.stored_bytes != 0 && !self.integrity_verified {
            let table = self.read_metadata(self.header.integrity)?;
            let blobs = self.header.offset_table;
            let end = blobs
                .offset
                .checked_add(blobs.stored_bytes)
                .context("Invalid WIM integrity range")?;
            ensure!(
                end <= self.source.length(),
                "WIM integrity range exceeds its part"
            );
            crate::wim_integrity::verify(&mut self.source, end, &table, check)?;
            self.integrity_verified = true;
        }
        Ok(())
    }

    fn copy(&mut self, blob: &Blob, output: impl Write) -> Result<()> {
        if let Some(run) = &blob.solid {
            if self.solid_size.is_none() {
                let mut size = 0u64;
                let mut offsets = HashSet::new();
                for resource in run.iter() {
                    ensure!(
                        offsets.insert(resource.offset),
                        "Duplicate WIM solid resource offset"
                    );
                    size = size
                        .checked_add(self.validate_solid(*resource)?)
                        .context("WIM solid resource length overflow")?;
                }
                self.solid_size = Some(size);
            }
            ensure!(
                blob.resource
                    .offset
                    .checked_add(blob.bytes())
                    .is_some_and(|end| end <= self.solid_size.unwrap()),
                "WIM file exceeds its solid resources"
            );
        } else {
            self.validate_resource(blob.resource)?;
        }

        let mut output = MemberWriter {
            output,
            digest: Sha1::new(),
            bytes: 0,
        };
        self.reader.copy(
            &mut self.source,
            &self.header,
            blob,
            &self.name,
            &mut output,
        )?;
        ensure!(
            output.bytes == blob.bytes() && output.digest.finish() == blob.hash,
            "WIM file checksum or length mismatch"
        );
        Ok(())
    }

    fn check_resource_range(&mut self, resource: Resource) -> Result<()> {
        ensure!(
            resource.flags & (Resource::SPANNED | Resource::FREE) == 0,
            "Unsupported WIM resource flags"
        );
        ensure!(
            resource.offset >= HEADER_BYTES as u64
                && resource
                    .offset
                    .checked_add(resource.stored_bytes)
                    .is_some_and(|end| end <= self.source.length()),
            "WIM resource exceeds its part"
        );
        self.source.seek(SeekFrom::Start(resource.offset))?;
        Ok(())
    }

    fn validate_resource(&mut self, resource: Resource) -> Result<()> {
        self.check_resource_range(resource)?;
        if !resource.is_compressed() {
            ensure!(
                resource.stored_bytes == resource.original_bytes,
                "Invalid WIM resource size"
            );
            return Ok(());
        }
        let original = resource.original_bytes;
        let chunk = u64::from(self.header.chunk_bytes);
        let count = chunk_count(original, chunk)?;
        let width = if original > u64::from(u32::MAX) { 8 } else { 4 };
        let data = resource
            .stored_bytes
            .checked_sub((count - 1) * width)
            .context("Incomplete WIM chunk table")?;
        let mut previous = 0;
        for index in 0..count {
            let next = if index + 1 == count {
                data
            } else {
                let mut bytes = [0; 8];
                self.source.read_exact(&mut bytes[..width as usize])?;
                u64::from_le_bytes(bytes)
            };
            ensure!(
                next > previous
                    && next <= data
                    && next - previous <= (original - index * chunk).min(chunk),
                "Invalid WIM packed chunk size"
            );
            previous = next;
        }
        Ok(())
    }

    fn validate_solid(&mut self, resource: Resource) -> Result<u64> {
        self.check_resource_range(resource)?;
        ensure!(
            resource.stored_bytes >= 16,
            "Incomplete WIM solid resource header"
        );
        let mut header = [0; 16];
        self.source.read_exact(&mut header)?;
        let original = u64::from_le_bytes(header[..8].try_into().unwrap());
        let chunk = u64::from(u32::from_le_bytes(header[8..12].try_into().unwrap()));
        let count = chunk_count(original, chunk)?;
        let data = resource
            .stored_bytes
            .checked_sub(16 + count * 4)
            .context("Incomplete WIM solid chunk table")?;
        let mut total = 0;
        for index in 0..count {
            let mut bytes = [0; 4];
            self.source.read_exact(&mut bytes)?;
            let packed = u64::from(u32::from_le_bytes(bytes));
            ensure!(
                packed > 0 && packed <= (original - index * chunk).min(chunk),
                "Invalid WIM solid chunk size"
            );
            total += packed;
        }
        ensure!(total <= data, "WIM solid chunks exceed their resource");
        Ok(original)
    }
}

fn chunk_count(original: u64, chunk: u64) -> Result<u64> {
    ensure!(
        chunk.is_power_of_two() && chunk <= MAX_CHUNK,
        "Unsupported WIM chunk size"
    );
    let count = original.div_ceil(chunk);
    ensure!(
        count > 0 && count <= MAX_CHUNKS,
        "Unsupported WIM chunk count"
    );
    Ok(count)
}

fn validate_tree(
    bytes: &[u8],
    mut extra: Option<&mut HashMap<String, ExtraDentryMetadata>>,
    retain_fields: bool,
) -> Result<()> {
    // Bound graph traversal and path expansion before decoding variable-length
    // names or following child pointers in the dependency.
    fn value<const N: usize>(bytes: &[u8], at: usize) -> Result<[u8; N]> {
        Ok(bytes
            .get(at..at + N)
            .context("Incomplete WIM directory entry")?
            .try_into()?)
    }
    fn size(bytes: &[u8], at: usize) -> Result<usize> {
        Ok(usize::try_from(u64::from_le_bytes(value(bytes, at)?))?)
    }
    fn aligned(value: usize) -> usize {
        (value + 7) & !7
    }

    let security = u32::from_le_bytes(value(bytes, 0)?) as usize;
    let descriptors = u32::from_le_bytes(value(bytes, 4)?) as usize;
    ensure!(
        (8..=bytes.len()).contains(&security) && descriptors <= MAX_ENTRIES,
        "Invalid WIM security metadata"
    );
    let root = aligned(security);
    let mut todo = vec![(root, 0usize, 0usize, String::new())];
    let mut seen = HashSet::new();
    let mut total_path = 0;
    while let Some((mut at, parent, depth, parent_name)) = todo.pop() {
        ensure!(depth <= 128, "WIM directory is too deep");
        loop {
            ensure!(
                (root..bytes.len()).contains(&at) && at.is_multiple_of(8),
                "Invalid WIM directory offset"
            );
            let length = size(bytes, at)?;
            if length <= 8 {
                break;
            }
            let end = at
                .checked_add(length)
                .filter(|&end| end <= bytes.len())
                .context("WIM directory entry exceeds metadata")?;
            ensure!(
                length >= 0x66 && seen.insert(at) && seen.len() <= MAX_ENTRIES,
                "Invalid or repeated WIM directory entry"
            );
            let name = u16::from_le_bytes(value(bytes, at + 0x64)?) as usize;
            let path = parent + name * 2 + 1;
            total_path += path;
            ensure!(
                path <= 32768 && total_path <= 128 * 1024 * 1024,
                "WIM paths exceed metadata limit"
            );
            let full_name = if let Some(extra) = extra.as_deref_mut() {
                let short = u16::from_le_bytes(value(bytes, at + 0x62)?) as usize;
                let names_end = at
                    + 0x66
                    + name
                    + short
                    + 2 * usize::from(name != 0)
                    + 2 * usize::from(short != 0);
                ensure!(
                    names_end <= end && name.is_multiple_of(2),
                    "Invalid WIM directory names"
                );
                let units: Vec<_> = bytes[at + 0x66..at + 0x66 + name]
                    .chunks_exact(2)
                    .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
                    .collect();
                let name = String::from_utf16(&units)?;
                let full_name = if parent_name.is_empty() {
                    name
                } else {
                    format!("{parent_name}/{name}")
                };
                let tagged = bytes.get(aligned(names_end)..end).unwrap_or_default();
                let attributes = u32::from_le_bytes(value(bytes, at + 0x08)?);
                let mut fields = ExtraDentryMetadata {
                    reserved: value(bytes, at + 0x18)?,
                    reserved_tail: value(bytes, at + 0x54)?,
                    reparse_tail: [0; 4],
                    tagged: if retain_fields {
                        tagged.to_vec()
                    } else {
                        Vec::new()
                    },
                };
                if attributes & burnout_wim::ATTRIBUTE_REPARSE_POINT != 0 {
                    fields.reparse_tail = value(bytes, at + 0x5c)?;
                }
                if fields.reparse_tail != [0; 4]
                    || retain_fields
                        && (!fields.tagged.is_empty()
                            || fields.reserved != [0; 16]
                            || fields.reserved_tail != [0; 4])
                {
                    extra.insert(full_name.clone(), fields);
                }
                full_name
            } else {
                String::new()
            };
            let children = size(bytes, at + 0x10)?;
            if children != 0 {
                todo.push((children, path, depth + 1, full_name));
            }
            let streams = u16::from_le_bytes(value(bytes, at + 0x60)?);
            at = aligned(end);
            for _ in 0..streams {
                let length = size(bytes, at)?;
                ensure!(length >= 0x26, "Invalid WIM alternate stream length");
                at = aligned(
                    at.checked_add(length)
                        .filter(|&end| end <= bytes.len())
                        .context("WIM alternate stream exceeds metadata")?,
                );
            }
            if depth == 0 {
                break;
            }
        }
    }
    Ok(())
}

struct MemberWriter<W> {
    output: W,
    digest: Sha1,
    bytes: u64,
}

impl<W: Write> Write for MemberWriter<W> {
    fn write(&mut self, input: &[u8]) -> io::Result<usize> {
        let count = self.output.write(input)?;
        self.digest.update(&input[..count]);
        self.bytes += count as u64;
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.output.flush()
    }
}

struct ChannelWriter<'a>(&'a SyncSender<io::Result<Vec<u8>>>);

impl Write for ChannelWriter<'_> {
    fn write(&mut self, input: &[u8]) -> io::Result<usize> {
        for packet in input.chunks(64 * 1024) {
            self.0
                .send(Ok(packet.to_vec()))
                .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "WIM extraction stopped"))?;
        }
        Ok(input.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct MemberReader<'a> {
    receive: &'a Receiver<io::Result<Vec<u8>>>,
    packet: Cursor<Vec<u8>>,
    done: bool,
}

impl Read for MemberReader<'_> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if self.done || output.is_empty() {
            return Ok(0);
        }
        if self.packet.position() == self.packet.get_ref().len() as u64 {
            let packet = self.receive.recv().map_err(|_| {
                io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "WIM decoder ended before this file",
                )
            })??;
            self.done = packet.is_empty();
            self.packet = Cursor::new(packet);
        }
        self.packet.read(output)
    }
}
