use super::{Result, SubStreams};
use crate::{Archive, ArchiveEntry, Block, Error, archive::SIGNATURE_HEADER_SIZE};
use std::io::{Read, Seek, SeekFrom, Write};

/// Validated metadata for an encoded block, before any packed bytes are written.
pub(super) struct RawBlock<'a> {
    pub(super) block: &'a Block,
    pub(super) substreams: SubStreams,
    pub(super) entries: Vec<ArchiveEntry>,
    pub(super) streams: Vec<PackStream>,
    index: usize,
}

pub(super) struct PackStream {
    offset: u64,
    pub(super) size: u64,
    pub(super) crc: Option<u32>,
}

impl<'a> RawBlock<'a> {
    pub(super) fn new(
        archive: &'a Archive,
        index: usize,
        rename: &mut impl FnMut(&ArchiveEntry) -> String,
    ) -> Result<Self> {
        let block = archive
            .blocks
            .get(index)
            .ok_or_else(|| Error::other(format!("push_raw_block: no block {index}")))?;
        // Empty entries are sometimes mapped to a solid block but have no sub-stream there.
        let entries: Vec<_> = archive
            .files
            .iter()
            .zip(&archive.stream_map.file_block_index)
            .filter(|(entry, block)| entry.has_stream && **block == Some(index))
            .map(|(entry, _)| ArchiveEntry {
                name: rename(entry),
                ..entry.clone()
            })
            .collect();
        if entries.len() != block.num_unpack_sub_streams {
            return Err(Error::other(format!(
                "push_raw_block: block {index} has {} entries for {} sub-streams",
                entries.len(),
                block.num_unpack_sub_streams
            )));
        }
        let substreams = substreams(archive, block, index)?;
        let streams = packed_streams(archive, block, index)?;
        Ok(Self {
            block,
            substreams,
            entries,
            streams,
            index,
        })
    }

    pub(super) fn copy_streams(
        &self,
        source: &mut (impl Read + Seek),
        output: &mut impl Write,
    ) -> Result<()> {
        for stream in &self.streams {
            source.seek(SeekFrom::Start(stream.offset))?;
            let copied = std::io::copy(&mut (&mut *source).take(stream.size), output)?;
            if copied != stream.size {
                return Err(Error::other(format!(
                    "push_raw_block: block {} is truncated",
                    self.index
                )));
            }
        }
        Ok(())
    }
}

fn unmapped(index: usize) -> Error {
    // An archive without FilesInfo has blocks but no stream map for them.
    Error::other(format!(
        "push_raw_block: block {index} is missing from the stream map"
    ))
}

fn substreams(archive: &Archive, block: &Block, index: usize) -> Result<SubStreams> {
    let first = *archive
        .stream_map
        .block_first_sub_stream_index
        .get(index)
        .ok_or_else(|| unmapped(index))?;
    let end = first
        .checked_add(block.num_unpack_sub_streams)
        .ok_or_else(|| unmapped(index))?;
    let info = archive.sub_streams_info.as_ref();
    let mut sizes = Vec::with_capacity(block.num_unpack_sub_streams);
    let mut crcs = Vec::with_capacity(block.num_unpack_sub_streams);
    for stream in first..end {
        let crc = match info {
            Some(info) if info.has_crc.contains(stream) => {
                *info.crcs.get(stream).ok_or_else(|| unmapped(index))? as u32
            }
            // A lone sub-stream may carry its CRC on the block instead.
            _ if block.num_unpack_sub_streams == 1 && block.has_crc => block.crc as u32,
            _ => {
                return Err(Error::other(format!(
                    "push_raw_block: block {index} has an entry without a CRC"
                )));
            }
        };
        crcs.push(crc);
        let size = match info {
            Some(info) => *info
                .unpack_sizes
                .get(stream)
                .ok_or_else(|| unmapped(index))?,
            None => block.get_unpack_size(),
        };
        sizes.push(size);
    }
    Ok(SubStreams { sizes, crcs })
}

fn packed_streams(archive: &Archive, block: &Block, index: usize) -> Result<Vec<PackStream>> {
    let map = &archive.stream_map;
    let first = *map
        .block_first_pack_stream_index
        .get(index)
        .ok_or_else(|| unmapped(index))?;
    let end = first
        .checked_add(block.packed_streams.len())
        .ok_or_else(|| unmapped(index))?;
    let mut streams = Vec::with_capacity(block.packed_streams.len());
    for stream in first..end {
        let size = *archive
            .pack_sizes
            .get(stream)
            .ok_or_else(|| unmapped(index))?;
        let stream_offset = *map
            .pack_stream_offsets
            .get(stream)
            .ok_or_else(|| unmapped(index))?;
        let offset = SIGNATURE_HEADER_SIZE
            .checked_add(archive.pack_pos)
            .and_then(|offset| offset.checked_add(stream_offset))
            .ok_or_else(|| {
                Error::other(format!(
                    "push_raw_block: block {index} lies past the end of any file"
                ))
            })?;
        let crc = if archive.pack_crcs_defined.contains(stream) {
            Some(
                *archive
                    .pack_crcs
                    .get(stream)
                    .ok_or_else(|| unmapped(index))? as u32,
            )
        } else {
            None
        };
        streams.push(PackStream { offset, size, crc });
    }
    Ok(streams)
}
