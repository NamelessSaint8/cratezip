use super::{ExtraDentryMetadata, MAX_ENTRIES};
use anyhow::{Context, Result, ensure};
use std::collections::{HashMap, HashSet};

pub(super) fn validate_tree(
    bytes: &[u8],
    mut extra: Option<&mut HashMap<String, ExtraDentryMetadata>>,
    retain_fields: bool,
) -> Result<()> {
    // Bound graph traversal and path expansion before decoding variable-length
    // names or following child pointers in the dependency.

    let security = u32::from_le_bytes(value(bytes, 0)?) as usize;
    let descriptors = u32::from_le_bytes(value(bytes, 4)?) as usize;
    ensure!(
        (8..=bytes.len()).contains(&security) && descriptors <= MAX_ENTRIES,
        "Invalid WIM security metadata"
    );
    let root = aligned(security);
    let mut todo = vec![(root, 0usize, 0usize, String::new())];
    let mut seen = HashSet::new();
    let mut total_path = 0;
    while let Some((mut at, parent, depth, parent_name)) = todo.pop() {
        ensure!(depth <= 128, "WIM directory is too deep");
        while let Some(bounds) = EntryBounds::read(bytes, root, at, &mut seen)? {
            let EntryBounds { name, end, .. } = bounds;
            let path = parent + name * 2 + 1;
            total_path += path;
            ensure!(
                path <= 32768 && total_path <= 128 * 1024 * 1024,
                "WIM paths exceed metadata limit"
            );
            let full_name = if let Some(extra) = extra.as_deref_mut() {
                let (full_name, fields) = read_fields(bytes, &bounds, &parent_name, retain_fields)?;
                extra.extend(fields.map(|fields| (full_name.clone(), fields)));
                full_name
            } else {
                String::new()
            };
            let children = usize::try_from(u64::from_le_bytes(bounds.field(0x10)))?;
            if children != 0 {
                todo.push((children, path, depth + 1, full_name));
            }
            at = skip_streams(bytes, u16::from_le_bytes(bounds.field(0x60)), end)?;
            if depth == 0 {
                break;
            }
        }
    }
    Ok(())
}

fn value<const N: usize>(bytes: &[u8], at: usize) -> Result<[u8; N]> {
    Ok(bytes
        .get(at..at + N)
        .context("Incomplete WIM directory entry")?
        .try_into()?)
}
fn size(bytes: &[u8], at: usize) -> Result<usize> {
    Ok(usize::try_from(u64::from_le_bytes(value(bytes, at)?))?)
}
fn aligned(value: usize) -> usize {
    (value + 7) & !7
}

const DENTRY_HEADER_BYTES: usize = 0x66;

struct EntryBounds<'a> {
    at: usize,
    end: usize,
    name: usize,
    header: &'a [u8; DENTRY_HEADER_BYTES],
}

impl<'a> EntryBounds<'a> {
    // read() validates the entire fixed header, so subsequent fixed fields
    // are within its bounds at their documented offsets.
    fn field<const N: usize>(&self, offset: usize) -> [u8; N] {
        self.header[offset..offset + N].try_into().unwrap()
    }

    fn read(
        bytes: &'a [u8],
        root: usize,
        at: usize,
        seen: &mut HashSet<usize>,
    ) -> Result<Option<Self>> {
        ensure!(
            (root..bytes.len()).contains(&at) && at.is_multiple_of(8),
            "Invalid WIM directory offset"
        );
        let length = size(bytes, at)?;
        if length <= 8 {
            return Ok(None);
        }
        let end = at
            .checked_add(length)
            .filter(|&end| end <= bytes.len())
            .context("WIM directory entry exceeds metadata")?;
        ensure!(
            length >= DENTRY_HEADER_BYTES && seen.insert(at) && seen.len() <= MAX_ENTRIES,
            "Invalid or repeated WIM directory entry"
        );
        let header: &[u8; DENTRY_HEADER_BYTES] =
            bytes[at..at + DENTRY_HEADER_BYTES].try_into().unwrap();
        let name = u16::from_le_bytes(header[0x64..0x66].try_into().unwrap()) as usize;
        Ok(Some(Self {
            at,
            end,
            name,
            header,
        }))
    }
}

fn read_fields(
    bytes: &[u8],
    bounds: &EntryBounds<'_>,
    parent_name: &str,
    retain_fields: bool,
) -> Result<(String, Option<ExtraDentryMetadata>)> {
    let EntryBounds { at, end, name, .. } = *bounds;
    let short = u16::from_le_bytes(bounds.field(0x62)) as usize;
    let names_end = at
        + DENTRY_HEADER_BYTES
        + name
        + short
        + 2 * usize::from(name != 0)
        + 2 * usize::from(short != 0);
    ensure!(
        names_end <= end && name.is_multiple_of(2),
        "Invalid WIM directory names"
    );
    let units: Vec<_> = bytes[at + DENTRY_HEADER_BYTES..at + DENTRY_HEADER_BYTES + name]
        .chunks_exact(2)
        .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
        .collect();
    let name = String::from_utf16(&units)?;
    let full_name = if parent_name.is_empty() {
        name
    } else {
        format!("{parent_name}/{name}")
    };
    let tagged = bytes.get(aligned(names_end)..end).unwrap_or_default();
    let attributes = u32::from_le_bytes(bounds.field(0x08));
    let mut fields = ExtraDentryMetadata {
        reserved: bounds.field(0x18),
        reserved_tail: bounds.field(0x54),
        reparse_tail: [0; 4],
        tagged: if retain_fields {
            tagged.to_vec()
        } else {
            Vec::new()
        },
    };
    if attributes & burnout_wim::ATTRIBUTE_REPARSE_POINT != 0 {
        fields.reparse_tail = bounds.field(0x5c);
    }
    let keep = if retain_fields {
        fields != ExtraDentryMetadata::default()
    } else {
        fields.reparse_tail != [0; 4]
    };
    Ok((full_name, keep.then_some(fields)))
}

fn skip_streams(bytes: &[u8], streams: u16, end: usize) -> Result<usize> {
    let mut at = aligned(end);
    for _ in 0..streams {
        let length = size(bytes, at)?;
        ensure!(length >= 0x26, "Invalid WIM alternate stream length");
        at = aligned(
            at.checked_add(length)
                .filter(|&end| end <= bytes.len())
                .context("WIM alternate stream exceeds metadata")?,
        );
    }
    Ok(at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_root_and_rejects_repeated_child_or_truncated_stream() {
        let mut bytes = vec![0; 8 + 0x68];
        bytes[..4].copy_from_slice(&8u32.to_le_bytes());
        bytes[8..16].copy_from_slice(&0x66u64.to_le_bytes());
        validate_tree(&bytes, Some(&mut HashMap::new()), true).unwrap();
        bytes[8 + 0x10..8 + 0x18].copy_from_slice(&8u64.to_le_bytes());
        assert!(validate_tree(&bytes, None, false).is_err());
        bytes[8 + 0x10..8 + 0x18].fill(0);
        bytes[8 + 0x60..8 + 0x62].copy_from_slice(&1u16.to_le_bytes());
        assert!(validate_tree(&bytes, None, false).is_err());
    }
}
