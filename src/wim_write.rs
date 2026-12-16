use crate::{
    InputEntry,
    edit::validate_layout,
    wim_image::{EditImage, EditMetadata, MAX_METADATA, VERSION},
};
use anyhow::{Context, Result, ensure};
use burnout_wim::{
    ATTRIBUTE_DIRECTORY, Dentry, HEADER_BYTES, Resource,
    sha1::{Digest, Sha1, sha1},
};
use quick_xml::{
    Reader, Writer,
    events::{BytesText, Event},
};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    time::{SystemTime, UNIX_EPOCH},
};

const DENTRY_SIZE: usize = 0x66;
const MAX_RESOURCE_BYTES: u64 = (1 << 56) - 1;
const NORMAL_FILE: u32 = 0x80;

pub(crate) fn create(items: &[InputEntry], output: &mut File) -> Result<()> {
    let mut guid = [0; 16];
    getrandom::fill(&mut guid).context("Generate WIM image identifier")?;
    let mut writer = WimWriter::new(
        output,
        EditMetadata {
            guid,
            flags: 0,
            boot_index: 0,
            xml: Vec::new(),
            images: vec![EditImage {
                security: [8, 0, 0, 0, 0, 0, 0, 0].to_vec(),
                root: entry(String::new(), true, 0),
                items: Vec::new(),
            }],
        },
    )?;
    for item in items {
        writer.add(0, item, &item.name, None)?;
    }
    writer.finish()
}

pub(crate) struct WimWriter<'a> {
    output: &'a mut File,
    guid: [u8; 16],
    flags: u32,
    boot_index: u32,
    xml: Vec<u8>,
    images: Vec<ImageWriter>,
    blobs: BTreeMap<Digest, (Resource, u32)>,
}

struct ImageWriter {
    root: Dentry,
    security: Vec<u8>,
    items: BTreeMap<String, Dentry>,
    total_file_bytes: u64,
}

impl<'a> WimWriter<'a> {
    pub(crate) fn new(output: &'a mut File, metadata: EditMetadata) -> Result<Self> {
        output.write_all(&[0; HEADER_BYTES])?;
        Ok(Self {
            output,
            guid: metadata.guid,
            flags: metadata.flags,
            boot_index: metadata.boot_index,
            xml: metadata.xml,
            images: metadata
                .images
                .into_iter()
                .map(|image| ImageWriter {
                    root: image.root,
                    security: image.security,
                    items: BTreeMap::new(),
                    total_file_bytes: 0,
                })
                .collect(),
            blobs: BTreeMap::new(),
        })
    }

    pub(crate) fn add(
        &mut self,
        image: usize,
        item: &InputEntry,
        name: &str,
        previous: Option<Dentry>,
    ) -> Result<()> {
        let metadata = item.path.symlink_metadata()?;
        ensure!(
            if item.directory {
                metadata.is_dir()
            } else {
                metadata.is_file()
            },
            "WIM source type changed: {}",
            item.path.display()
        );
        let mut entry = previous.unwrap_or_else(|| entry(name.to_owned(), item.directory, 0));
        if entry.creation_time == 0 {
            entry.creation_time = metadata.created().ok().map_or(0, filetime);
        }
        entry.last_access_time = metadata.accessed().ok().map_or(0, filetime);
        entry.last_write_time = metadata.modified().ok().map_or(0, filetime);
        let input: Box<dyn Read> = if item.directory {
            Box::new(io::empty())
        } else {
            Box::new(File::open(&item.path)?)
        };
        self.write_member(
            image,
            entry,
            name,
            if item.directory { 0 } else { item.size },
            input,
        )
    }

    pub(crate) fn write_member(
        &mut self,
        image: usize,
        mut entry: Dentry,
        name: &str,
        bytes: u64,
        input: impl Read,
    ) -> Result<()> {
        ensure!(
            !name.contains('\\')
                && !name.chars().any(char::is_control)
                && name.split('/').count() <= 128
                && name.len() <= 8192,
            "Unsupported WIM member path {name:?}"
        );
        if entry.path.rsplit('/').next() != name.rsplit('/').next() {
            entry.short_name.clear();
        }
        entry.path = name.to_owned();
        entry.hash = [0; 20];
        let is_file = !entry.is_directory();
        if is_file {
            entry.hash = self
                .store_file(input, bytes)
                .with_context(|| format!("Write WIM member {name:?}"))?;
        }
        let image = &mut self.images[image];
        if is_file {
            image.total_file_bytes = image
                .total_file_bytes
                .checked_add(bytes)
                .context("WIM file size total overflow")?;
        }
        ensure!(
            image.items.insert(name.to_owned(), entry).is_none(),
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
            let (directory, image_stats) = image.finish()?;
            let resource = write_resource(self.output, &directory, Resource::METADATA)?;
            directories.push((resource, sha1(&directory)));
            stats.push(image_stats);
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
        self.output.rewind()?;
        self.output.write_all(&header)?;
        Ok(())
    }
}

impl ImageWriter {
    fn finish(&mut self) -> Result<(Vec<u8>, ImageStats)> {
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
                .map(|entry| (entry.path.as_str(), entry.is_directory())),
        )?;
        let dirs = self
            .items
            .values()
            .filter(|item| item.is_directory())
            .count();
        let stats = ImageStats {
            files: self.items.len() - dirs,
            dirs,
            bytes: self.total_file_bytes,
        };
        Ok((
            directory_metadata(&self.security, &self.root, &self.items)?,
            stats,
        ))
    }
}

