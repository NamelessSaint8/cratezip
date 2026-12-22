use std::collections::HashMap;

use super::{DirectoryRecord, DirectoryTree, Metadata, ParsedEntry, align8};

/// Limits for archives that require bounded traversal of the metadata graph.
#[derive(Clone, Copy, Debug)]
pub struct MetadataLimits {
    pub max_entries: usize,
    pub max_depth: usize,
    pub max_path_bytes: usize,
    pub max_total_path_bytes: usize,
}

/// The raw directory-entry fields retained for editing or reparse fixups.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RawFields {
    None,
    Reparse,
    All,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RawDentryMetadata {
    pub reserved: [u8; 16],
    pub reserved_tail: [u8; 4],
    pub reparse_tail: [u8; 4],
    pub tagged: Vec<u8>,
}

pub struct DetailedMetadata {
    pub metadata: Metadata,
    pub extra: HashMap<String, RawDentryMetadata>,
}

impl DirectoryTree<'_> {
    pub(super) fn check_offset(&self, at: usize) -> Result<(), String> {
        if self.limits.is_none() {
            return Ok(());
        }
        if !(self.root..self.bytes.len()).contains(&at) || at % 8 != 0 {
            return Err("Invalid WIM directory offset".to_string());
        }
        Ok(())
    }

    /// Bound path expansion and graph traversal before decoding the entry.
    pub(super) fn register(
        &mut self,
        record: &DirectoryRecord<'_>,
        parent: usize,
    ) -> Result<usize, String> {
        let Some(limits) = self.limits else {
            return Ok(0);
        };
        if !self.seen.insert(record.at) || self.seen.len() > limits.max_entries {
            return Err("Invalid or repeated WIM directory entry".to_string());
        }
        let fault = || "WIM paths exceed metadata limit".to_string();
        // Each UTF-16 name byte can expand to at most twice that many UTF-8
        // bytes. Include the separator, exactly as the archive budget does.
        let path = parent
            .checked_add(record.name_bytes() * 2 + 1)
            .filter(|&path| path <= limits.max_path_bytes)
            .ok_or_else(fault)?;
        self.total_path = self
            .total_path
            .checked_add(path)
            .filter(|&total| total <= limits.max_total_path_bytes)
            .ok_or_else(fault)?;
        Ok(path)
    }

    pub(super) fn retain(&mut self, record: &DirectoryRecord<'_>, parsed: &ParsedEntry) {
        if self.fields == RawFields::None {
            return;
        }
        if let Some(fields) = record.raw_fields(self.fields, parsed) {
            // The root entry is first even after sorting a child list.
            let root = self.entries.first().map_or("", |entry| entry.path.as_str());
            let path = if root.is_empty() {
                parsed.entry.path.clone()
            } else {
                format!("{root}/{}", parsed.entry.path)
            };
            self.extra.insert(path, fields);
        }
    }
}

