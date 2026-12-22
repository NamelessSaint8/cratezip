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
        let block_offset = block_offset(archive, block_index)?;

        let crc = linear_block_crc(archive, block_index);

        source.seek(SeekFrom::Start(block_offset))?;
        let pack_size = archive.pack_sizes[first_pack_stream_index];

        let mut decoder = build_linear_decoder(
            Box::new(BoundedReader::new(source, pack_size)),
            block,
            LinearDecodeSettings {
                password,
                memory_limit_kb,
                mode: LinearDecodeMode::Entries { thread_count },
            },
        )?;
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

pub(super) fn block_offset(archive: &Archive, block_index: usize) -> Result<u64, Error> {
    let first = archive.stream_map.block_first_pack_stream_index[block_index];
    SIGNATURE_HEADER_SIZE
        .checked_add(archive.pack_pos)
        .and_then(|position| position.checked_add(archive.stream_map.pack_stream_offsets[first]))
        .ok_or_else(|| Error::other("block offset out of range"))
}

pub(super) enum LinearDecodeMode {
    Header,
    Entries { thread_count: u32 },
}

pub(super) struct LinearDecodeSettings<'a> {
    pub(super) password: &'a Password,
    pub(super) memory_limit_kb: usize,
    pub(super) mode: LinearDecodeMode,
}

pub(super) fn build_linear_decoder<'r>(
    mut decoder: Box<dyn Read + 'r>,
    block: &Block,
    settings: LinearDecodeSettings<'_>,
) -> Result<Box<dyn Read + 'r>, Error> {
    let (memory, thread_count) = match settings.mode {
        LinearDecodeMode::Header => (DecoderMemory::for_header(settings.memory_limit_kb), 1),
        LinearDecodeMode::Entries { thread_count } => {
            (DecoderMemory::new(settings.memory_limit_kb), thread_count)
        }
    };
    for (position, (index, coder)) in block.ordered_coder_iter().enumerate() {
        if coder.num_in_streams != 1 || coder.num_out_streams != 1 {
            return Err(match settings.mode {
                LinearDecodeMode::Header => {
                    Error::other("Multi input/output stream coders are not yet supported")
                }
                LinearDecodeMode::Entries { .. } => {
                    Error::unsupported("Multi input/output stream coders are not supported")
                }
            });
        }
        let unpack_size = block.get_unpack_size_at_index(index);
        let next = add_decoder(
            decoder,
            unpack_size,
            coder,
            settings.password,
            &memory,
            thread_count,
        )?;
        decoder = bound_inner_coder(next, unpack_size, position + 1 < block.coders.len());
    }
    Ok(decoder)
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
