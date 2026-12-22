use super::*;

impl Archive {
    pub(super) fn calculate_stream_map(
        archive: &mut Archive,
        limits: &mut HeaderLimits,
    ) -> Result<(), Error> {
        let mut stream_map = StreamMap::default();
        map_packed_streams(archive, &mut stream_map, limits)?;
        map_file_spans(archive, &mut stream_map, limits)?;
        validate_block_spans(archive, &stream_map)?;
        archive.stream_map = stream_map;
        Ok(())
    }
}

fn map_packed_streams(
    archive: &Archive,
    stream_map: &mut StreamMap,
    limits: &mut HeaderLimits,
) -> Result<(), Error> {
    let mut next_block_pack_stream_index = 0;
    let num_blocks = archive.blocks.len();
    stream_map.block_first_pack_stream_index = limits.vec(num_blocks, 0)?;
    for i in 0..num_blocks {
        stream_map.block_first_pack_stream_index[i] = next_block_pack_stream_index;
        // A block's pack-stream span `[first .. first + packed_streams.len())` is later
        // used to slice `pack_stream_offsets`/`pack_sizes` in `build_decode_stack{,2}`.
        // Reject a block whose span runs past the available pack streams instead of
        // panicking there.
        next_block_pack_stream_index = next_block_pack_stream_index
            .checked_add(archive.blocks[i].packed_streams.len())
            .ok_or_else(|| Error::other("pack stream index overflow"))?;
        if next_block_pack_stream_index > archive.pack_sizes.len() {
            return Err(Error::other(
                "block references pack streams beyond the available pack sizes",
            ));
        }
    }

    // `SubStreamsInfo` is indexed by the running sub-stream count over all
    // blocks. Record each block's first index here so `build_decode_stack`
    // does not re-sum the preceding blocks every time it opens one, which
    // made extracting an archive of many non-solid blocks quadratic.
    let mut next_sub_stream_index: usize = 0;
    stream_map.block_first_sub_stream_index = limits.vec(num_blocks, 0)?;
    for i in 0..num_blocks {
        stream_map.block_first_sub_stream_index[i] = next_sub_stream_index;
        next_sub_stream_index = next_sub_stream_index
            .checked_add(archive.blocks[i].num_unpack_sub_streams)
            .ok_or_else(|| Error::other("sub-stream index overflow"))?;
    }

    let mut next_pack_stream_offset: u64 = 0;
    let num_pack_sizes = archive.pack_sizes.len();
    stream_map.pack_stream_offsets = limits.vec(num_pack_sizes, 0)?;
    for i in 0..num_pack_sizes {
        stream_map.pack_stream_offsets[i] = next_pack_stream_offset;
        next_pack_stream_offset = next_pack_stream_offset
            .checked_add(archive.pack_sizes[i])
            .ok_or_else(|| Error::other("pack stream offset overflow"))?;
    }

    Ok(())
}

fn map_file_spans(
    archive: &mut Archive,
    stream_map: &mut StreamMap,
    limits: &mut HeaderLimits,
) -> Result<(), Error> {
    let num_blocks = archive.blocks.len();
    stream_map.block_first_file_index = limits.vec(num_blocks, 0)?;
    stream_map.block_end_file_index = limits.vec(num_blocks, 0)?;
    stream_map.file_block_index = limits.vec(archive.files.len(), None)?;
    let mut next_block_index = 0;
    let mut next_block_unpack_stream_index = 0;
    for i in 0..archive.files.len() {
        if !archive.files[i].has_stream && next_block_unpack_stream_index == 0 {
            stream_map.file_block_index[i] = None;
            continue;
        }
        if next_block_unpack_stream_index == 0 {
            start_block(archive, stream_map, &mut next_block_index, i)?;
        }
        stream_map.file_block_index[i] = Some(next_block_index);
        stream_map.block_end_file_index[next_block_index] = i + 1;
        if !archive.files[i].has_stream {
            continue;
        }

        //set `compressed_size` of first file in block
        if stream_map.block_first_file_index[next_block_index] == i {
            let first_pack_stream_index =
                stream_map.block_first_pack_stream_index[next_block_index];
            let pack_size = *archive
                .pack_sizes
                .get(first_pack_stream_index)
                .ok_or_else(|| {
                    Error::other("block references a pack stream index beyond pack_sizes")
                })?;

            archive.files[i].compressed_size = pack_size;
        }

        next_block_unpack_stream_index += 1;
        if next_block_unpack_stream_index >= archive.blocks[next_block_index].num_unpack_sub_streams
        {
            next_block_index += 1;
            next_block_unpack_stream_index = 0;
        }
    }

    Ok(())
}

fn start_block(
    archive: &Archive,
    stream_map: &mut StreamMap,
    block_index: &mut usize,
    file_index: usize,
) -> Result<(), Error> {
    while let Some(block) = archive.blocks.get(*block_index) {
        stream_map.block_first_file_index[*block_index] = file_index;
        stream_map.block_end_file_index[*block_index] = file_index;
        if block.num_unpack_sub_streams > 0 {
            return Ok(());
        }
        *block_index += 1;
    }
    Err(Error::other("Too few blocks in archive"))
}

fn validate_block_spans(archive: &Archive, stream_map: &StreamMap) -> Result<(), Error> {
    // The sub-stream count is an independent header quantity. Reject a block that
    // declares more sub-streams than there are files from its first file on.
    for (b, block) in archive.blocks.iter().enumerate() {
        let start = stream_map.block_first_file_index[b];
        let end = start
            .checked_add(block.num_unpack_sub_streams)
            .ok_or_else(|| Error::other("block file span overflow"))?;
        if end > archive.files.len() {
            return Err(Error::other(
                "block declares more sub-streams than the archive has files",
            ));
        }
    }

    Ok(())
}
