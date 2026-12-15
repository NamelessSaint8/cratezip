//! 7z container implementation for single-coder Copy, LZMA, and LZMA2 blocks.
mod header;
mod writer;

pub(crate) use writer::create;

use anyhow::{Context, Result, ensure};
use lzma_rust2::{Lzma2Reader, LzmaReader};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};

use crate::Entry;
use header::Block;

pub(crate) const MAGIC: &[u8; 6] = b"7z\xbc\xaf\x27\x1c";
const START: u64 = 32;
const MAX_HEADER: u64 = 32 * 1024 * 1024;
const MAX_ENTRIES: usize = 500_000;
const MAX_DICTIONARY: u32 = 128 * 1024 * 1024;

const END: u8 = 0;
const HEADER: u8 = 1;
const ARCHIVE_PROPERTIES: u8 = 2;
const MAIN_STREAMS: u8 = 4;
const FILES: u8 = 5;
const PACK: u8 = 6;
const UNPACK: u8 = 7;
const SUBSTREAMS: u8 = 8;
const SIZE: u8 = 9;
const CRC: u8 = 10;
const FOLDER: u8 = 11;
const UNPACK_SIZE: u8 = 12;
const NUM_STREAMS: u8 = 13;
const EMPTY_STREAM: u8 = 14;
const EMPTY_FILE: u8 = 15;
const ANTI: u8 = 16;
const NAME: u8 = 17;
const ATTRIBUTES: u8 = 21;
const ENCODED_HEADER: u8 = 23;

pub(crate) struct SevenArchive<R> {
    source: R,
    pub(crate) entries: Vec<Entry>,
    blocks: Vec<Block>,
}

impl<R: Read + Seek> SevenArchive<R> {
    pub(crate) fn open(mut source: R) -> Result<Self> {
        let length = source.seek(SeekFrom::End(0))?;
        source.seek(SeekFrom::Start(0))?;
        let mut signature = [0u8; START as usize];
        source
            .read_exact(&mut signature)
            .context("Incomplete 7z signature")?;
        ensure!(
            &signature[..6] == MAGIC && signature[6] == 0,
            "Unsupported 7z version"
        );
        ensure!(
            crc32fast::hash(&signature[12..]) == le32(&signature[8..]),
            "7z start header CRC mismatch"
        );
        let offset = START
            .checked_add(le64(&signature[12..]))
            .context("Invalid header offset")?;
        let size = le64(&signature[20..]);
        ensure!(size <= MAX_HEADER, "7z header exceeds 32 MiB");
        ensure!(
            size <= length.saturating_sub(offset) && offset <= length,
            "7z archive is incomplete. Check that all volumes are present."
        );
        source.seek(SeekFrom::Start(offset))?;
        let mut bytes = vec![0; size as usize];
        source.read_exact(&mut bytes)?;
        ensure!(
            crc32fast::hash(&bytes) == le32(&signature[28..]),
            "7z header CRC mismatch"
        );

        if bytes.first() == Some(&ENCODED_HEADER) {
            let mut packed_header = header::Parser::new(&bytes[1..]);
            let blocks = packed_header.streams(offset)?;
            ensure!(
                packed_header.is_empty() && blocks.len() == 1,
                "Unsupported 7z encoded header"
            );
            let block = &blocks[0];
            ensure!(block.size <= MAX_HEADER, "Decoded 7z header exceeds 32 MiB");
            bytes = Vec::with_capacity(block.size as usize);
            read_block(&mut source, block, |reader| {
                for &(size, checksum) in &block.streams {
                    copy_checked(reader, &mut bytes, size, checksum)?;
                }
                Ok(())
            })
            .context("Decode 7z header")?;
        }

        let (entries, blocks) = if bytes.is_empty() {
            (Vec::new(), Vec::new())
        } else {
            header::Parser::new(&bytes).archive(offset)?
        };
        Ok(Self {
            source,
            entries,
            blocks,
        })
    }

