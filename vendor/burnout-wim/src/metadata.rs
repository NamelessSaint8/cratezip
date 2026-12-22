//! The metadata resource of one edition: its security descriptors and its
//! tree of directory entries.
//!
//! The layout follows the WIM format of Microsoft. The security data comes
//! first, then the root entry on the next 8-byte boundary. Each entry with
//! children gives the place of its first child, and the children follow one
//! another, each on an 8-byte boundary, until an entry of length 0.

use super::{u16_at, u32_at, u64_at, utf16le};
use crate::StreamDigest as Digest;
mod strict;
use std::collections::{HashMap, HashSet};
pub use strict::{DetailedMetadata, MetadataLimits, RawDentryMetadata, RawFields};

/// The fixed part of a directory entry, before its names.
const ENTRY_FIXED: usize = 0x66;
/// The fixed part of an entry of an extra stream, before its name.
const STREAM_FIXED: usize = 0x26;
/// The deepest tree that this reader follows. Windows has paths of some
/// tens of levels, so a deeper tree is damaged.
const MAX_DEPTH: usize = 512;

pub const ATTRIBUTE_DIRECTORY: u32 = 0x10;
pub const ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

/// A stream of a file beside its main one, such as an alternate data
/// stream. An extra stream with no name holds the data of the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtraStream {
    pub name: String,
    pub hash: Digest,
}

/// One file or directory of an edition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dentry {
    /// The path from the root, with `/` between the names. The root is "".
    pub path: String,
    pub short_name: String,
    pub attributes: u32,
    /// The index of the security descriptor, or `None`.
    pub security_id: Option<u32>,
    pub creation_time: u64,
    pub last_access_time: u64,
    pub last_write_time: u64,
    /// The SHA-1 of the main stream, or zeros for an empty file.
    pub hash: Digest,
    /// The reparse tag, for a reparse point.
    pub reparse_tag: Option<u32>,
    /// The files that share an ID that is not 0 are hard links of one file.
    pub hard_link_group: u64,
    pub streams: Vec<ExtraStream>,
}

impl Dentry {
    pub fn is_directory(&self) -> bool {
        self.attributes & ATTRIBUTE_DIRECTORY != 0
    }

    /// The SHA-1 of the data of the file: the main stream, or an extra
    /// stream with no name when the main one is empty.
    pub fn data_hash(&self) -> Option<&Digest> {
        if self.hash != [0; 20] {
            return Some(&self.hash);
        }
        self.streams
            .iter()
            .find(|s| s.name.is_empty() && s.hash != [0; 20])
            .map(|s| &s.hash)
    }
}

/// The metadata of one edition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Metadata {
    pub security: Vec<Vec<u8>>,
    /// The root first, and then each entry before the entries inside it.
    pub entries: Vec<Dentry>,
}

/// Read the metadata of one edition from its decompressed bytes.
pub fn parse_metadata(bytes: &[u8]) -> Result<Metadata, String> {
    Ok(parse_tree(bytes, None, RawFields::None)?.metadata)
}

/// Read metadata with checked offsets, graph and path budgets, retaining raw
/// directory fields only when the caller requires them.
pub fn parse_metadata_strict(
    bytes: &[u8],
    limits: MetadataLimits,
    fields: RawFields,
) -> Result<DetailedMetadata, String> {
    parse_tree(bytes, Some(limits), fields)
}

fn parse_tree(
    bytes: &[u8],
    limits: Option<MetadataLimits>,
    fields: RawFields,
) -> Result<DetailedMetadata, String> {
    let (security, after) = security_data(bytes, limits.map(|limits| limits.max_entries))?;
    let root_at = align8(after);
    let mut tree = DirectoryTree {
        bytes,
        entries: Vec::new(),
        pending: Vec::new(),
        limits,
        fields,
        root: root_at,
        seen: HashSet::new(),
        total_path: 0,
        extra: HashMap::new(),
    };
    let root = tree
        .read_record(root_at, "", 0)?
        .ok_or("the metadata holds no root entry")?;
    tree.pending
        .extend(ChildList::new(root.children, "", 1, root.path_weight));
    tree.entries.push(root.entry);
    while let Some(list) = tree.pending.pop() {
        tree.read_list(list)?;
    }
    Ok(DetailedMetadata {
        metadata: Metadata {
            security,
            entries: tree.entries,
        },
        extra: tree.extra,
    })
}

