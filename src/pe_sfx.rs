use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};

use crate::{
    ArchiveSource, ArchiveWriteOptions, CreateEncryption, InputPaths,
    archive_write::CreationOptions, seven, split::parent_dir,
};

const DOS_HEADER_LEN: u64 = 64;
const COFF_HEADER_LEN: u64 = 24;
const SECTION_HEADER_LEN: u64 = 40;
const MAX_PE_HEADER_OFFSET: u64 = 1 << 20;

/// Locate the overlay after the mapped PE sections without loading the executable.
pub(crate) fn overlay_start(source: &mut ArchiveSource) -> Result<Option<u64>> {
    let length = source.length();
    let Some(layout) = pe_layout(source, length)? else {
        return Ok(None);
    };
    let PeLayout {
        section_table,
        headers_end,
        sections,
    } = layout;
    source.seek(SeekFrom::Start(section_table))?;
    let mut overlay = headers_end;
    for _ in 0..sections {
        let mut section = [0; SECTION_HEADER_LEN as usize];
        source.read_exact(&mut section)?;
        let size = u32_at(&section, 16);
        let start = u32_at(&section, 20);
        if size != 0 {
            let end = start + size;
            if start < headers_end || end > length {
                return Ok(None);
            }
            overlay = overlay.max(end);
        }
    }
    if overlay == headers_end {
        return Ok(None);
    }
    Ok(Some(overlay))
}

struct PeLayout {
    section_table: u64,
    headers_end: u64,
    sections: u64,
}

fn pe_layout(source: &mut ArchiveSource, length: u64) -> Result<Option<PeLayout>> {
    let Some(pe) = dos_pe_offset(source, length)? else {
        return Ok(None);
    };
    source.seek(SeekFrom::Start(pe))?;
    let mut coff = [0; COFF_HEADER_LEN as usize];
    source.read_exact(&mut coff)?;
    if &coff[..4] != b"PE\0\0" {
        return Ok(None);
    }
    let sections = u64::from(u16_at(&coff, 6));
    let optional_len = u64::from(u16_at(&coff, 20));
    let section_table = pe + COFF_HEADER_LEN + optional_len;
    let section_table_end = section_table + sections * SECTION_HEADER_LEN;
    if !(1..=96).contains(&sections)
        || !(64..=length.saturating_sub(pe + COFF_HEADER_LEN + sections * SECTION_HEADER_LEN))
            .contains(&optional_len)
    {
        return Ok(None);
    }
    let mut optional = [0; 64];
    source.read_exact(&mut optional)?;
    let headers_end = u32_at(&optional, 60);
    if !matches!(u16_at(&optional, 0), 0x10b | 0x20b)
        || !(section_table_end..=length).contains(&headers_end)
    {
        return Ok(None);
    }
    Ok(Some(PeLayout {
        section_table,
        headers_end,
        sections,
    }))
}

fn dos_pe_offset(source: &mut ArchiveSource, length: u64) -> Result<Option<u64>> {
    if source.volume_count() != 1 || length < DOS_HEADER_LEN {
        return Ok(None);
    }

    let mut dos = [0; DOS_HEADER_LEN as usize];
    source.read_exact(&mut dos)?;
    if &dos[..2] != b"MZ" {
        return Ok(None);
    }
    let pe = u32_at(&dos, 60);
    let last_coff = MAX_PE_HEADER_OFFSET.min(length - COFF_HEADER_LEN);
    if !(DOS_HEADER_LEN..=last_coff).contains(&pe) {
        return Ok(None);
    }
    Ok(Some(pe))
}

pub fn create_self_extractor(
    inputs: &[PathBuf],
    destination: &Path,
    stub: &Path,
    encryption: CreateEncryption<'_>,
    options: ArchiveWriteOptions,
) -> Result<usize> {
    CreationOptions::new(encryption, options).self_extractor(inputs, destination, stub)
}

impl CreationOptions<'_> {
    /// Create a self-extracting 7z archive using a validated Windows SFX module.
    pub fn self_extractor(
        self,
        inputs: &[PathBuf],
        destination: &Path,
        stub: &Path,
    ) -> Result<usize> {
        crate::require_new_path(destination)?;
        ensure!(
            stub.symlink_metadata()?.is_file(),
            "Choose a regular Windows 7-Zip SFX module"
        );
        let mut source = ArchiveSource::from_file(File::open(stub)?, stub)?;
        let length = source.length();
        ensure!(
            length <= 16 * 1024 * 1024 && overlay_start(&mut source)? == Some(length),
            "Choose a Windows SFX module without an existing payload or signature overlay"
        );
        let parent = parent_dir(destination);
        let staging = tempfile::tempdir_in(parent)?;
        let payload = staging.path().join("payload.7z");
        let count = self.create(InputPaths::Relative(inputs), &payload)?;
        let mut output = tempfile::NamedTempFile::new_in(parent)?;
        source.rewind()?;
        ensure!(
            std::io::copy(&mut source, &mut output)? == length,
            "The SFX module changed size"
        );
        std::io::copy(&mut File::open(payload)?, &mut output)?;
        let password = match self.encryption {
            CreateEncryption::None => None,
            CreateEncryption::Password { password, .. } => Some(password),
        };
        crate::test_with_password(output.path(), password)
            .context("Verify the self-extracting archive")?;
        output.as_file().sync_all()?;
        output
            .persist_noclobber(destination)
            .with_context(|| format!("Save {}", destination.display()))?;
        Ok(count)
    }
}

pub(crate) fn has_7z_payload(source: &mut ArchiveSource, overlay: u64) -> Result<bool> {
    if source
        .length()
        .checked_sub(overlay)
        .is_none_or(|remaining| remaining < 32)
    {
        return Ok(false);
    }
    source.seek(SeekFrom::Start(overlay))?;
    let mut magic = [0; 6];
    source.read_exact(&mut magic)?;
    Ok(&magic == seven::MAGIC)
}

fn u16_at(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn u32_at(bytes: &[u8], offset: usize) -> u64 {
    u64::from(u32::from_le_bytes(
        bytes[offset..offset + 4].try_into().unwrap(),
    ))
}
