use crate::{ArchiveSource, Entry, WimImageOptions};
use anyhow::{Context, Result};
use burnout_wim::sha1::{Digest, Sha1};
use burnout_wim::{Blob, Dentry};
use std::collections::HashMap;
use std::io::{self, Cursor, Read, Write};
use std::path::Path;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

mod catalogue;
mod part;
mod tree;

use catalogue::Catalogue;
pub(crate) use part::split_identity;
use part::{Part, Resources, open_parts};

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

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReadMode {
    List,
    Extract,
    Edit,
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

#[derive(Clone, Default, PartialEq, Eq)]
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
                && matches!(number.as_bytes().first(), Some(b'1'..=b'9'))
        })
        .context("Use a numbered WIM member path such as 2/file.txt")?;
    Ok((image - 1, member))
}

impl WimArchive {
    pub(crate) fn open(
        source: ArchiveSource,
        path: &Path,
        options: crate::ArchiveReadOptions<'_>,
        extraction: bool,
    ) -> Result<(Self, usize, u64)> {
        let mode = if extraction {
            ReadMode::Extract
        } else {
            ReadMode::List
        };
        let (archive, count, length, _) = Self::read(source, path, options, mode)?;
        Ok((archive, count, length))
    }

    pub(crate) fn open_for_edit(
        source: ArchiveSource,
        path: &Path,
    ) -> Result<(Self, EditMetadata)> {
        let (archive, _, _, metadata) = Self::read(
            source,
            path,
            crate::ArchiveReadOptions {
                wim: Some(WimImageOptions {
                    show_number: true,
                    ..Default::default()
                }),
                ..Default::default()
            },
            ReadMode::Edit,
        )?;
        Ok((archive, metadata.context("Missing editable WIM metadata")?))
    }

    fn read(
        source: ArchiveSource,
        path: &Path,
        options: crate::ArchiveReadOptions<'_>,
        mode: ReadMode,
    ) -> Result<(Self, usize, u64, Option<EditMetadata>)> {
        let wim = options.wim.unwrap_or_default();
        let mut selected = Part::open(source, path)?;
        let edit_metadata = (mode == ReadMode::Edit)
            .then(|| selected.edit_metadata())
            .transpose()?;
        let mut parts = open_parts(selected, path)?;
        let count = parts.iter().map(|part| part.source.volume_count()).sum();
        let length = parts.iter().try_fold(0u64, |length, part| {
            length
                .checked_add(part.source.length())
                .context("WIM size overflow")
        })?;
        let resources = Resources::read(&mut parts)?;
        let numbered = wim.show_number || (resources.images.len() != 1 && wim.number.is_none());
        let mut catalogue =
            Catalogue::new(numbered, options, mode == ReadMode::Extract, edit_metadata);
        for image_number in 1..=resources.images.len() {
            if wim.number.is_none_or(|number| number.get() == image_number) {
                catalogue.read_image(&mut parts, &resources, image_number)?;
            }
        }
        if options.wim_xml && numbered {
            catalogue.add_xml(&parts)?;
        }
        let edit_blobs = if mode != ReadMode::List {
            resources.by_hash
        } else {
            HashMap::new()
        };
        Ok((
            Self {
                parts,
                blobs: resources.blobs,
                members: catalogue.members,
                edit_blobs,
                entries: catalogue.entries,
                restore: catalogue.restore,
            },
            count,
            length,
            catalogue.edit,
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
                decode_members(parts, blobs, members, &send);
            })?;
            let result = visit_members(entries, members, &receive, &mut visit);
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

fn decode_members(
    parts: &mut [Part],
    blobs: &[Blob],
    members: &[Option<MemberStream>],
    send: &SyncSender<io::Result<Vec<u8>>>,
) {
    for &member in members.iter().flatten() {
        let mut output = ChannelWriter(send);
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
}

fn visit_members(
    entries: &[Entry],
    members: &[Option<MemberStream>],
    receive: &Receiver<io::Result<Vec<u8>>>,
    mut visit: impl FnMut(&Entry, &mut dyn Read) -> Result<()>,
) -> Result<usize> {
    for (entry, member) in entries.iter().zip(members) {
        if member.is_some() {
            let mut stream = MemberReader {
                receive,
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
}

pub(crate) struct HashingWriter<W> {
    output: W,
    digest: Sha1,
    bytes: u64,
}

impl<W: Write> HashingWriter<W> {
    pub(crate) fn new(output: W) -> Self {
        Self {
            output,
            digest: Sha1::new(),
            bytes: 0,
        }
    }

    pub(crate) fn finish(self) -> (u64, Digest) {
        (self.bytes, self.digest.finish())
    }
}

impl<W: Write> Write for HashingWriter<W> {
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
