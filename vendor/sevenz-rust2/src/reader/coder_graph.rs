use super::*;

/// The parts of a block that stay the same while the decoder resolves its coder graph.
struct CoderGraph<'a, 'r, R> {
    block: &'a Block,
    sources: &'a [SharedBoundedReader<'r, R>],
    coder_to_stream_map: &'a [usize],
    password: &'a Password,
    thread_count: u32,
    memory: DecoderMemory,
}

const MAX_GRAPH_CODERS: usize = 32;

impl<R: Read + Seek> ArchiveReader<R> {
    pub(super) fn build_decode_stack2<'r>(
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
        if block.coders.len() > MAX_GRAPH_CODERS {
            return Err(Error::unsupported("Block has too many coders"));
        }

        if block.total_input_streams <= block.total_output_streams {
            return Err(Error::other(
                "invalid multi-stream coder input/output relationship",
            ));
        }
        let sources = packed_sources(source, archive, block_index)?;

        let mut coder_to_stream_map = [usize::MAX; MAX_GRAPH_CODERS];

        let mut si = 0;
        for (i, coder) in block.coders.iter().enumerate() {
            coder_to_stream_map[i] = si;
            si += coder.num_in_streams as usize;
        }

        let main_coder_index = main_coder(block)?;

        // Build the decoder for the folder's final output by resolving the main coder's
        // output stream. `get_in_stream2` recursively wires up the whole coder graph,
        // so this also handles single-input filters (e.g. Delta) layered on top of a
        // BCJ2 coder's output, not just a bare BCJ2 main coder.
        let graph = CoderGraph {
            block,
            sources: &sources,
            coder_to_stream_map: &coder_to_stream_map,
            password,
            thread_count,
            memory: DecoderMemory::new(memory_limit_kb),
        };
        let mut decoder = Self::get_in_stream2(&graph, main_coder_index, 0)?;
        if block.has_crc {
            decoder = Box::new(Crc32VerifyingPassthroughReader::new(
                decoder,
                block.get_unpack_size(),
                block.crc,
            ));
        }
        Ok(decoder)
    }

    fn get_in_stream<'r>(
        graph: &CoderGraph<'_, 'r, R>,
        in_stream_index: usize,
        depth: usize,
    ) -> Result<Box<dyn Read + 'r>, Error>
    where
        R: 'r,
    {
        let block = graph.block;
        let index = block
            .packed_streams
            .iter()
            .position(|&i| i == in_stream_index as u64);
        if let Some(index) = index {
            return Ok(Box::new(graph.sources[index].clone()));
        }

        let bp = block
            .find_bind_pair_for_in_stream(in_stream_index as u64)
            .ok_or_else(|| Error::other("Couldn't find bind pair for stream"))?;
        let index = bp.out_index as usize;

        Self::get_in_stream2(graph, index, depth)
    }

    fn get_in_stream2<'r>(
        graph: &CoderGraph<'_, 'r, R>,
        in_stream_index: usize,
        depth: usize,
    ) -> Result<Box<dyn Read + 'r>, Error>
    where
        R: 'r,
    {
        let block = graph.block;
        // Each coder is visited at most once in an acyclic graph, so a traversal deeper
        // than the coder count means the bind pairs form a cycle. Bail out instead of
        // recursing until the stack overflows (an uncatchable abort).
        if depth > block.coders.len() {
            return Err(Error::other("cyclic coder bind-pair graph"));
        }
        let (Some(coder), Some(&start_index)) = (
            block.coders.get(in_stream_index),
            graph.coder_to_stream_map.get(in_stream_index),
        ) else {
            return Err(Error::other("in_stream_index out of range"));
        };
        if start_index == usize::MAX {
            return Err(Error::other("in_stream_index out of range"));
        }
        let uncompressed_len = *block
            .unpack_sizes
            .get(in_stream_index)
            .ok_or_else(|| Error::other("in_stream_index out of range"))?;
        if coder.num_in_streams == 1 {
            let input = Self::get_in_stream(graph, start_index, depth + 1)?;

            let decoder = add_decoder(
                input,
                uncompressed_len,
                coder,
                graph.password,
                &graph.memory,
                graph.thread_count,
            )?;
            return Ok(bound_inner_coder(decoder, uncompressed_len, depth > 0));
        }

        // BCJ2 is the only multi-input coder we support. It takes four input streams
        // (main, call, jump and range-coder) and produces a single output stream.
        if coder.encoder_method_id() == EncoderMethod::ID_BCJ2 {
            let num_in_streams = coder.num_in_streams as usize;
            // The BCJ2 decoder indexes exactly four input streams; reject a malformed count
            // up front instead of handing a short/long input list to the upstream decoder.
            if num_in_streams != 4 {
                return Err(Error::other(
                    "BCJ2 coder must declare exactly four input streams",
                ));
            }
            charge_bcj2(&graph.memory)?;
            let mut inputs: Vec<Box<dyn Read>> = Vec::with_capacity(num_in_streams);
            for i in start_index..start_index + num_in_streams {
                inputs.push(Self::get_in_stream(graph, i, depth + 1)?);
            }
            // The BCJ2 reader requires a finite output length. Also verify
            // complete input consumption: the declaration alone must not
            // establish that the block ended correctly.
            let decoder = Bcj2VerifyingReader::new(inputs, uncompressed_len);
            return Ok(bound_inner_coder(decoder, uncompressed_len, depth > 0));
        }

        Err(Error::unsupported("Unsupported multi-input coder"))
    }
}

fn packed_sources<'r, R: Read + Seek>(
    source: &'r mut R,
    archive: &Archive,
    block_index: usize,
) -> Result<Vec<SharedBoundedReader<'r, R>>, Error> {
    let block = &archive.blocks[block_index];
    let shared_source = Rc::new(RefCell::new(source));
    let first_pack_stream_index = archive.stream_map.block_first_pack_stream_index[block_index];
    let start_pos = SIGNATURE_HEADER_SIZE
        .checked_add(archive.pack_pos)
        .ok_or_else(|| Error::other("pack position out of range"))?;
    let offsets = &archive.stream_map.pack_stream_offsets[first_pack_stream_index..];

    let mut sources = Vec::with_capacity(block.packed_streams.len());

    for (i, offset) in offsets[..block.packed_streams.len()].iter().enumerate() {
        let pack_pos = start_pos
            .checked_add(*offset)
            .ok_or_else(|| Error::other("pack stream offset out of range"))?;
        let pack_size = archive.pack_sizes[first_pack_stream_index + i];
        let pack_end = pack_pos
            .checked_add(pack_size)
            .ok_or_else(|| Error::other("pack stream size out of range"))?;

        let pack_reader = SharedBoundedReader::new(Rc::clone(&shared_source), (pack_pos, pack_end));

        sources.push(pack_reader);
    }
    Ok(sources)
}

fn main_coder(block: &Block) -> Result<usize, Error> {
    let mut used = [false; MAX_GRAPH_CODERS];
    for bp in &block.bind_pairs {
        // Validate the bind pair against the coder array as well as its output stream count.
        let out_index = bp.out_index as usize;
        if out_index >= block.coders.len() {
            return Err(Error::other("bind pair out index exceeds coder count"));
        }
        used[out_index] = true;
    }
    Ok(used[..block.coders.len()]
        .iter()
        .position(|used| !used)
        .unwrap_or(0))
}
