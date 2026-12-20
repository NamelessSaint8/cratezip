use crate::safe_path;
use anyhow::{Context, Result, ensure};
use std::path::{Path, PathBuf};

pub(crate) const SYMLINK_TAG: u32 = 0xa000_000c;
pub(crate) const JUNCTION_TAG: u32 = 0xa000_0003;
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

pub(crate) enum LinkTarget {
    Relative(PathBuf),
    ImageRelative(PathBuf),
}

pub(crate) fn decode(member: &Path, tag: u32, fixed: bool, data: &[u8]) -> Result<LinkTarget> {
    let header = match tag {
        SYMLINK_TAG => 12,
        JUNCTION_TAG => 8,
        _ => anyhow::bail!("Unsupported WIM reparse point tag {tag:#x}"),
    };
    ensure!(
        (header..=MAX_REPARSE_DATA as usize).contains(&data.len()),
        "Invalid WIM link data size"
    );
    let offset = usize::from(u16::from_le_bytes([data[0], data[1]]));
    let length = usize::from(u16::from_le_bytes([data[2], data[3]]));
    let flags = if tag == SYMLINK_TAG {
        u32::from_le_bytes(data[8..12].try_into().unwrap())
    } else {
        0
    };
    ensure!(
        flags <= RELATIVE_LINK && offset.is_multiple_of(2) && length.is_multiple_of(2),
        "Invalid WIM link target range or flags"
    );
    let target = data
        .get(header + offset..header + offset + length)
        .context("Invalid WIM link name range")?;
    let units: Vec<_> = target
        .chunks_exact(2)
        .map(|unit| u16::from_le_bytes([unit[0], unit[1]]))
        .collect();
    let target = String::from_utf16(&units)?.replace('\\', "/");
    if flags == RELATIVE_LINK {
        validate_target(member, &target)?;
        return Ok(LinkTarget::Relative(PathBuf::from(target)));
    }
    Ok(LinkTarget::ImageRelative(fixed_target(&target, fixed)?))
}

fn fixed_target(target: &str, fixed: bool) -> Result<PathBuf> {
    ensure!(fixed, "Absolute WIM links require archive reparse fixups");
    // WIM fixups use a placeholder drive letter. The path suffix is
    // relative to the captured image, independent of that drive.
    let drive_path = target
        .strip_prefix("/??/")
        .context("Invalid fixed WIM link prefix")?;
    let prefix = drive_path.as_bytes();
    ensure!(
        prefix.len() >= 3 && prefix[0].is_ascii_alphabetic() && &prefix[1..3] == b":/",
        "Invalid fixed WIM link drive"
    );
    let suffix = &drive_path[3..];
    if suffix.is_empty() {
        return Ok(PathBuf::new());
    }
    ensure!(
        suffix
            .split('/')
            .all(|part| !matches!(part, "" | "." | "..")),
        "Invalid fixed WIM link target"
    );
    safe_path(suffix)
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

#[cfg(test)]
mod tests;
