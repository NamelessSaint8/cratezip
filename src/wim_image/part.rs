use super::{
    EditMetadata, HashingWriter, MAX_ENTRIES, MAX_METADATA, MAX_WRITE_IMAGES, READ_ONLY,
    REPARSE_FIXUP, VERSION, WRITE_IN_PROGRESS,
};
use crate::ArchiveSource;
use anyhow::{Context, Result, ensure};
use burnout_wim::sha1::Digest;
use burnout_wim::{
    Blob, BlobReader, BlobRequest, HEADER_BYTES, Header, Resource, ResourceContext, ResourceLimits,
    parse_blobs,
};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;

const RESOURCE_LIMITS: ResourceLimits = ResourceLimits {
    minimum_offset: HEADER_BYTES as u64,
    max_chunk_bytes: 64 * 1024 * 1024,
    max_chunks: 1_000_000,
    max_index_entries: MAX_METADATA as usize / std::mem::size_of::<u64>(),
    max_cached_resources: 4096,
};

pub(super) struct Part {
    pub(super) source: ArchiveSource,
    name: String,
    pub(super) header: Header,
    guid: [u8; 16],
    reader: BlobReader,
    integrity_verified: bool,
}

// Shared admission for the WIM reader and header-only multipart identity checks.
fn read_wim_header(input: &mut impl Read, length: u64, name: &str) -> Result<(Header, [u8; 16])> {
    let mut bytes = [0; HEADER_BYTES];
    input.read_exact(&mut bytes).context("Read WIM header")?;
    let header = Header::parse(&bytes, name)?;
    for resource in [header.xml, header.boot_metadata, header.integrity] {
        ensure!(
            resource.stored_bytes == 0 || RESOURCE_LIMITS.resource_end(&resource, length).is_some(),
            "WIM header resource exceeds its part"
        );
    }
    Ok((header, bytes[0x18..0x28].try_into().unwrap()))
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
            reader: BlobReader::with_limits(RESOURCE_LIMITS),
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
        Ok(ResourceContext::new(&resource, &self.name, RESOURCE_LIMITS)
            .read_resource(&mut self.source, &self.header)?)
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
        let mut output = HashingWriter::new(output);
        self.reader.copy_blob(
            &mut self.source,
            BlobRequest {
                header: &self.header,
                blob,
                name: &self.name,
            },
            &mut output,
        )?;
        let (bytes, digest) = output.finish();
        ensure!(
            bytes == blob.bytes() && digest == blob.hash,
            "WIM file checksum or length mismatch"
        );
        Ok(bytes)
    }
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