impl DirectoryRecord<'_> {
    fn raw_fields(&self, mode: RawFields, parsed: &ParsedEntry) -> Option<RawDentryMetadata> {
        let e = self.bytes;
        let mut fields = RawDentryMetadata {
            reserved: e[0x18..0x28].try_into().unwrap(),
            reserved_tail: e[0x54..0x58].try_into().unwrap(),
            reparse_tail: [0; 4],
            tagged: Vec::new(),
        };
        if parsed.entry.reparse_tag.is_some() {
            fields.reparse_tail = e[0x5c..0x60].try_into().unwrap();
        }
        if mode == RawFields::All {
            fields.tagged = e
                .get(align8(parsed.names_end)..)
                .unwrap_or_default()
                .to_vec();
            (fields != RawDentryMetadata::default()).then_some(fields)
        } else {
            (fields.reparse_tail != [0; 4]).then_some(fields)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        ATTRIBUTE_DIRECTORY, ATTRIBUTE_REPARSE_POINT, parse_metadata, parse_metadata_strict,
        tests::entry,
    };
    use super::*;

    const LIMITS: MetadataLimits = MetadataLimits {
        max_entries: 1_000_000,
        max_depth: 128,
        max_path_bytes: 32_768,
        max_total_path_bytes: 128 * 1024 * 1024,
    };

    fn raw_tree(root_name: &str) -> Vec<u8> {
        let mut bytes = vec![8, 0, 0, 0, 0, 0, 0, 0];
        let mut root = entry(root_name, ATTRIBUTE_DIRECTORY, ([0; 20], &[]), 0);
        let children = (bytes.len() + root.len()) as u64;
        root[0x10..0x18].copy_from_slice(&children.to_le_bytes());
        root[0x18..0x28].fill(7);
        bytes.extend(root);
        let mut link = entry(
            "link",
            ATTRIBUTE_REPARSE_POINT,
            ([3; 20], &[("ads", [4; 20])]),
            0,
        );
        link[0x18..0x28].fill(1);
        link[0x54..0x58].fill(2);
        link[0x5c..0x60].copy_from_slice(&[3, 4, 5, 6]);
        let end = align8(super::super::u64_at(&link, 0) as usize);
        link.splice(end..end, [9; 8]);
        link[..8].copy_from_slice(&((end + 8) as u64).to_le_bytes());
        bytes.extend(link);
        bytes.extend([0; 8]);
        bytes
    }

    #[test]
    fn strict_raw_modes_preserve_wire_fields_and_legacy_entries() {
        for root in ["", "root"] {
            let bytes = raw_tree(root);
            let legacy = parse_metadata(&bytes).unwrap();
            let link = if root.is_empty() {
                "link".to_owned()
            } else {
                format!("{root}/link")
            };
            let reparse = RawDentryMetadata {
                reserved: [1; 16],
                reserved_tail: [2; 4],
                reparse_tail: [3, 4, 5, 6],
                tagged: Vec::new(),
            };
            let all = RawDentryMetadata {
                tagged: vec![9; 8],
                ..reparse.clone()
            };
            let root_fields = RawDentryMetadata {
                reserved: [7; 16],
                ..Default::default()
            };
            for (mode, expected) in [
                (RawFields::None, HashMap::new()),
                (RawFields::Reparse, HashMap::from([(link.clone(), reparse)])),
                (
                    RawFields::All,
                    HashMap::from([(root.to_owned(), root_fields), (link, all)]),
                ),
            ] {
                let detailed = parse_metadata_strict(&bytes, LIMITS, mode).unwrap();
                assert_eq!(detailed.metadata, legacy);
                assert_eq!(detailed.extra, expected, "{root:?}, {mode:?}");
            }
        }
    }

    #[test]
    fn strict_graph_and_path_budgets_fail_closed() {
        let bytes = raw_tree("");
        let exact = MetadataLimits {
            max_entries: 2,
            max_depth: 1,
            max_path_bytes: 18,
            max_total_path_bytes: 19,
        };
        assert!(parse_metadata_strict(&bytes, exact, RawFields::All).is_ok());
        for (limits, message) in [
            (
                MetadataLimits {
                    max_entries: 1,
                    ..exact
                },
                "Invalid or repeated WIM directory entry",
            ),
            (
                MetadataLimits {
                    max_depth: 0,
                    ..exact
                },
                "WIM directory is too deep",
            ),
            (
                MetadataLimits {
                    max_path_bytes: 17,
                    ..exact
                },
                "WIM paths exceed metadata limit",
            ),
            (
                MetadataLimits {
                    max_total_path_bytes: 18,
                    ..exact
                },
                "WIM paths exceed metadata limit",
            ),
        ] {
            let result = parse_metadata_strict(&bytes, limits, RawFields::None);
            assert_eq!(result.err().unwrap(), message);
        }
        let mut security = bytes;
        security[4..8].copy_from_slice(&2u32.to_le_bytes());
        let limits = MetadataLimits {
            max_entries: 1,
            ..LIMITS
        };
        assert_eq!(
            parse_metadata_strict(&security, limits, RawFields::None)
                .err()
                .unwrap(),
            "Invalid WIM security metadata"
        );
    }

    #[test]
    fn validates_root_and_rejects_repeated_child_or_truncated_stream() {
        let mut bytes = vec![0; 8 + 0x68];
        bytes[..4].copy_from_slice(&8u32.to_le_bytes());
        bytes[8..16].copy_from_slice(&0x66u64.to_le_bytes());
        parse_metadata_strict(&bytes, LIMITS, RawFields::All).unwrap();
        for (offset, expected) in [
            (8u64, "Invalid or repeated WIM directory entry"),
            (9u64, "Invalid WIM directory offset"),
        ] {
            bytes[8 + 0x10..8 + 0x18].copy_from_slice(&offset.to_le_bytes());
            assert_eq!(
                parse_metadata_strict(&bytes, LIMITS, RawFields::None)
                    .err()
                    .unwrap(),
                expected
            );
        }
        bytes[8 + 0x10..8 + 0x18].fill(0);
        bytes[8 + 0x60..8 + 0x62].copy_from_slice(&1u16.to_le_bytes());
        assert!(
            parse_metadata_strict(&bytes, LIMITS, RawFields::None)
                .err()
                .unwrap()
                .contains("extra stream past the end")
        );
    }
}
