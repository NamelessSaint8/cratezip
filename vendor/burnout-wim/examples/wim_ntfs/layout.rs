use std::collections::HashMap;
use std::io::{Read, Seek};

use burnout_layout::ntfs::{NewFile, Times};
use burnout_wim::sha1::Digest;
use burnout_wim::{Dentry, Metadata};

use super::WimSource;

// Sparse, compressed and encrypted files need attributes the writer does not make yet.
const KEPT: u32 = 0x0001 | 0x0002 | 0x0004 | 0x0010 | 0x0020 | 0x0080 | 0x0100 | 0x1000 | 0x2000;

#[derive(Ord, PartialOrd, Eq, PartialEq)]
pub(super) struct Fill {
    offset: u64,
    pub(super) hash: Digest,
    pub(super) file: usize,
    pub(super) stream: Option<usize>,
}

#[derive(Default)]
pub(super) struct TreeLayout<'a> {
    pub(super) security: &'a [Vec<u8>],
    pub(super) files: Vec<NewFile>,
    pub(super) fills: Vec<Fill>,
}

impl<'a> TreeLayout<'a> {
    pub(super) fn prepare(
        tree: &'a Metadata,
        input: &mut WimSource<impl Read + Seek>,
    ) -> Result<Self, String> {
        let mut layout = Self {
            security: &tree.security,
            ..Self::default()
        };
        let mut directories = HashMap::new();
        let mut groups = HashMap::new();
        for entry in tree.entries.iter().skip(1) {
            let (parent_path, leaf) = entry.path.rsplit_once('/').unwrap_or(("", &entry.path));
            let parent = parent_index(&directories, parent_path, entry)?;
            let group = (entry.hard_link_group != 0 && !entry.is_directory())
                .then_some(entry.hard_link_group);
            if let Some(&first) = group.and_then(|group| groups.get(&group)) {
                let file: &mut NewFile = &mut layout.files[first];
                file.links.push((parent, leaf.to_string()));
                continue;
            }
            let index = layout.files.len();
            let file = layout.file(entry, (parent, leaf), input)?;
            if file.directory {
                directories.insert(entry.path.as_str(), index);
            }
            if let Some(group) = group {
                groups.insert(group, index);
            }
            layout.files.push(file);
        }
        layout.fills.sort();
        Ok(layout)
    }

    pub(super) fn links(&self) -> usize {
        self.files.iter().map(|file| file.links.len()).sum()
    }

    fn file(
        &mut self,
        entry: &Dentry,
        location: (Option<usize>, &str),
        input: &mut WimSource<impl Read + Seek>,
    ) -> Result<NewFile, String> {
        let mut file = NewFile {
            parent: location.0,
            name: location.1.to_string(),
            directory: entry.is_directory(),
            size: 0,
            attributes: entry.attributes & KEPT,
            times: Times {
                creation: entry.creation_time,
                modification: entry.last_write_time,
                record_change: entry.last_write_time,
                access: entry.last_access_time,
            },
            security: entry.security_id.map(|id| id as usize),
            links: Vec::new(),
            reparse: None,
            streams: Vec::new(),
        };
        if let Some(tag) = entry.reparse_tag {
            let body = input.bytes(
                entry.data_hash(),
                "a reparse point names no stream",
                u16::MAX as u64,
            )?;
            file.reparse = Some(reparse(tag, &body)?);
        } else if let Some(&hash) = entry.data_hash() {
            let blob = input
                .blob(&hash)
                .ok_or_else(|| format!("{} names no stream", entry.path))?;
            file.size = blob.resource.original_bytes;
            if !file.directory {
                self.fill(blob, None);
            }
        }
        for stream in entry
            .streams
            .iter()
            .filter(|stream| !stream.name.is_empty())
        {
            let size = if stream.hash == [0; 20] {
                0
            } else {
                let blob = input.blob(&stream.hash).ok_or("a stream names no blob")?;
                let size = blob.resource.original_bytes;
                if size > 0 {
                    self.fill(blob, Some(file.streams.len()));
                }
                size
            };
            file.streams.push((stream.name.clone(), size));
        }
        Ok(file)
    }

    fn fill(&mut self, blob: &burnout_wim::Blob, stream: Option<usize>) {
        self.fills.push(Fill {
            offset: blob.resource.offset,
            hash: blob.hash,
            file: self.files.len(),
            stream,
        });
    }
}