fn entry(path: String, directory: bool, modified: u64) -> Dentry {
    Dentry {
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
    root: &Dentry,
    items: &BTreeMap<String, Dentry>,
) -> Result<Vec<u8>> {
    let mut groups = BTreeMap::<&str, Vec<&Dentry>>::new();
    for entry in items.values() {
        let parent = entry.path.rsplit_once('/').map_or("", |(parent, _)| parent);
        groups.entry(parent).or_default().push(entry);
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
            let name = child.path.rsplit('/').next().expect("member has a name");
            write_dentry(&mut bytes, child, name)?;
            if child.is_directory() {
                pending.push((&child.path, entry_at));
            }
        }
        bytes.extend([0; 8]);
    }
    ensure!(groups.is_empty(), "A WIM member has no parent directory");
    Ok(bytes)
}

fn write_dentry(bytes: &mut Vec<u8>, entry: &Dentry, name: &str) -> Result<()> {
    let long = name.encode_utf16().count() * 2;
    let short = entry.short_name.encode_utf16().count() * 2;
    let length =
        (DENTRY_SIZE + long + short + 2 * usize::from(long != 0) + 2 * usize::from(short != 0))
            .next_multiple_of(8);
    let start = bytes.len();
    ensure!(
        start + length + 8 <= MAX_METADATA as usize,
        "WIM directory metadata exceeds its size limit"
    );
    let mut dentry = [0; DENTRY_SIZE];
    dentry[..8].copy_from_slice(&(length as u64).to_le_bytes());
    dentry[8..12].copy_from_slice(&entry.attributes.to_le_bytes());
    dentry[12..16].copy_from_slice(&entry.security_id.unwrap_or(u32::MAX).to_le_bytes());
    dentry[0x28..0x30].copy_from_slice(&entry.creation_time.to_le_bytes());
    dentry[0x30..0x38].copy_from_slice(&entry.last_access_time.to_le_bytes());
    dentry[0x38..0x40].copy_from_slice(&entry.last_write_time.to_le_bytes());
    dentry[0x40..0x54].copy_from_slice(&entry.hash);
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
    bytes.resize(start + length, 0);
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
}

fn xml_metadata(existing: &[u8], packed: u64, images: &[ImageStats]) -> Result<Vec<u8>> {
    let xml = if existing.is_empty() {
        let [stats] = images else {
            anyhow::bail!("WIM XML is missing image metadata");
        };
        let now = filetime(SystemTime::now());
        let time = format!(
            "<HIGHPART>0x{:08X}</HIGHPART><LOWPART>0x{:08X}</LOWPART>",
            now >> 32,
            now as u32
        );
        format!(
            "<WIM><TOTALBYTES>{}</TOTALBYTES><IMAGE INDEX=\"1\"><NAME>1</NAME><DIRCOUNT>{}</DIRCOUNT><FILECOUNT>{}</FILECOUNT><TOTALBYTES>{}</TOTALBYTES><CREATIONTIME>{time}</CREATIONTIME><LASTMODIFICATIONTIME>{time}</LASTMODIFICATIONTIME></IMAGE></WIM>",
            packed, stats.dirs, stats.files, stats.bytes
        )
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

fn update_xml(xml: &str, packed: u64, images: &[ImageStats]) -> Result<String> {
    let mut reader = Reader::from_str(xml);
    let mut writer = Writer::new(Vec::with_capacity(xml.len()));
    let mut parents: Vec<Vec<u8>> = Vec::new();
    let mut replacement = None;
    let mut current_image = None;
    let mut seen = vec![false; images.len()];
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
                                (1..=images.len()).contains(&index),
                                "Invalid WIM XML image index"
                            );
                            ensure!(!seen[index - 1], "Duplicate WIM XML image index");
                            seen[index - 1] = true;
                            current_image = Some(&images[index - 1]);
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
                parents.pop();
            }
            Event::Eof => {
                ensure!(
                    parents.is_empty() && seen.into_iter().all(|present| present),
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
