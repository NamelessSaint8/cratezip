use super::{
    EditMetadata, HashingWriter, MAX_CHUNK, MAX_CHUNKS, MAX_ENTRIES, MAX_METADATA,
    MAX_WRITE_IMAGES, READ_ONLY, REPARSE_FIXUP, VERSION, WRITE_IN_PROGRESS,
};
use crate::ArchiveSource;
use anyhow::{Context, Result, ensure};
use burnout_wim::sha1::Digest;
use burnout_wim::{Blob, BlobReader, HEADER_BYTES, Header, Resource, parse_blobs, read_resource};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

pub(super) struct Part {
    pub(super) source: ArchiveSource,
    name: String,
    pub(super) header: Header,
    guid: [u8; 16],
    reader: BlobReader,
    solid_size: Option<u64>,
    integrity_verified: bool,
}

// Shared admission for the WIM reader and header-only multipart identity checks.
fn read_wim_header(input: &mut impl Read, length: u64, name: &str) -> Result<(Header, [u8; 16])> {
    let mut bytes = [0; HEADER_BYTES];
    input.read_exact(&mut bytes).context("Read WIM header")?;
    let header = Header::parse(&bytes, name)?;
    for resource in [header.xml, header.boot_metadata, header.integrity] {
        ensure!(
            resource.stored_bytes == 0 || resource_in_part(resource, length),
            "WIM header resource exceeds its part"
        );
    }
    Ok((header, bytes[0x18..0x28].try_into().unwrap()))
}

fn resource_in_part(resource: Resource, length: u64) -> bool {
    resource.offset >= HEADER_BYTES as u64
        && resource
            .offset
            .checked_add(resource.stored_bytes)
            .is_some_and(|end| end <= length)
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

pub(crate) fn split_identity(path: &Path) -> Option<(&str, [u8; 16], u16)> {
    if !path.extension()?.to_str()?.eq_ignore_ascii_case("swm") {
        return None;
    }
    let metadata = fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() < HEADER_BYTES as u64 {
        return None;
    }
    let mut file = File::open(path).ok()?;
    let (header, guid) =
        read_wim_header(&mut file, metadata.len(), &path.to_string_lossy()).ok()?;
    (header.parts > 1).then_some((split_stem(path, header.part)?, guid, header.parts))
}

pub(super) fn open_parts(selected: Part, path: &Path) -> Result<Vec<Part>> {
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
    for number in (1..current).chain(current + 1..=count) {
        let sibling = path.with_file_name(if number == 1 {
            format!("{base}.{extension}")
        } else {
            format!("{base}{number}.{extension}")
        });
        let source =
            ArchiveSource::open(&sibling).with_context(|| format!("Open SWM part {number}"))?;
        let part = Part::open(source, &sibling)?;
        ensure!(
            part.guid == selected.guid
                && part.header.version == selected.header.version
                && part.header.part == number
                && part.header.parts == count,
            "SWM part {number} belongs to a different image set"
        );
        parts.push(part);
    }
    parts.insert(usize::from(current) - 1, selected);
    Ok(parts)
}

impl Part {
    pub(super) fn open(mut source: ArchiveSource, path: &Path) -> Result<Self> {
        let name = path.display().to_string();
        let length = source.length();
        let (header, guid) = read_wim_header(&mut source, length, &name)?;
        Ok(Self {
            source,
            name,
            header,
            guid,
            reader: BlobReader::new(),
            solid_size: None,
            integrity_verified: false,
        })
    }

    pub(super) fn edit_metadata(&mut self) -> Result<EditMetadata> {
        ensure!(
            self.header.parts == 1
                && self.source.volume_count() == 1
                && self.header.version == VERSION,
            "Editing requires a single-file WIM 1.13 archive"
        );
        ensure!(
            self.header.flags & (READ_ONLY | WRITE_IN_PROGRESS) == 0,
            "This WIM is read-only or an update is in progress"
        );
        self.verify_integrity(|| Ok(()))?;
        ensure!(
            self.header.boot_index <= self.header.image_count,
            "Invalid WIM boot index"
        );
        ensure!(
            self.header.image_count as usize <= MAX_WRITE_IMAGES,
            "WIM contains too many images to edit"
        );
        Ok(EditMetadata {
            guid: self.guid,
            flags: self.header.flags & REPARSE_FIXUP,
            boot_index: self.header.boot_index,
            integrity: self.header.integrity.stored_bytes != 0,
            xml: self.read_metadata(self.header.xml)?,
            images: Vec::new(),
        })
    }

    pub(super) fn read_metadata(&mut self, resource: Resource) -> Result<Vec<u8>> {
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

    pub(super) fn verify_integrity(&mut self, check: impl FnMut() -> Result<()>) -> Result<()> {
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

    pub(super) fn copy(&mut self, blob: &Blob, output: impl Write) -> Result<u64> {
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

        let mut output = HashingWriter::new(output);
        self.reader.copy(
            &mut self.source,
            &self.header,
            blob,
            &self.name,
            &mut output,
        )?;
        let (bytes, digest) = output.finish();
        ensure!(
            bytes == blob.bytes() && digest == blob.hash,
            "WIM file checksum or length mismatch"
        );
        Ok(bytes)
    }

    fn check_resource_range(&mut self, resource: Resource) -> Result<()> {
        ensure!(
            resource.flags & (Resource::SPANNED | Resource::FREE) == 0,
            "Unsupported WIM resource flags"
        );
        ensure!(
            resource_in_part(resource, self.source.length()),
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
                next <= data
                    && valid_chunk_size(next.saturating_sub(previous), original, index, chunk),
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
                valid_chunk_size(packed, original, index, chunk),
                "Invalid WIM solid chunk size"
            );
            total += packed;
        }
        ensure!(total <= data, "WIM solid chunks exceed their resource");
        Ok(original)
    }
}

fn valid_chunk_size(packed: u64, original: u64, index: u64, chunk: u64) -> bool {
    (1..=(original - index * chunk).min(chunk)).contains(&packed)
}

fn chunk_count(original: u64, chunk: u64) -> Result<u64> {
    ensure!(
        chunk.is_power_of_two() && chunk <= MAX_CHUNK,
        "Unsupported WIM chunk size"
    );
    let count = original.div_ceil(chunk);
    ensure!(
        (1..=MAX_CHUNKS).contains(&count),
        "Unsupported WIM chunk count"
    );
    Ok(count)
}

pub(super) struct Resources {
    pub(super) blobs: Vec<Blob>,
    pub(super) by_hash: HashMap<Digest, usize>,
    pub(super) images: Vec<usize>,
}

impl Resources {
    pub(super) fn read(parts: &mut [Part]) -> Result<Self> {
        let blobs = read_blobs(parts)?;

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
        Ok(Self {
            blobs,
            by_hash,
            images,
        })
    }
}

fn read_blobs(parts: &mut [Part]) -> Result<Vec<Blob>> {
    let mut blobs = Vec::new();
    for part in parts.iter_mut() {
        let table = part.read_metadata(part.header.offset_table)?;
        for blob in parse_blobs(&table, &part.name)? {
            // Split tables can reference resources in another part.
            ensure!(
                (1..=part.header.parts).contains(&blob.part),
                "Invalid WIM resource part"
            );
            if blob.part == part.header.part && blob.resource.flags & Resource::FREE == 0 {
                ensure!(blobs.len() < MAX_ENTRIES, "Too many WIM resources");
                blobs.push(blob);
            }
        }
    }
    Ok(blobs)
}
