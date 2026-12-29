use anyhow::{Context, Result, ensure};
use burnout_wim::{HEADER_BYTES, sha1::Sha1};
use std::io::{Read, Seek, SeekFrom};

const TABLE_HEADER_SIZE: usize = 12;
const CHECKSUM_BYTES: usize = 20;
const DEFAULT_CHUNK: u64 = 10 * 1024 * 1024;

pub(crate) fn verify(
    source: &mut (impl Read + Seek),
    end: u64,
    table: &[u8],
    check: impl FnMut() -> Result<()>,
) -> Result<()> {
    ensure!(
        table.len() >= TABLE_HEADER_SIZE,
        "Incomplete WIM integrity table"
    );
    let field = |start: usize| u32::from_le_bytes(table[start..start + 4].try_into().unwrap());
    let size = field(0) as usize;
    let count = u64::from(field(4));
    let chunk = u64::from(field(8));
    let range = IntegrityRange::from_end(end, chunk)?;
    ensure!(
        size == table.len()
            && chunk != 0
            && (size - TABLE_HEADER_SIZE) as u64 == count * CHECKSUM_BYTES as u64
            && range.count() == count,
        "Invalid WIM integrity table"
    );
    let (expected, _) = table[TABLE_HEADER_SIZE..].as_chunks::<CHECKSUM_BYTES>();
    let mut expected = expected.iter().enumerate();
    checksums(source, range, check, |hash| {
        let (index, expected) = expected.next().context("Missing WIM integrity checksum")?;
        ensure!(
            hash == *expected,
            "WIM integrity checksum mismatch in chunk {}",
            index + 1
        );
        Ok(())
    })
}

pub(crate) fn create(source: &mut (impl Read + Seek), end: u64) -> Result<Vec<u8>> {
    let range = IntegrityRange::from_end(end, DEFAULT_CHUNK)?;
    let count = range.count();
    let size = TABLE_HEADER_SIZE as u64 + count * CHECKSUM_BYTES as u64;
    ensure!(
        size <= crate::wim_image::MAX_METADATA,
        "WIM integrity table exceeds its size limit"
    );
    let mut table = Vec::with_capacity(size as usize);
    table.extend_from_slice(&u32::try_from(size)?.to_le_bytes());
    table.extend_from_slice(&u32::try_from(count)?.to_le_bytes());
    table.extend_from_slice(&(DEFAULT_CHUNK as u32).to_le_bytes());
    checksums(
        source,
        range,
        || Ok(()),
        |hash| {
            table.extend_from_slice(&hash);
            Ok(())
        },
    )?;
    Ok(table)
}

struct IntegrityRange {
    bytes: u64,
    chunk: u64,
}

impl IntegrityRange {
    fn from_end(end: u64, chunk: u64) -> Result<Self> {
        end.checked_sub(HEADER_BYTES as u64)
            .map(|bytes| Self { bytes, chunk })
            .context("Invalid WIM integrity range")
    }

    fn count(&self) -> u64 {
        self.bytes.div_ceil(self.chunk)
    }
}

fn checksums(
    source: &mut (impl Read + Seek),
    range: IntegrityRange,
    mut check: impl FnMut() -> Result<()>,
    mut visit: impl FnMut([u8; CHECKSUM_BYTES]) -> Result<()>,
) -> Result<()> {
    source.seek(SeekFrom::Start(HEADER_BYTES as u64))?;
    let mut buffer = [0; 64 * 1024];
    let mut remaining = range.bytes;
    while remaining != 0 {
        let mut left = remaining.min(range.chunk);
        remaining -= left;
        let mut hash = Sha1::new();
        while left != 0 {
            check()?;
            let count = left.min(buffer.len() as u64) as usize;
            source.read_exact(&mut buffer[..count])?;
            hash.update(&buffer[..count]);
            left -= count as u64;
        }
        visit(hash.finish())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