struct ChildList {
    offset: u64,
    parent: String,
    depth: usize,
    path_weight: usize,
}

impl ChildList {
    fn new(offset: u64, parent: &str, depth: usize, path_weight: usize) -> Option<Self> {
        (offset != 0).then(|| Self {
            offset,
            parent: parent.to_owned(),
            depth,
            path_weight,
        })
    }
}

struct DirectoryTree<'a> {
    bytes: &'a [u8],
    entries: Vec<Dentry>,
    pending: Vec<ChildList>,
    limits: Option<MetadataLimits>,
    fields: RawFields,
    root: usize,
    seen: HashSet<usize>,
    total_path: usize,
    extra: HashMap<String, RawDentryMetadata>,
}

impl DirectoryTree<'_> {
    fn read_record(
        &mut self,
        at: usize,
        parent: &str,
        parent_weight: usize,
    ) -> Result<Option<ParsedEntry>, String> {
        self.check_offset(at)?;
        let Some(record) = DirectoryRecord::read(self.bytes, at)? else {
            return Ok(None);
        };
        let path_weight = self.register(&record, parent_weight)?;
        let parsed = record.parse(self.bytes, parent, path_weight)?;
        self.retain(&record, &parsed);
        Ok(Some(parsed))
    }

    fn read_list(&mut self, list: ChildList) -> Result<(), String> {
        let ChildList {
            offset,
            parent,
            depth,
            path_weight,
        } = list;
        if self.limits.is_some_and(|limits| depth > limits.max_depth) {
            return Err("WIM directory is too deep".to_string());
        }
        if depth > MAX_DEPTH {
            return Err(format!("the tree is deeper than {MAX_DEPTH} levels"));
        }
        let first = self.entries.len();
        let mut at = usize::try_from(offset).map_err(|_| format!("an entry at byte {offset}"))?;
        while let Some(parsed) = self.read_record(at, &parent, path_weight)? {
            if parsed.entry.path.rsplit('/').next() == Some("") {
                return Err(format!("an entry in {parent:?} has no name"));
            }
            self.pending.extend(ChildList::new(
                parsed.children,
                &parsed.entry.path,
                depth + 1,
                parsed.path_weight,
            ));
            self.entries.push(parsed.entry);
            if self.entries.len() > self.bytes.len() / 8 {
                return Err("the tree holds more entries than its bytes can".to_string());
            }
            at = parsed.next;
        }
        self.entries[first..].sort_by(|a, b| a.path.cmp(&b.path));
        Ok(())
    }
}

fn align8(n: usize) -> usize {
    (n + 7) & !7
}

/// The security descriptors, and the byte where the security data ends.
fn security_data(
    b: &[u8],
    max_descriptors: Option<usize>,
) -> Result<(Vec<Vec<u8>>, usize), String> {
    if b.len() < 8 {
        return Err("the metadata is shorter than its security data".to_string());
    }
    let total = u32_at(b, 0) as usize;
    let count = u32_at(b, 4) as usize;
    if max_descriptors.is_some_and(|limit| count > limit || !(8..=b.len()).contains(&total)) {
        return Err("Invalid WIM security metadata".to_string());
    }
    let fault = || format!("the security data gives {count} descriptors in {total} bytes");
    let data = &declared_record(b, total as u64, 8).ok_or_else(fault)?[8..];
    let table_bytes = count.checked_mul(8).ok_or_else(fault)?;
    let lengths = data.get(..table_bytes).ok_or_else(fault)?;
    let mut payload = &data[table_bytes..];
    let mut descriptors = Vec::with_capacity(count);
    for (i, length) in lengths.chunks_exact(8).enumerate() {
        let fault = || format!("security descriptor {i} ends past the security data");
        let descriptor = declared_record(payload, u64_at(length, 0), 0).ok_or_else(fault)?;
        descriptors.push(descriptor.to_vec());
        payload = &payload[descriptor.len()..];
    }
    Ok((descriptors, total))
}