    pub(crate) fn process(
        &mut self,
        mut visit: impl FnMut(&Entry, &mut dyn Read) -> Result<()>,
    ) -> Result<()> {
        let mut entries = self.entries.iter().peekable();
        for block in &self.blocks {
            read_block(&mut self.source, block, |reader| {
                for &(size, checksum) in &block.streams {
                    visit_empty(&mut entries, &mut visit)?;
                    let entry = entries.next().context("7z stream has no matching entry")?;
                    let mut member = HashReader::new(reader.take(size), checksum);
                    visit(entry, &mut member).with_context(|| format!("Read {}", entry.name))?;
                    ensure!(
                        member.reader.limit() == 0,
                        "Truncated 7z entry: {}",
                        entry.name
                    );
                    member
                        .verify()
                        .with_context(|| format!("Read {}", entry.name))?;
                }
                Ok(())
            })?;
        }
        visit_empty(&mut entries, &mut visit)?;
        ensure!(entries.next().is_none(), "7z entry has no matching stream");
        Ok(())
    }
}

fn visit_empty<'a>(
    entries: &mut std::iter::Peekable<impl Iterator<Item = &'a Entry>>,
    visit: &mut impl FnMut(&Entry, &mut dyn Read) -> Result<()>,
) -> Result<()> {
    while let Some(entry) = entries.next_if(|entry| !entry.has_stream) {
        visit(entry, &mut io::empty()).with_context(|| format!("Read {}", entry.name))?;
    }
    Ok(())
}

fn read_block<R: Read + Seek>(
    source: &mut R,
    block: &Block,
    visit: impl FnOnce(&mut dyn Read) -> Result<()>,
) -> Result<()> {
    let limit = block.packed_size;
    if let Some(crc) = block.packed_crc {
        source.seek(SeekFrom::Start(block.offset))?;
        copy_checked(source, &mut io::sink(), limit, Some(crc))
            .context("Verify packed 7z block")?;
    }
    source.seek(SeekFrom::Start(block.offset))?;
    let packed = BufReader::new(source.take(limit));
    let decoded: Box<dyn Read + '_> = match block.method {
        header::Method::Copy => Box::new(packed),
        header::Method::Lzma2(dictionary) => Box::new(Lzma2Reader::new(packed, dictionary, None)),
        header::Method::Lzma(props, dictionary) => Box::new(LzmaReader::new_with_props(
            packed, block.size, props, dictionary, None,
        )?),
    };
    let mut checked = HashReader::new(decoded, block.crc);
    visit(&mut checked)?;
    ensure!(
        checked.read(&mut [0; 1])? == 0,
        "7z block exceeds its declared unpacked size"
    );
    checked.verify().context("Verify unpacked 7z block")
}

fn copy_checked(
    source: &mut dyn Read,
    out: &mut dyn Write,
    size: u64,
    crc: Option<u32>,
) -> Result<()> {
    let mut member = HashReader::new(source.take(size), crc);
    ensure!(io::copy(&mut member, out)? == size, "Truncated 7z stream");
    member.verify()
}

struct HashReader<R> {
    reader: R,
    hash: Option<(crc32fast::Hasher, u32)>,
}

impl<R> HashReader<R> {
    fn new(reader: R, expected: Option<u32>) -> Self {
        Self {
            reader,
            hash: expected.map(|crc| (crc32fast::Hasher::new(), crc)),
        }
    }

    fn verify(self) -> Result<()> {
        if let Some((hash, expected)) = self.hash {
            ensure!(hash.finalize() == expected, "7z CRC mismatch");
        }
        Ok(())
    }
}

impl<R: Read> Read for HashReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.reader.read(buf)?;
        if let Some((hash, _)) = self.hash.as_mut() {
            hash.update(&buf[..n]);
        }
        Ok(n)
    }
}

fn le32(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes[..4].try_into().expect("validated field length"))
}
fn le64(bytes: &[u8]) -> u64 {
    u64::from_le_bytes(bytes[..8].try_into().expect("validated field length"))
}
