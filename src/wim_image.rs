use crate::{ArchiveSource, Entry, WimImageOptions};
use anyhow::{Context, Result, ensure};
use burnout_wim::sha1::{Digest, Sha1};
use burnout_wim::{Blob, Dentry};
use std::collections::HashMap;
use std::io::{self, Write};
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
const MEMBER_WRITE_BYTES: usize = 64 * 1024;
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
        for image_number in wim.number.map_or(1..=resources.images.len(), |number| {
            number.get()..=number.get().min(resources.images.len())
        }) {
            catalogue.read_image(&mut parts, &resources, image_number)?;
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

    pub(crate) fn write_members<W: Write>(
        &mut self,
        open: impl FnMut(&Entry) -> Result<Option<W>>,
    ) -> Result<usize> {
        self.verify_integrity(|| Ok(()))?;
        // Decode ahead by one bounded packet while the caller creates and
        // writes the current file. Keep the output writer on the caller's
        // thread, so it can also be a non-Send manifest writer.
        std::thread::scope(|scope| {
            let (send, receive) = sync_channel(1);
            let entries = &self.entries;
            let members = &self.members;
            let parts = &mut self.parts;
            let blobs = &self.blobs;
            let worker = std::thread::Builder::new()
                .spawn_scoped(scope, move || decode_members(parts, blobs, members, &send))?;
            let result = write_received(entries, members, &receive, open);
            drop(receive);
            worker
                .join()
                .map_err(|_| anyhow::anyhow!("WIM decoder stopped unexpectedly"))?;
            result
        })
    }

    pub(crate) fn test(&mut self) -> Result<usize> {
        self.verify_integrity(|| Ok(()))?;
        for &member in &self.members {
            write_member(&mut self.parts, &self.blobs, member, &mut io::sink())?;
        }
        Ok(self.entries.len())
    }

    pub(crate) fn verify_integrity(&mut self, mut check: impl FnMut() -> Result<()>) -> Result<()> {
        for part in &mut self.parts {
            part.verify_integrity(&mut check)?;
        }
        Ok(())
    }

    pub(crate) fn copy_edit_blob(
        &mut self,
        hash: &Digest,
        output: impl Write,
        limit: u64,
    ) -> Result<u64> {
        let index = self
            .edit_blobs
            .get(hash)
            .context("Missing WIM file resource")?;
        let blob = &self.blobs[*index];
        let size = blob.bytes();
        ensure!(
            size <= limit,
            "WIM resource of {size} bytes exceeds its {limit}-byte limit"
        );
        self.parts[usize::from(blob.part) - 1].copy(blob, output)
    }
}

fn write_member(
    parts: &mut [Part],
    blobs: &[Blob],
    member: Option<MemberStream>,
    output: &mut dyn Write,
) -> Result<u64> {
    match member {
        Some(MemberStream::Blob(index)) => {
            let blob = &blobs[index];
            parts[usize::from(blob.part) - 1].copy(blob, output)
        }
        Some(MemberStream::Xml(index)) => {
            let part = &mut parts[index];
            let xml = part.read_metadata(part.header.xml)?;
            output.write_all(&xml)?;
            Ok(xml.len() as u64)
        }
        None => Ok(0),
    }
}

enum MemberPacket {
    Data(Vec<u8>),
    Complete,
}

type PacketResult = io::Result<MemberPacket>;

fn decode_members(
    parts: &mut [Part],
    blobs: &[Blob],
    members: &[Option<MemberStream>],
    send: &SyncSender<PacketResult>,
) {
    let mut output = PacketWriter(send);
    for &member in members.iter().flatten() {
        let result = write_member(parts, blobs, Some(member), &mut output)
            .map(|_| MemberPacket::Complete)
            .map_err(io::Error::other);
        let failed = result.is_err();
        if send.send(result).is_err() || failed {
            break;
        }
    }
}

fn write_received<W: Write>(
    entries: &[Entry],
    members: &[Option<MemberStream>],
    receive: &Receiver<PacketResult>,
    mut open: impl FnMut(&Entry) -> Result<Option<W>>,
) -> Result<usize> {
    for (entry, member) in entries.iter().zip(members) {
        entry.write_verified(open(entry)?, |output| match member {
            Some(_) => receive_member(receive, output),
            None => Ok(0),
        })?;
    }
    Ok(entries.len())
}

fn receive_member(receive: &Receiver<PacketResult>, output: &mut dyn Write) -> Result<u64> {
    let mut bytes = 0u64;
    loop {
        match receive.recv().map_err(|_| {
            io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "WIM decoder ended before this file",
            )
        })?? {
            MemberPacket::Data(packet) => {
                output.write_all(&packet)?;
                bytes += packet.len() as u64;
            }
            MemberPacket::Complete => return Ok(bytes),
        }
    }
}

struct PacketWriter<'a>(&'a SyncSender<PacketResult>);

impl Write for PacketWriter<'_> {
    fn write(&mut self, input: &[u8]) -> io::Result<usize> {
        for packet in input.chunks(MEMBER_WRITE_BYTES) {
            self.0
                .send(Ok(MemberPacket::Data(packet.to_vec())))
                .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "WIM extraction stopped"))?;
        }
        Ok(input.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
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

#[cfg(test)]
mod tests;