fn parent_index(
    directories: &HashMap<&str, usize>,
    path: &str,
    entry: &Dentry,
) -> Result<Option<usize>, String> {
    if path.is_empty() {
        Ok(None)
    } else {
        directories
            .get(path)
            .copied()
            .map(Some)
            .ok_or_else(|| format!("no parent for {}", entry.path))
    }
}

fn reparse(tag: u32, body: &[u8]) -> Result<Vec<u8>, String> {
    let len = u16::try_from(body.len()).map_err(|_| "reparse data exceeds u16 length")?;
    let mut record = tag.to_le_bytes().to_vec();
    record.extend_from_slice(&len.to_le_bytes());
    record.extend_from_slice(&[0, 0]);
    record.extend_from_slice(body);
    Ok(record)
}

#[cfg(test)]
#[test]
fn reparse_record_has_exact_length_and_rejects_unrepresentable_payload() {
    assert_eq!(
        reparse(0xa000000c, b"link").unwrap(),
        b"\x0c\0\0\xa0\x04\0\0\0link"
    );
    assert!(reparse(0xa000000c, &vec![0; 65_536]).is_err());
}

#[cfg(test)]
mod tests {
    use super::*;
    use burnout_wim::{parse_metadata, read_blobs, read_resource, read_wim, ExtraStream};
    use std::io::Cursor;

    fn fixture() -> (WimSource<Cursor<&'static [u8]>>, Metadata) {
        let name = "lzx-32k.wim";
        let mut file = Cursor::new(include_bytes!("../../tests/data/lzx-32k.wim").as_slice());
        let wim = read_wim(&mut file, name).unwrap();
        let blobs = read_blobs(&mut file, &wim.header, name).unwrap();
        let meta = blobs.iter().find(|blob| blob.is_metadata()).unwrap();
        let bytes = read_resource(&mut file, &wim.header, &meta.resource, name).unwrap();
        let tree = parse_metadata(&bytes).unwrap();
        let source = WimSource {
            file,
            header: wim.header,
            name: name.into(),
            blobs: blobs.into_iter().map(|blob| (blob.hash, blob)).collect(),
        };
        (source, tree)
    }

    #[test]
    fn named_and_empty_streams_use_their_own_placements() {
        let (mut input, mut tree) = fixture();
        let entry = tree
            .entries
            .iter()
            .position(|entry| entry.path == "calls.bin")
            .unwrap();
        let hash = tree.entries[entry].hash;
        tree.entries[entry].streams = vec![
            ExtraStream {
                name: "payload".into(),
                hash,
            },
            ExtraStream {
                name: "empty".into(),
                hash: [0; 20],
            },
        ];
        let layout = TreeLayout::prepare(&tree, &mut input).unwrap();
        let file = layout
            .files
            .iter()
            .position(|file| file.name == "calls.bin")
            .unwrap();
        assert_eq!(
            layout.files[file].streams,
            [("payload".into(), 140_000), ("empty".into(), 0)]
        );
        let fills: Vec<_> = layout
            .fills
            .iter()
            .filter(|fill| fill.file == file)
            .map(|fill| fill.stream)
            .collect();
        assert_eq!(fills, [None, Some(0)]);
        tree.entries[entry].streams[0].hash = [1; 20];
        assert!(TreeLayout::prepare(&tree, &mut input).is_err());
    }

    #[test]
    fn reparse_and_missing_parent_validation_precedes_writes() {
        let (mut input, mut tree) = fixture();
        let entry = tree
            .entries
            .iter()
            .position(|entry| entry.path == "docs/deep/small.txt")
            .unwrap();
        tree.entries[entry].reparse_tag = Some(0xa000000c);
        let layout = TreeLayout::prepare(&tree, &mut input).unwrap();
        let member = layout
            .files
            .iter()
            .find(|file| file.name == "small.txt")
            .unwrap();
        assert_eq!(
            member.reparse.as_deref(),
            Some(b"\x0c\0\0\xa0\x09\0\0\0one line\n".as_slice())
        );
        let too_large = tree
            .entries
            .iter()
            .position(|entry| entry.path == "calls.bin")
            .unwrap();
        tree.entries[too_large].reparse_tag = Some(0xa000000c);
        assert!(TreeLayout::prepare(&tree, &mut input).is_err());
        tree.entries[too_large].reparse_tag = None;
        tree.entries[entry].path = "missing/small.txt".into();
        assert!(TreeLayout::prepare(&tree, &mut input).is_err());
    }
}
