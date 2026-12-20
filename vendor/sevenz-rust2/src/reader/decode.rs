use super::*;

#[derive(Clone, Copy)]
pub(super) struct DecodeRequest<'a> {
    pub(super) archive: &'a Archive,
    pub(super) block_index: usize,
    pub(super) password: &'a Password,
    pub(super) thread_count: u32,
    pub(super) memory_limit_kb: usize,
}

impl<R: Read + Seek> ArchiveReader<R> {
    pub(super) fn build_decode_stack<'r>(
        source: &'r mut R,
        request: DecodeRequest<'_>,
    ) -> Result<Box<dyn Read + 'r>, Error> {
        let DecodeRequest {
            archive,
            block_index,
            password,
            thread_count,
            memory_limit_kb,
        } = request;
        let block = &archive.blocks[block_index];
        if block.total_input_streams > block.total_output_streams {
            return Self::build_decode_stack2(source, request);
        }
        let first_pack_stream_index = archive.stream_map.block_first_pack_stream_index[block_index];
        let block_offset = SIGNATURE_HEADER_SIZE
            .checked_add(archive.pack_pos)
            .and_then(|v| {
                v.checked_add(archive.stream_map.pack_stream_offsets[first_pack_stream_index])
            })
            .ok_or_else(|| Error::other("block offset out of range"))?;

        let crc = linear_block_crc(archive, block_index);

        source.seek(SeekFrom::Start(block_offset))?;
        let pack_size = archive.pack_sizes[first_pack_stream_index];

        let mut decoder: Box<dyn Read> = Box::new(BoundedReader::new(source, pack_size));
        let block = &archive.blocks[block_index];
        let num_coders = block.coders.len();
        let memory = DecoderMemory::new(memory_limit_kb);
        for (position, (index, coder)) in block.ordered_coder_iter().enumerate() {
            if coder.num_in_streams != 1 || coder.num_out_streams != 1 {
                return Err(Error::unsupported(
                    "Multi input/output stream coders are not supported",
                ));
            }
            let coder_unpack_size = block.get_unpack_size_at_index(index);
            let next = add_decoder(
                decoder,
                coder_unpack_size,
                coder,
                password,
                &memory,
                thread_count,
            )?;
            decoder = bound_inner_coder(next, coder_unpack_size, position + 1 < num_coders);
        }
        if let Some(crc) = crc {
            decoder = Box::new(Crc32VerifyingPassthroughReader::new(
                decoder,
                block.get_unpack_size(),
                crc,
            ));
        }

        Ok(decoder)
    }
}

fn linear_block_crc(archive: &Archive, block_index: usize) -> Option<u64> {
    let block = &archive.blocks[block_index];
    if block.has_crc {
        return Some(block.crc);
    }
    // A single stream may store the block CRC in SubStreamsInfo. For multiple streams
    // the CRCs verify individual members instead of the whole block.
    if block.num_unpack_sub_streams != 1 {
        return None;
    }
    let info = archive.sub_streams_info.as_ref()?;
    let index = archive.stream_map.block_first_sub_stream_index[block_index];
    if info.has_crc.contains(index) {
        Some(info.crcs[index])
    } else {
        None
    }
}
