use crate::wim_image::{EditDentry, MAX_METADATA};
use anyhow::{Result, ensure};
use burnout_wim::ExtraStream;
use std::collections::BTreeMap;

const DENTRY_SIZE: usize = 0x66;

pub(super) fn directory_metadata(
    security: &[u8],
    root: &EditDentry,
    items: &BTreeMap<String, EditDentry>,
) -> Result<Vec<u8>> {
    let mut groups = BTreeMap::<&str, Vec<&EditDentry>>::new();
    for record in items.values() {
        let parent = record
            .entry
            .path
            .rsplit_once('/')
            .map_or("", |(parent, _)| parent);
        groups.entry(parent).or_default().push(record);
    }
    let mut bytes = security.to_vec();
    bytes.resize(bytes.len().next_multiple_of(8), 0);
    let root_at = bytes.len();
    write_dentry(&mut bytes, root, "")?;
    bytes.extend([0; 8]);
    let mut pending = vec![("", root_at)];
    while let Some((parent, entry_at)) = pending.pop() {
        let Some(children) = groups.remove(parent) else {
            continue;
        };
        let child_at = bytes.len() as u64;
        bytes[entry_at + 0x10..entry_at + 0x18].copy_from_slice(&child_at.to_le_bytes());
        for child in children {
            let entry_at = bytes.len();
            let name = child
                .entry
                .path
                .rsplit('/')
                .next()
                .expect("member has a name");
            write_dentry(&mut bytes, child, name)?;
            if child.entry.is_directory() {
                pending.push((&child.entry.path, entry_at));
            }
        }
        bytes.extend([0; 8]);
    }
    ensure!(groups.is_empty(), "A WIM member has no parent directory");
    Ok(bytes)
}

fn write_dentry(bytes: &mut Vec<u8>, record: &EditDentry, name: &str) -> Result<()> {
    let entry = &record.entry;
    let long = name.encode_utf16().count() * 2;
    let short = entry.short_name.encode_utf16().count() * 2;
    let names_length =
        (DENTRY_SIZE + long + short + 2 * usize::from(long != 0) + 2 * usize::from(short != 0))
            .next_multiple_of(8);
    let length = (names_length + record.extra.tagged.len()).next_multiple_of(8);
    let start = bytes.len();
    ensure!(
        start + length + 8 <= MAX_METADATA as usize,
        "WIM directory metadata exceeds its size limit"
    );
    let mut dentry = [0; DENTRY_SIZE];
    dentry[..8].copy_from_slice(&(length as u64).to_le_bytes());
    dentry[8..12].copy_from_slice(&entry.attributes.to_le_bytes());
    dentry[12..16].copy_from_slice(&entry.security_id.unwrap_or(u32::MAX).to_le_bytes());
    dentry[0x18..0x28].copy_from_slice(&record.extra.reserved);
    dentry[0x28..0x30].copy_from_slice(&entry.creation_time.to_le_bytes());
    dentry[0x30..0x38].copy_from_slice(&entry.last_access_time.to_le_bytes());
    dentry[0x38..0x40].copy_from_slice(&entry.last_write_time.to_le_bytes());
    dentry[0x40..0x54].copy_from_slice(&entry.hash);
    dentry[0x54..0x58].copy_from_slice(&record.extra.reserved_tail);
    if let Some(tag) = entry.reparse_tag {
        dentry[0x58..0x5c].copy_from_slice(&tag.to_le_bytes());
        dentry[0x5c..0x60].copy_from_slice(&record.extra.reparse_tail);
    } else {
        dentry[0x58..0x60].copy_from_slice(&entry.hard_link_group.to_le_bytes());
    }
    dentry[0x60..0x62].copy_from_slice(&u16::try_from(entry.streams.len())?.to_le_bytes());
    dentry[0x62..0x64].copy_from_slice(&u16::try_from(short)?.to_le_bytes());
    dentry[0x64..0x66].copy_from_slice(&u16::try_from(long)?.to_le_bytes());
    bytes.extend(dentry);
    for part in [name, &entry.short_name] {
        write_name(bytes, part);
    }
    bytes.resize(start + names_length, 0);
    bytes.extend_from_slice(&record.extra.tagged);
    bytes.resize(start + length, 0);
    for stream in &entry.streams {
        write_stream(bytes, stream)?;
    }
    Ok(())
}

fn write_name(bytes: &mut Vec<u8>, name: &str) {
    if !name.is_empty() {
        for code in name.encode_utf16().chain([0]) {
            bytes.extend(code.to_le_bytes());
        }
    }
}

fn write_stream(bytes: &mut Vec<u8>, stream: &ExtraStream) -> Result<()> {
    let name_bytes = u16::try_from(stream.name.encode_utf16().count() * 2)?;
    let length =
        (0x26 + usize::from(name_bytes) + 2 * usize::from(name_bytes != 0)).next_multiple_of(8);
    let start = bytes.len();
    ensure!(
        start + length + 8 <= MAX_METADATA as usize,
        "WIM directory metadata exceeds its size limit"
    );
    bytes.extend_from_slice(&(length as u64).to_le_bytes());
    bytes.extend_from_slice(&[0; 8]);
    bytes.extend_from_slice(&stream.hash);
    bytes.extend_from_slice(&name_bytes.to_le_bytes());
    write_name(bytes, &stream.name);
    bytes.resize(start + length, 0);
    Ok(())
}