/// The UTF-16LE name of `n` bytes at `at`.
fn name_at(b: &[u8], at: usize, n: usize) -> Result<String, String> {
    utf16le(&b[at..at + n])
        .ok_or_else(|| format!("a name of {n} bytes at byte {at}"))?
        .map_err(|_| format!("the name at byte {at} is not UTF-16"))
}

/// The declared record must fit both its wire minimum and the containing metadata.
fn declared_record(remaining: &[u8], length: u64, minimum: usize) -> Option<&[u8]> {
    remaining
        .get(..usize::try_from(length).ok()?)
        .filter(|record| record.len() >= minimum)
}

/// A decoded entry and its checked extent, including all alternate streams.
struct ParsedEntry {
    entry: Dentry,
    children: u64,
    next: usize,
    names_end: usize,
    path_weight: usize,
}

struct DirectoryRecord<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> DirectoryRecord<'a> {
    fn name_bytes(&self) -> usize {
        u16_at(self.bytes, 0x64) as usize
    }

    fn fault(&self, what: &str) -> String {
        format!("the entry at byte {} {what}", self.at)
    }

    fn names(&self) -> Result<(String, String, usize), String> {
        let e = self.bytes;
        let short_bytes = u16_at(e, 0x62) as usize;
        let name_bytes = self.name_bytes();
        let short_at = ENTRY_FIXED + name_bytes + 2 * usize::from(name_bytes != 0);
        let names_end = short_at + short_bytes + 2 * usize::from(short_bytes != 0);
        if names_end > e.len() {
            return Err(self.fault("has names longer than the entry"));
        }
        let name = name_at(e, ENTRY_FIXED, name_bytes)?;
        if name.contains(['/', '\0']) {
            return Err(self.fault(&format!("has the name {name:?}")));
        }
        Ok((name, name_at(e, short_at, short_bytes)?, names_end))
    }

    fn streams(&self, tree: &[u8]) -> Result<(Vec<ExtraStream>, usize), String> {
        let count = u16_at(self.bytes, 0x60) as usize;
        let mut at = align8(self.at + self.bytes.len());
        let mut streams =
            Vec::with_capacity(count.min(tree.len().saturating_sub(at) / STREAM_FIXED));
        for _ in 0..count {
            let remaining = tree
                .get(at..)
                .filter(|bytes| bytes.len() >= STREAM_FIXED)
                .ok_or_else(|| self.fault("has an extra stream past the end of the metadata"))?;
            let name_bytes = u16_at(remaining, 0x24) as usize;
            let stream =
                declared_record(remaining, u64_at(remaining, 0), STREAM_FIXED + name_bytes)
                    .ok_or_else(|| self.fault("has an extra stream that its length cannot hold"))?;
            streams.push(ExtraStream {
                name: name_at(tree, at + STREAM_FIXED, name_bytes)?,
                hash: stream[0x10..0x24].try_into().unwrap(),
            });
            at = align8(at + stream.len());
        }
        Ok((streams, at))
    }

    /// The entry at `at`, or `None` for the entry that ends a list.
    fn read(b: &'a [u8], at: usize) -> Result<Option<Self>, String> {
        let fault = |what: &str| format!("the entry at byte {at} {what}");
        let remaining = b
            .get(at..)
            .filter(|bytes| bytes.len() >= 8)
            .ok_or_else(|| fault("starts past the end of the metadata"))?;
        let length = u64_at(remaining, 0);
        if length <= 8 {
            return Ok(None);
        }
        let e = declared_record(remaining, length, ENTRY_FIXED)
            .ok_or_else(|| fault(&format!("has a length of {length}")))?;
        Ok(Some(Self { bytes: e, at }))
    }
    fn parse(&self, b: &[u8], parent: &str, path_weight: usize) -> Result<ParsedEntry, String> {
        let e = self.bytes;
        let (name, short_name, names_end) = self.names()?;
        let (streams, next) = self.streams(b)?;
        let attributes = u32_at(e, 0x08);
        let security = u32_at(e, 0x0C) as i32;
        let reparse = attributes & ATTRIBUTE_REPARSE_POINT != 0;
        let path = if parent.is_empty() {
            name
        } else {
            format!("{parent}/{name}")
        };
        let entry = Dentry {
            path,
            short_name,
            attributes,
            security_id: (security >= 0).then_some(security as u32),
            creation_time: u64_at(e, 0x28),
            last_access_time: u64_at(e, 0x30),
            last_write_time: u64_at(e, 0x38),
            hash: e[0x40..0x54].try_into().unwrap(),
            reparse_tag: reparse.then(|| u32_at(e, 0x58)),
            hard_link_group: if reparse { 0 } else { u64_at(e, 0x58) },
            streams,
        };
        Ok(ParsedEntry {
            entry,
            children: u64_at(e, 0x10),
            next,
            names_end,
            path_weight,
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// An entry with this name, these attributes, this main hash, these
    /// extra streams and the place of its first child.
    pub(crate) fn entry(
        name: &str,
        attributes: u32,
        data: (Digest, &[(&str, Digest)]),
        children: u64,
    ) -> Vec<u8> {
        let (hash, streams) = data;
        let name16: Vec<u8> = name.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        let mut e = vec![0u8; ENTRY_FIXED];
        e[0x08..0x0C].copy_from_slice(&attributes.to_le_bytes());
        e[0x0C..0x10].copy_from_slice(&(-1i32).to_le_bytes());
        e[0x10..0x18].copy_from_slice(&children.to_le_bytes());
        e[0x38..0x40].copy_from_slice(&7u64.to_le_bytes());
        e[0x40..0x54].copy_from_slice(&hash);
        e[0x58..0x60].copy_from_slice(&5u64.to_le_bytes());
        e[0x60..0x62].copy_from_slice(&(streams.len() as u16).to_le_bytes());
        e[0x64..0x66].copy_from_slice(&(name16.len() as u16).to_le_bytes());
        e.extend_from_slice(&name16);
        if !name16.is_empty() {
            e.extend_from_slice(&[0, 0]);
        }
        let length = e.len() as u64;
        e[..8].copy_from_slice(&length.to_le_bytes());
        e.resize(align8(e.len()), 0);
        for (sname, shash) in streams {
            let n16: Vec<u8> = sname.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
            let mut s = vec![0u8; STREAM_FIXED];
            s[0x10..0x24].copy_from_slice(shash);
            s[0x24..0x26].copy_from_slice(&(n16.len() as u16).to_le_bytes());
            s.extend_from_slice(&n16);
            if !n16.is_empty() {
                s.extend_from_slice(&[0, 0]);
            }
            let slen = s.len() as u64;
            s[..8].copy_from_slice(&slen.to_le_bytes());
            s.resize(align8(s.len()), 0);
            e.extend_from_slice(&s);
        }
        e
    }

    /// A metadata resource: one descriptor of 4 bytes, then the root with
    /// the directory "dir", which holds "b.txt" and "a.txt", and the file
    /// "top.txt" beside it.
    fn sample() -> Vec<u8> {
        let mut m = Vec::new();
        m.extend_from_slice(&24u32.to_le_bytes());
        m.extend_from_slice(&1u32.to_le_bytes());
        m.extend_from_slice(&4u64.to_le_bytes());
        m.extend_from_slice(&[1, 2, 3, 4]);
        m.resize(align8(m.len()), 0);
        let root_at = m.len();
        // The root, its list of children, and the list of "dir".
        let root = entry("", ATTRIBUTE_DIRECTORY, ([0; 20], &[]), 0);
        let top = entry("top.txt", 0x20, ([3; 20], &[("ads", [4; 20])]), 0);
        let dir_len = entry("dir", ATTRIBUTE_DIRECTORY, ([0; 20], &[]), 0).len();
        let children = root_at + root.len();
        let dir_children = children + dir_len + top.len() + 8;
        let mut root = root;
        root[0x10..0x18].copy_from_slice(&(children as u64).to_le_bytes());
        m.extend_from_slice(&root);
        m.extend_from_slice(&entry(
            "dir",
            ATTRIBUTE_DIRECTORY,
            ([0; 20], &[]),
            dir_children as u64,
        ));
        m.extend_from_slice(&top);
        m.extend_from_slice(&[0; 8]);
        m.extend_from_slice(&entry("b.txt", 0x20, ([2; 20], &[]), 0));
        m.extend_from_slice(&entry("a.txt", 0x20, ([0; 20], &[("", [1; 20])]), 0));
        m.extend_from_slice(&[0; 8]);
        m
    }

    #[test]
    fn the_tree_comes_out_with_its_paths_streams_and_security() {
        let m = parse_metadata(&sample()).unwrap();
        assert_eq!(m.security, vec![vec![1, 2, 3, 4]]);
        let paths: Vec<&str> = m.entries.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, ["", "dir", "top.txt", "dir/a.txt", "dir/b.txt"]);
        let top = &m.entries[2];
        assert!(!top.is_directory());
        assert_eq!(top.data_hash(), Some(&[3; 20]));
        assert_eq!(
            top.streams,
            [ExtraStream {
                name: "ads".to_string(),
                hash: [4; 20]
            }]
        );
        assert_eq!(top.security_id, None);
        assert_eq!(top.last_write_time, 7);
        assert_eq!(top.hard_link_group, 5);
        assert_eq!(top.reparse_tag, None);
        // The data of a.txt is in an extra stream with no name.
        assert_eq!(m.entries[3].data_hash(), Some(&[1; 20]));
        assert!(m.entries[1].is_directory());
        assert_eq!(m.entries[1].data_hash(), None);
    }

    #[test]
    fn a_reparse_point_gives_its_tag_and_no_link_group() {
        let mut m = sample();
        // top.txt becomes a reparse point.
        let root_at = 24;
        let children = u64_at(&m, root_at + 0x10) as usize;
        let top = DirectoryRecord::read(&m, children)
            .unwrap()
            .unwrap()
            .parse(&m, "", 0)
            .unwrap()
            .next;
        m[top + 0x08..top + 0x0C].copy_from_slice(&(0x20 | ATTRIBUTE_REPARSE_POINT).to_le_bytes());
        let parsed = parse_metadata(&m).unwrap();
        let top = parsed.entries.iter().find(|e| e.path == "top.txt").unwrap();
        assert_eq!(top.reparse_tag, Some(5));
        assert_eq!(top.hard_link_group, 0);
    }

    #[test]
    fn damaged_metadata_says_what_is_wrong() {
        let good = sample();
        let mut cases: Vec<(Vec<u8>, &str)> = vec![
            (vec![0; 4], "shorter than its security data"),
            (
                {
                    let mut m = good.clone();
                    m[0] = 4;
                    m
                },
                "descriptors in 4 bytes",
            ),
            (
                {
                    let mut m = good.clone();
                    m[8] = 200;
                    m
                },
                "ends past the security data",
            ),
        ];
        let mut long = good.clone();
        long[24..32].copy_from_slice(&100_000u64.to_le_bytes());
        cases.push((long, "has a length of 100000"));
        let mut names = good.clone();
        names[24 + 0x64..24 + 0x66].copy_from_slice(&u16::MAX.to_le_bytes());
        cases.push((names, "has names longer than the entry"));
        let child = u64_at(&good, 24 + 0x10) as usize;
        let mut unsafe_name = good.clone();
        unsafe_name[child + ENTRY_FIXED..child + ENTRY_FIXED + 2]
            .copy_from_slice(&u16::from(b'/').to_le_bytes());
        cases.push((unsafe_name, "has the name"));
        let mut odd_name = good.clone();
        odd_name[child + 0x64..child + 0x66].copy_from_slice(&1u16.to_le_bytes());
        cases.push((odd_name, "a name of 1 bytes"));
        let mut invalid_name = good.clone();
        invalid_name[child + ENTRY_FIXED..child + ENTRY_FIXED + 2]
            .copy_from_slice(&0xd800u16.to_le_bytes());
        cases.push((invalid_name, "the name at byte 102 is not UTF-16"));
        let mut short_entry = good.clone();
        short_entry[child..child + 8].copy_from_slice(&((ENTRY_FIXED - 1) as u64).to_le_bytes());
        cases.push((short_entry, "has a length of 101"));
        let mut huge_descriptor = good.clone();
        huge_descriptor[8..16].copy_from_slice(&u64::MAX.to_le_bytes());
        cases.push((huge_descriptor, "ends past the security data"));
        let mut huge_child = good.clone();
        huge_child[24 + 0x10..24 + 0x18].copy_from_slice(&u64::MAX.to_le_bytes());
        cases.push((huge_child, "entry at byte"));
        let mut loop_ = good.clone();
        // The root lists itself as its child, so the tree has no end.
        loop_[24 + 0x10..24 + 0x18].copy_from_slice(&24u64.to_le_bytes());
        cases.push((loop_, "has no name"));
        for (bytes, says) in cases {
            let e = parse_metadata(&bytes).unwrap_err();
            assert!(e.contains(says), "{says}: {e}");
        }
    }

    #[test]
    fn malformed_alternate_streams_say_what_is_wrong() {
        let good = sample();
        let child = u64_at(&good, 24 + 0x10) as usize;
        let top = DirectoryRecord::read(&good, child)
            .unwrap()
            .unwrap()
            .parse(&good, "", 0)
            .unwrap()
            .next;
        let stream = align8(top + u64_at(&good, top) as usize);
        let truncated_stream = good[..stream + STREAM_FIXED - 1].to_vec();
        let mut cases = vec![(
            truncated_stream,
            "has an extra stream past the end of the metadata",
        )];
        let mut huge_stream = good.clone();
        huge_stream[stream..stream + 8].copy_from_slice(&u64::MAX.to_le_bytes());
        cases.push((
            huge_stream,
            "has an extra stream that its length cannot hold",
        ));
        let mut short_stream = good.clone();
        short_stream[stream..stream + 8].copy_from_slice(&(STREAM_FIXED as u64).to_le_bytes());
        cases.push((
            short_stream,
            "has an extra stream that its length cannot hold",
        ));
        let mut odd_stream = good.clone();
        odd_stream[stream + 0x24..stream + 0x26].copy_from_slice(&1u16.to_le_bytes());
        cases.push((odd_stream, "a name of 1 bytes"));
        let mut invalid_stream = good.clone();
        invalid_stream[stream + STREAM_FIXED..stream + STREAM_FIXED + 2]
            .copy_from_slice(&0xd800u16.to_le_bytes());
        cases.push((invalid_stream, "is not UTF-16"));
        for (bytes, says) in cases {
            let e = parse_metadata(&bytes).unwrap_err();
            assert!(e.contains(says), "{says}: {e}");
        }
    }

    #[test]
    fn unicode_member_and_stream_names_retain_their_bom() {
        let name = "\u{feff}😀";
        let mut bytes = vec![8, 0, 0, 0, 0, 0, 0, 0];
        bytes.extend(entry(
            name,
            ATTRIBUTE_DIRECTORY,
            ([0; 20], &[(name, [7; 20])]),
            0,
        ));
        let metadata = parse_metadata(&bytes).unwrap();
        assert_eq!(metadata.entries[0].path, name);
        assert_eq!(metadata.entries[0].streams[0].name, name);
    }

    #[test]
    fn repeated_named_directory_cannot_expand_beyond_metadata_size() {
        let mut bytes = sample();
        let children = u64_at(&bytes, 24 + 0x10) as usize;
        // The named directory refers to the list containing itself.
        bytes[children + 0x10..children + 0x18].copy_from_slice(&(children as u64).to_le_bytes());
        assert_eq!(
            parse_metadata(&bytes).unwrap_err(),
            "the tree holds more entries than its bytes can"
        );
    }

    #[test]
    fn excessive_directory_depth_is_rejected() {
        let mut bytes = vec![8, 0, 0, 0, 0, 0, 0, 0];
        let mut root = entry("", ATTRIBUTE_DIRECTORY, ([0; 20], &[]), 0);
        let children = (bytes.len() + root.len()) as u64;
        root[0x10..0x18].copy_from_slice(&children.to_le_bytes());
        bytes.extend(root);
        for _ in 0..=MAX_DEPTH {
            let mut dir = entry("d", ATTRIBUTE_DIRECTORY, ([0; 20], &[]), 0);
            let children = (bytes.len() + dir.len() + 8) as u64;
            dir[0x10..0x18].copy_from_slice(&children.to_le_bytes());
            bytes.extend(dir);
            bytes.extend([0; 8]);
        }
        assert!(
            parse_metadata(&bytes)
                .unwrap_err()
                .contains("tree is deeper")
        );
    }
}
