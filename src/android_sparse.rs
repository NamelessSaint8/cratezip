use crate::{MemberVisitor, PlainReader};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use anyhow::{Context, Result, ensure};

use crate::{ArchiveSource, Entry, EntryKind, split::archive_stem};

pub(crate) const MAGIC: [u8; 4] = 0xed26_ff3a_u32.to_le_bytes();
const HEADER_SIZE: usize = 28;
const CHUNK_HEADER_SIZE: usize = 12;

struct Header {
    file_header_size: u64,
    chunk_header_size: u64,
    block_size: u64,
    output_size: u64,
    chunks: u32,
    checksum: u32,
}

pub(crate) struct AndroidSparseArchive {
    source: ArchiveSource,
    header: Header,
    entries: Vec<Entry>,
}

impl AndroidSparseArchive {
    pub(crate) fn open(mut source: ArchiveSource, path: &Path) -> Result<Self> {
        let mut bytes = [0; HEADER_SIZE];
        source
            .read_exact(&mut bytes)
            .context("Read Android sparse header")?;
        ensure!(
            u16_at(&bytes, 4) == 1,
            "Unsupported Android sparse major version"
        );
        let file_header_size = u64::from(u16_at(&bytes, 8));
        let chunk_header_size = u64::from(u16_at(&bytes, 10));
        let block_size = u64::from(u32_at(&bytes, 12));
        let output_size = block_size * u64::from(u32_at(&bytes, 16));
        let chunks = u32_at(&bytes, 20);
        ensure!(
            file_header_size >= HEADER_SIZE as u64
                && chunk_header_size >= CHUNK_HEADER_SIZE as u64
                && file_header_size + u64::from(chunks) * chunk_header_size <= source.length(),
            "Invalid Android sparse header or chunk count"
        );
        ensure!(
            block_size > 0 && block_size.is_multiple_of(4),
            "Invalid Android sparse block size"
        );
        Ok(Self {
            source,
            header: Header {
                file_header_size,
                chunk_header_size,
                block_size,
                output_size,
                chunks,
                checksum: u32_at(&bytes, 24),
            },
            entries: vec![Entry::new(
                format!("{}.img", archive_stem(path)),
                EntryKind::File,
                output_size,
            )],
        })
    }
}

impl PlainReader for AndroidSparseArchive {
    fn into_entries(self: Box<Self>) -> Result<Vec<Entry>> {
        Ok(self.entries)
    }

    fn process(&mut self, visit: &mut MemberVisitor<'_>) -> Result<usize> {
        self.source
            .seek(SeekFrom::Start(self.header.file_header_size))?;
        let mut reader = SparseReader {
            source: &mut self.source,
            header: &self.header,
            chunks_left: self.header.chunks,
            bytes_left: self.header.output_size,
            chunk_bytes_left: 0,
            pattern: None,
            crc: crc32fast::Hasher::new(),
        };
        visit(&self.entries[0], &mut reader)?;
        Ok(1)
    }
}

struct SparseReader<'a> {
    source: &'a mut ArchiveSource,
    header: &'a Header,
    chunks_left: u32,
    bytes_left: u64,
    chunk_bytes_left: u64,
    pattern: Option<[u8; 4]>,
    crc: crc32fast::Hasher,
}

impl SparseReader<'_> {
    fn chunk_header(&mut self) -> io::Result<(u16, u64, u64)> {
        let mut bytes = [0; CHUNK_HEADER_SIZE];
        self.source.read_exact(&mut bytes)?;
        let output_size = u64::from(u32_at(&bytes, 4)) * self.header.block_size;
        let chunk_size = u64::from(u32_at(&bytes, 8));
        let offset = self.source.stream_position()? - CHUNK_HEADER_SIZE as u64;
        if output_size > self.bytes_left
            || !(self.header.chunk_header_size..=self.source.length() - offset)
                .contains(&chunk_size)
        {
            return Err(invalid("Android sparse chunk exceeds input or image size"));
        }
        self.source
            .seek(SeekFrom::Start(offset + self.header.chunk_header_size))?;
        Ok((
            u16_at(&bytes, 0),
            output_size,
            chunk_size - self.header.chunk_header_size,
        ))
    }

    fn next_chunk(&mut self) -> io::Result<()> {
        let (kind, output_size, payload_size) = self.chunk_header()?;
        self.pattern = match (kind, payload_size, output_size) {
            (0xcac1, payload, output) if payload == output => None,
            (0xcac2, 4, _) => {
                let mut pattern = [0; 4];
                self.source.read_exact(&mut pattern)?;
                Some(pattern)
            }
            (0xcac3, 0, _) => Some([0; 4]),
            (0xcac4, 4, 0) => {
                let mut checksum = [0; 4];
                self.source.read_exact(&mut checksum)?;
                if u32::from_le_bytes(checksum) != self.crc.clone().finalize() {
                    return Err(invalid("Android sparse chunk CRC-32 mismatch"));
                }
                None
            }
            _ => return Err(invalid("Invalid or unsupported Android sparse chunk")),
        };
        self.chunks_left -= 1;
        self.chunk_bytes_left = output_size;
        Ok(())
    }

    fn finish(&mut self) -> io::Result<usize> {
        if self.bytes_left != 0 || self.source.stream_position()? != self.source.length() {
            return Err(invalid("Android sparse image size mismatch"));
        }
        if self.header.checksum != 0 && self.header.checksum != self.crc.clone().finalize() {
            return Err(invalid("Android sparse image CRC-32 mismatch"));
        }
        Ok(0)
    }
}

impl Read for SparseReader<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        while self.chunk_bytes_left == 0 && self.chunks_left != 0 {
            self.next_chunk()?;
        }
        if self.chunk_bytes_left == 0 {
            return self.finish();
        }
        let len = self.chunk_bytes_left.min(buffer.len() as u64) as usize;
        let buffer = &mut buffer[..len];
        if let Some(pattern) = self.pattern {
            let start = ((self.header.output_size - self.bytes_left) % 4) as usize;
            for (index, byte) in buffer.iter_mut().enumerate() {
                *byte = pattern[(start + index) % 4];
            }
        } else {
            self.source.read_exact(buffer)?;
        }
        self.crc.update(buffer);
        self.bytes_left -= len as u64;
        self.chunk_bytes_left -= len as u64;
        Ok(len)
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn u16_at(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(bytes[offset..offset + 2].try_into().unwrap())
}

fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}
