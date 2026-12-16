use crate::safe_path;
use anyhow::{Context, Result, ensure};
use std::path::{Path, PathBuf};

pub(crate) const SYMLINK_TAG: u32 = 0xa000_000c;
pub(crate) const MAX_REPARSE_DATA: u64 = 16 * 1024 - 8;
const RELATIVE_LINK: u32 = 1;

pub(crate) fn encode(member: &Path, target: &Path) -> Result<Vec<u8>> {
    let target = target
        .to_str()
        .context("WIM symbolic link targets must be Unicode")?;
    #[cfg(windows)]
    let target = target.replace('\\', "/");
    #[cfg(not(windows))]
    ensure!(
        !target.contains('\\'),
        "WIM symbolic link targets cannot contain a backslash"
    );
    validate_target(member, target.as_ref())?;

    let target: Vec<_> = target.replace('/', "\\").encode_utf16().collect();
    let bytes = u16::try_from(target.len() * 2)?;
    ensure!(
        12 + 2 * (u64::from(bytes) + 2) <= MAX_REPARSE_DATA,
        "WIM symbolic link target is too long"
    );
    let mut payload = Vec::new();
    for field in [0u16, bytes, bytes + 2, bytes] {
        payload.extend_from_slice(&field.to_le_bytes());
    }
    payload.extend_from_slice(&RELATIVE_LINK.to_le_bytes());
    for _ in 0..2 {
        for unit in target.iter().copied().chain([0]) {
            payload.extend_from_slice(&unit.to_le_bytes());
        }
    }
    Ok(payload)
}

pub(crate) fn decode(member: &Path, data: &[u8]) -> Result<PathBuf> {
    ensure!(
        (12..=MAX_REPARSE_DATA as usize).contains(&data.len()),
        "Invalid WIM symbolic link data size"
    );
    let offset = usize::from(u16::from_le_bytes([data[0], data[1]]));
    let length = usize::from(u16::from_le_bytes([data[2], data[3]]));
    let flags = u32::from_le_bytes(data[8..12].try_into().unwrap());
    ensure!(
        flags == RELATIVE_LINK && offset.is_multiple_of(2) && length.is_multiple_of(2),
        "Only relative WIM symbolic links can be restored"
    );
    let target = data
        .get(12 + offset..12 + offset + length)
        .context("Invalid WIM symbolic link name range")?;
    let units: Vec<_> = target
        .chunks_exact(2)
        .map(|unit| u16::from_le_bytes([unit[0], unit[1]]))
        .collect();
    let target = String::from_utf16(&units)?.replace('\\', "/");
    validate_target(member, &target)?;
    Ok(PathBuf::from(target))
}

fn validate_target(member: &Path, target: &str) -> Result<()> {
    ensure!(
        !target.is_empty() && !target.starts_with('/') && !target.contains('\\'),
        "Only relative WIM symbolic links are supported"
    );
    let mut depth = member
        .parent()
        .context("Missing WIM link parent")?
        .components()
        .count();
    for part in target.split_terminator('/') {
        match part {
            "." => {}
            ".." => {
                depth = depth
                    .checked_sub(1)
                    .context("WIM symbolic link leaves its image")?
            }
            part => {
                ensure!(!part.is_empty(), "Invalid WIM symbolic link target");
                safe_path(part)?;
                depth += 1;
            }
        }
    }
    Ok(())
}
