use crate::{
    InputEntry, WimCaptureOptions, WimImageOptions,
    wim_image::{
        EditDentry, EditImage, EditMetadata, HashingWriter, MAX_WRITE_IMAGES, VERSION, WimArchive,
        numbered_member,
    },
};
use anyhow::{Context, Result, ensure};
use burnout_wim::{
    ATTRIBUTE_DIRECTORY, Dentry, HEADER_BYTES, Resource,
    sha1::{Digest, sha1},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    time::{SystemTime, UNIX_EPOCH},
};

mod capture;
mod directory;
mod image;
mod xml;
use image::{ImageStats, ImageWriter};
use xml::xml_metadata;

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
        writer.add(MemberPath { image, name }, item, None)?;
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

pub(crate) struct MemberPath<'a> {
    pub(crate) image: usize,
    pub(crate) name: &'a str,
}

pub(crate) struct MemberMove<'a> {
    pub(crate) source: usize,
    pub(crate) destination: MemberPath<'a>,
    pub(crate) entry: EditDentry,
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
            images: metadata.images.into_iter().map(ImageWriter::new).collect(),
            blobs: BTreeMap::new(),
            capture,
        })
    }

    pub(crate) fn retain_member(
        &mut self,
        archive: &mut WimArchive,
        destination: MemberPath<'_>,
        entry: EditDentry,
    ) -> Result<()> {
        self.retain_resources(archive, &entry.entry, false)?;
        self.images[destination.image].insert_member(entry, destination.name)
    }

    pub(crate) fn move_member(
        &mut self,
        archive: &mut WimArchive,
        movement: MemberMove<'_>,
    ) -> Result<()> {
        let MemberMove {
            source,
            destination,
            entry: mut item,
        } = movement;
        let image = destination.image;
        if let Some(id) = item.entry.security_id {
            item.entry.security_id = Some(self.translate_security(source, image, id)?);
        }
        item.entry.hard_link_group =
            self.images[image].moved_link(source, item.entry.hard_link_group)?;
        self.retain_member(archive, destination, item)
    }

    fn translate_security(&mut self, source: usize, image: usize, id: u32) -> Result<u32> {
        let key = (source, id);
        if let Some(translated) = self.images[image].translated_security(key) {
            return Ok(translated);
        }
        let descriptor = self.images[source].security_descriptor(id)?.to_vec();
        self.images[image].translate_security(key, &descriptor)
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
        for hash in resource_hashes(entry, !replaced || entry.is_directory()) {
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

    fn store_file(&mut self, input: impl Read, bytes: u64) -> Result<Digest> {
        ensure!(
            bytes <= MAX_RESOURCE_BYTES,
            "WIM member exceeds the format size limit"
        );
        let offset = self.output.stream_position()?;
        let mut output = HashingWriter::new(&mut *self.output);
        io::copy(&mut input.take(bytes + 1), &mut output)?;
        let (count, hash) = output.finish();
        ensure!(count == bytes, "WIM source changed size");
        if bytes == 0 {
            return Ok([0; 20]);
        }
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

        self.write_header(&directories, table, xml)
    }

    fn write_header(
        &mut self,
        directories: &[(Resource, Digest)],
        table: Resource,
        xml: Resource,
    ) -> Result<()> {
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
            let integrity = crate::wim_integrity::create(self.output, xml.offset)?;
            self.output.seek(SeekFrom::Start(offset))?;
            let resource = write_resource(self.output, &integrity, Resource::METADATA)?;
            header[0x7c..0x94].copy_from_slice(&resource_header(resource));
        }
        self.output.rewind()?;
        self.output.write_all(&header)?;
        Ok(())
    }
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
    let mut bytes = [0; 50];
    bytes[..24].copy_from_slice(&resource_header(resource));
    bytes[24..26].copy_from_slice(&1u16.to_le_bytes());
    bytes[26..30].copy_from_slice(&references.to_le_bytes());
    bytes[30..].copy_from_slice(&hash);
    output.write_all(&bytes)?;
    Ok(())
}

fn resource_hashes(entry: &Dentry, keep_main: bool) -> impl Iterator<Item = &Digest> {
    std::iter::once(&entry.hash)
        .filter(move |_| keep_main)
        .chain(
            entry
                .streams
                .iter()
                .filter(move |stream| keep_main || !stream.name.is_empty())
                .map(|stream| &stream.hash),
        )
        .filter(|&&hash| hash != [0; 20])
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

#[cfg(test)]
mod tests;
