use super::{ArchiveSource, Entry, EntryKind, Format, ar_cpio, safe_path, streams};
use anyhow::{Context, Result, bail, ensure};
use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

const MAX_MEMBERS: usize = 1024;
const MAX_ENTRIES: usize = 200_000;
const MAX_OUTPUT: u64 = 128 << 30;
const MAX_NAMES: usize = 64 << 20;
const MAX_PADDING: usize = 16 << 20;

pub(super) struct Initramfs {
    source: ArchiveSource,
}

fn encoding(magic: &[u8]) -> Option<Format> {
    if magic.starts_with(&[0x1f, 0x8b, 8]) {
        Some(Format::Gzip)
    } else if magic.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) {
        Some(Format::Zstd)
    } else if [b"070701", b"070702"]
        .iter()
        .any(|signature| magic.starts_with(*signature))
    {
        Some(Format::Cpio)
    } else {
        None
    }
}

impl Initramfs {
    pub(crate) fn detects(source: &mut ArchiveSource, magic: &[u8], path: &Path) -> Result<bool> {
        let base = super::split::archive_base(path).to_ascii_lowercase();
        let named = base.starts_with("initramfs") || base.starts_with("initrd");
        let format = encoding(magic);
        if named && (format.is_some() || magic.first() == Some(&0)) {
            return Ok(true);
        }
        let Some(format @ (Format::Gzip | Format::Zstd)) = format else {
            return Ok(false);
        };
        // Only probe a few decoded bytes; arbitrary .gz/.zst still use their ordinary path.
        let mut first = [0; 6];
        let result = streams::reader(format, &mut *source)?.read_exact(&mut first);
        source.seek(SeekFrom::Start(0))?;
        Ok(result.is_ok() && encoding(&first) == Some(Format::Cpio))
    }

    pub(crate) fn open(source: ArchiveSource) -> Self {
        Self { source }
    }

    pub(super) fn inspect(&mut self) -> Result<Vec<Entry>> {
        let mut all = Vec::new();
        self.process(|entry, _| {
            all.push(Entry {
                name: entry.name.clone(),
                kind: entry.kind,
                size: entry.size,
                has_stream: entry.has_stream,
                metadata: Default::default(),
            });
            Ok(())
        })?;
        Ok(all)
    }

    pub(crate) fn process(
        &mut self,
        mut visit: impl FnMut(&Entry, &mut dyn Read) -> Result<()>,
    ) -> Result<usize> {
        self.source.seek(SeekFrom::Start(0))?;
        let mut physical = BufReader::with_capacity(64 * 1024, &mut self.source);
        let mut count = 0;
        let mut total = 0u64;
        let mut chunks = 0;
        let mut name_bytes = 0usize;
        let mut scanned = 0usize;
        let mut directories = HashSet::new();
        let mut emit = |entry: &Entry, data: &mut dyn Read| -> Result<()> {
            scanned += 1;
            ensure!(scanned <= MAX_ENTRIES, "Too many initramfs entries");
            if entry.kind == EntryKind::Directory && !directories.insert(safe_path(&entry.name)?) {
                // A raw early archive and the main image may declare the same directory.
                return Ok(());
            }
            count += 1;
            name_bytes += entry.name.len();
            ensure!(
                name_bytes <= MAX_NAMES,
                "Initramfs names exceed the supported size"
            );
            total = total
                .checked_add(entry.size)
                .context("Initramfs size overflow")?;
            ensure!(
                total <= MAX_OUTPUT,
                "Initramfs output exceeds supported limits"
            );
            visit(entry, data)
        };
        while skip_zeros(&mut physical)? {
            let offset = physical.stream_position()?;
            let mut header = [0; 6];
            physical
                .read_exact(&mut header)
                .context("Incomplete initramfs member")?;
            physical.seek(SeekFrom::Start(offset))?;
            let mut admit = |input: &mut dyn Read| {
                chunks += 1;
                ensure!(chunks <= MAX_MEMBERS, "Too many CPIO members in initramfs");
                ar_cpio::cpio_member(input, &mut emit)
            };
            match encoding(&header) {
                Some(Format::Cpio) => {
                    admit(&mut physical)?;
                }
                Some(Format::Gzip) => {
                    let gzip = flate2::bufread::GzDecoder::new(&mut physical);
                    read_decoded(gzip, admit)?;
                }
                Some(Format::Zstd) => {
                    let mut reader =
                        zstd::stream::read::Decoder::with_buffer(&mut physical)?.single_frame();
                    reader.window_log_max(27)?;
                    read_decoded(reader, admit)?;
                }
                _ => bail!(
                    "Unsupported member in initramfs; expected newc/CRC CPIO, GZIP, or Zstandard"
                ),
            }
        }
        ensure!(chunks > 0, "No CPIO members in initramfs");
        Ok(count)
    }
}

fn read_decoded(
    decoded: impl Read,
    mut member: impl FnMut(&mut dyn Read) -> Result<usize>,
) -> Result<()> {
    let mut stream = BufReader::new(decoded);
    let mut saw_member = false;
    while skip_zeros(&mut stream)? {
        member(&mut stream)?;
        saw_member = true;
    }
    ensure!(
        saw_member,
        "Compressed initramfs segment has no CPIO member"
    );
    Ok(())
}

fn skip_zeros(reader: &mut impl BufRead) -> Result<bool> {
    let mut padding = 0usize;
    loop {
        let buffer = reader.fill_buf()?;
        if buffer.is_empty() {
            return Ok(false);
        }
        let length = buffer.len();
        let pad = buffer
            .iter()
            .position(|&value| value != 0)
            .unwrap_or(length);
        padding += pad;
        ensure!(
            padding <= MAX_PADDING,
            "Initramfs gap exceeds the supported padding"
        );
        reader.consume(pad);
        if pad < length {
            return Ok(true);
        }
    }
}
