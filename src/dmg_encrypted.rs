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

pub(super) fn detects(source: &mut ArchiveSource) -> Result<bool> {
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

pub(super) fn open(mut source: ArchiveSource, password: &[u8]) -> Result<Arc<dyn BlockSource>> {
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
    let u32_at = |at: usize| u32::from_be_bytes(header[at..at + 4].try_into().unwrap());
    let u64_at = |at: usize| u64::from_be_bytes(header[at..at + 8].try_into().unwrap());
    ensure!(
        u32_at(8) == 2
            && u32_at(12) == 16
            && u32_at(16) == 5
            && u32_at(20) == 0x8000_0001
            && matches!(u32_at(24), 128 | 256),
        "Only encrcdsa v2 AES-128/256 CBC images are supported"
    );
    let block = u64::from(u32_at(0x34));
    let size = u64_at(0x38);
    let offset = u64_at(0x40);
    ensure!(
        (512..=65536).contains(&block)
            && block.is_power_of_two()
            && size >= 512
            && size <= (1 << 40)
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
    let keys = u32_at(0x48) as usize;
    ensure!(
        (1..=16).contains(&keys),
        "Unsupported encrypted DMG key table"
    );
    let table_end = 0x4C + keys * 20;
    ensure!(
        table_end <= header.len() && table_end as u64 <= offset,
        "Truncated encrypted DMG key table"
    );
    for i in 0..keys {
        let at = 0x4C + i * 20;
        if u32_at(at) != 1 {
            continue;
        }
        let start = usize::try_from(u64_at(at + 4)).context("Invalid encrypted DMG key offset")?;
        let key_size =
            usize::try_from(u64_at(at + 12)).context("Invalid encrypted DMG key size")?;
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
        let encrypted_len = u32_at(start + 0x64) as usize;
        ensure!(
            u32_at(start) == 0x67
                && (1..=1_500_000).contains(&u32_at(start + 8))
                && (1..=32).contains(&u32_at(start + 12))
                && (1..=16).contains(&u32_at(start + 0x30))
                && matches!(u32_at(start + 0x54), 128 | 192 | 256)
                && u32_at(start + 0x58) == 0x8000_0001
                && (16..=128).contains(&encrypted_len)
                && encrypted_len.is_multiple_of(16)
                && 0x68 + encrypted_len <= key_size,
            "Unsupported encrypted DMG passphrase key parameters"
        );
        return Ok(());
    }
    anyhow::bail!("Encrypted DMG has no supported passphrase key")
}
