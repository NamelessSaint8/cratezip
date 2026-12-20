use super::ArchiveSource;
use anyhow::{Context, Result, ensure};
use atlas_fs_core::{
    error::{Error, IoContext},
    io::block::{BlockSource, check_range},
};
use dsk_dmg::dmg_crypto::{EncryptedDmgReader, open_encrypted_dmg};
use std::{
    io::{Read, Seek, SeekFrom},
    sync::{Arc, Mutex},
};

const MAGIC: &[u8; 8] = b"encrcdsa";
const MAX_HEADER: usize = 4096;

pub(crate) fn detects(source: &mut ArchiveSource) -> Result<bool> {
    if source.length() < 8 {
        return Ok(false);
    }
    let mut magic = [0; 8];
    source.seek(SeekFrom::Start(0))?;
    source.read_exact(&mut magic)?;
    source.seek(SeekFrom::Start(0))?;
    Ok(&magic == MAGIC)
}

struct EncryptedImage {
    reader: Mutex<EncryptedDmgReader<ArchiveSource>>,
    len: u64,
}

impl BlockSource for EncryptedImage {
    fn len(&self) -> u64 {
        self.len
    }

    fn sector_size(&self) -> u32 {
        512
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> atlas_fs_core::error::Result<()> {
        check_range(offset, buf.len(), self.len)?;
        let mut reader = self
            .reader
            .lock()
            .map_err(|_| Error::unsupported("unavailable encrypted DMG reader"))?;
        reader
            .seek(SeekFrom::Start(offset))
            .and_then(|_| reader.read_exact(buf))
            .map_err(|e| {
                Error::io(
                    IoContext::Read {
                        offset,
                        len: buf.len() as u64,
                    },
                    e,
                )
            })
    }
}

pub(crate) fn open(mut source: ArchiveSource, password: &[u8]) -> Result<Arc<dyn BlockSource>> {
    ensure!(
        !password.is_empty() && password.len() <= 1024,
        "Invalid DMG password length"
    );
    let len = source.length();
    source.seek(SeekFrom::Start(0))?;
    let mut header = [0u8; MAX_HEADER];
    let available = len.min(MAX_HEADER as u64) as usize;
    source.read_exact(&mut header[..available])?;
    check_header(&header[..available], len)?;
    // The Apple format uses AES-CBC with per-block IVs, not authenticated data.
    // The key-blob marker validates the passphrase; no authenticity claim is made.
    let reader = open_encrypted_dmg(source, password)
        .context("Could not unlock encrypted DMG (incorrect password or invalid image)")?;
    let len = reader.total_size();
    Ok(Arc::new(EncryptedImage {
        reader: Mutex::new(reader),
        len,
    }))
}

fn check_header(header: &[u8], len: u64) -> Result<()> {
    ensure!(
        header.len() >= 0x4C && &header[..8] == MAGIC,
        "Invalid encrypted DMG header"
    );
    ensure!(
        [
            u32_at(header, 8),
            u32_at(header, 12),
            u32_at(header, 16),
            u32_at(header, 20)
        ] == [2, 16, 5, 0x8000_0001]
            && matches!(u32_at(header, 24), 128 | 256),
        "Only encrcdsa v2 AES-128/256 CBC images are supported"
    );
    let offset = check_geometry(header, len)?;
    let keys = u32_at(header, 0x48) as usize;
    ensure!(
        (1..=16).contains(&keys),
        "Unsupported encrypted DMG key table"
    );
    let table_end = 0x4C + keys * 20;
    ensure!(
        table_end <= header.len() && table_end as u64 <= offset,
        "Truncated encrypted DMG key table"
    );
    let key = header[0x4C..table_end]
        .chunks_exact(20)
        .find(|key| u32_at(key, 0) == 1)
        .context("Encrypted DMG has no supported passphrase key")?;
    let start = usize::try_from(u64_at(key, 4)).context("Invalid encrypted DMG key offset")?;
    let key_size = usize::try_from(u64_at(key, 12)).context("Invalid encrypted DMG key size")?;
    let end = start
        .checked_add(key_size)
        .context("Invalid encrypted DMG key range")?;
    ensure!(
        start >= table_end
            && (0x68..=2048).contains(&key_size)
            && end <= header.len()
            && end as u64 <= offset,
        "Invalid encrypted DMG key range"
    );
    check_key(&header[start..end])
}

fn check_geometry(header: &[u8], len: u64) -> Result<u64> {
    let block = u64::from(u32_at(header, 0x34));
    let size = u64_at(header, 0x38);
    let offset = u64_at(header, 0x40);
    ensure!(
        (512..=65536).contains(&block)
            && block.is_power_of_two()
            && (512..=(1 << 40)).contains(&size)
            && size.div_ceil(block) <= u64::from(u32::MAX) + 1,
        "Unsupported encrypted DMG geometry"
    );
    ensure!(
        offset >= 0x4C
            && offset
                .checked_add(size.div_ceil(block) * block)
                .is_some_and(|end| end <= len),
        "Truncated encrypted DMG ciphertext"
    );
    Ok(offset)
}

fn check_key(key: &[u8]) -> Result<()> {
    let encrypted_len = u32_at(key, 0x64) as usize;
    ensure!(
        [u32_at(key, 0), u32_at(key, 0x58)] == [0x67, 0x8000_0001]
            && (1..=1_500_000).contains(&u32_at(key, 8))
            && (1..=32).contains(&u32_at(key, 12))
            && (1..=16).contains(&u32_at(key, 0x30))
            && matches!(u32_at(key, 0x54), 128 | 192 | 256)
            && (16..=128).contains(&encrypted_len)
            && encrypted_len.is_multiple_of(16)
            && 0x68 + encrypted_len <= key.len(),
        "Unsupported encrypted DMG passphrase key parameters"
    );
    Ok(())
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from_be_bytes(bytes[at..at + 8].try_into().unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encrypted_block_reader_reports_geometry_and_truncated_data() {
        let fixture = tempfile::tempdir().unwrap();
        let path = fixture.path().join("image.dmg");
        std::fs::write(&path, b"short").unwrap();
        assert!(!detects(&mut ArchiveSource::open(&path).unwrap()).unwrap());
        std::fs::write(
            &path,
            include_bytes!("../tests/fixtures/dmg_encrypted/aes256.dmg"),
        )
        .unwrap();
        let image = open(
            ArchiveSource::open(&path).unwrap(),
            b"fixture-only-password",
        )
        .unwrap();
        assert_eq!(image.sector_size(), 512);
        let mut block = [0; 512];
        image.read_at(0, &mut block).unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(MAX_HEADER as u64)
            .unwrap();
        assert!(image.read_at(image.len() - 512, &mut block).is_err());
    }

    #[test]
    fn rejects_malformed_encrypted_header_fields() {
        let image = include_bytes!("../tests/fixtures/dmg_encrypted/aes256.dmg");
        let mut header = image[..MAX_HEADER].to_vec();
        let len = image.len() as u64;
        check_header(&header, len).unwrap();
        for (at, value) in [(8, 1u32), (0x34, 0), (0x48, 0), (0x4C, 2)] {
            let previous = header[at..at + 4].to_vec();
            header[at..at + 4].copy_from_slice(&value.to_be_bytes());
            assert!(check_header(&header, len).is_err(), "field at {at:#x}");
            header[at..at + 4].copy_from_slice(&previous);
        }
        assert!(check_header(&header[..0x4B], len).is_err());
        assert!(check_header(&header, 4096).is_err());
        let start = u64_at(&header, 0x50) as usize;
        header[start + 8..start + 12].copy_from_slice(&0u32.to_be_bytes());
        assert!(check_header(&header, len).is_err());
    }
}
