use super::*;

impl Archive {
    pub(super) fn read_block<R: Read>(
        header: &mut R,
        limits: &mut HeaderLimits,
    ) -> Result<Block, Error> {
        let num_coders = limits.count(
            read_variable_u64(header)?,
            "num coders exceeds the available input",
        )?;
        if num_coders > MAX_BLOCK_CODERS {
            return Err(Error::other("Block has too many coders"));
        }
        let mut coders = limits.with_capacity(num_coders)?;
        let mut counts = StreamCounts::default();
        for _ in 0..num_coders {
            coders.push(read_coder(header, limits, &mut counts)?);
        }
        let mut block = Block {
            coders,
            total_input_streams: counts.inputs as usize,
            total_output_streams: counts.outputs as usize,
            ..Block::default()
        };
        read_block_bindings(header, &mut block, limits)?;
        Ok(block)
    }
}

pub(super) fn read_block_sizes(
    header: &mut impl Read,
    block: &mut Block,
    limits: &mut HeaderLimits,
) -> Result<(), Error> {
    // `total_output_streams` is bounded in `read_block`, but clamp the eager
    // reservation to the header length as well so it can never over-allocate.
    let tos = block.total_output_streams;
    block.unpack_sizes = limits.with_capacity(tos.min(limits.len))?;
    for _ in 0..tos {
        block.unpack_sizes.push(read_variable_u64(header)?);
    }
    // Filters and encryption add little to the data they pass on. An inner coder that
    // declares far more than the block output decodes data no entry accounts for.
    let max_inner_size = block
        .get_unpack_size()
        .saturating_mul(2)
        .saturating_add(MAX_INNER_CODER_SURPLUS);
    if block.unpack_sizes.iter().any(|&size| size > max_inner_size) {
        return Err(Error::other(
            "an inner coder declares more than its block output",
        ));
    }
    Ok(())
}

pub(super) fn read_block_crcs(
    header: &mut impl Read,
    blocks: &mut [Block],
    limits: &mut HeaderLimits,
) -> Result<(), Error> {
    let defined = read_all_or_bits(header, blocks.len(), limits)?;
    for (index, block) in blocks.iter_mut().enumerate() {
        block.has_crc = defined.contains(index);
        if block.has_crc {
            block.crc = header.read_u32()? as u64;
        }
    }
    Ok(())
}

#[derive(Default)]
struct StreamCounts {
    inputs: u64,
    outputs: u64,
}

impl StreamCounts {
    fn add(&mut self, coder: &Coder, limits: &HeaderLimits) -> Result<(), Error> {
        // Bind-pair and packed-stream entries consume header bytes. Do not permit an
        // overflowing sum of attacker-controlled stream counts to evade that bound.
        let count_error = || Error::other("coder stream counts exceed available input");
        self.inputs = self
            .inputs
            .checked_add(coder.num_in_streams)
            .ok_or_else(count_error)?;
        self.outputs = self
            .outputs
            .checked_add(coder.num_out_streams)
            .ok_or_else(count_error)?;
        if self.inputs > limits.len as u64 || self.outputs > limits.len as u64 {
            return Err(count_error());
        }
        if self.inputs > MAX_BLOCK_IN_STREAMS {
            return Err(Error::other("Block has too many input streams"));
        }
        Ok(())
    }
}

fn read_coder(
    header: &mut impl Read,
    limits: &mut HeaderLimits,
    counts: &mut StreamCounts,
) -> Result<Coder, Error> {
    let bits = header.read_u8()?;
    let mut coder = Coder::default();
    coder.id_size = (bits & 0xF) as usize;
    header.read_exact(coder.decompression_method_id_mut())?;
    if bits & 0x10 == 0 {
        coder.num_in_streams = 1;
        coder.num_out_streams = 1;
    } else {
        coder.num_in_streams = read_variable_u64(header)?;
        coder.num_out_streams = read_variable_u64(header)?;
        // The block keeps one unpack size for each coder.
        if coder.num_out_streams != 1 {
            return Err(Error::other("Coder must have exactly one output stream"));
        }
    }
    counts.add(&coder, limits)?;
    if bits & 0x20 != 0 {
        let size = limits.count(
            read_variable_u64(header)?,
            "properties size exceeds the available input",
        )?;
        coder.properties = limits.vec(size, 0u8)?;
        header.read_exact(&mut coder.properties)?;
    }
    if bits & 0x80 != 0 {
        return Err(Error::other(
            "Alternative methods are unsupported, please report. The reference implementation doesn't support them either.",
        ));
    }
    Ok(coder)
}

fn read_block_bindings(
    header: &mut impl Read,
    block: &mut Block,
    limits: &mut HeaderLimits,
) -> Result<(), Error> {
    let num_bind_pairs = block
        .total_output_streams
        .checked_sub(1)
        .ok_or_else(|| Error::other("Total output streams can't be 0"))?;
    let mut inputs_used = limits.vec(block.total_input_streams, false)?;
    let mut outputs_used = limits.vec(block.total_output_streams, false)?;
    block.bind_pairs = limits.with_capacity(num_bind_pairs)?;
    for _ in 0..num_bind_pairs {
        let bp = BindPair {
            in_index: read_variable_u64(header)?,
            out_index: read_variable_u64(header)?,
        };
        validate_bind_pair(&bp, &mut inputs_used, &mut outputs_used)?;
        block.bind_pairs.push(bp);
    }
    let num_packed_streams = block
        .total_input_streams
        .checked_sub(num_bind_pairs)
        .ok_or_else(|| {
            Error::other("Total input streams can't be less than the number of bind pairs")
        })?;
    block.packed_streams =
        read_packed_streams(header, &mut inputs_used, num_packed_streams, limits)?;
    Ok(())
}

fn validate_bind_pair(
    bp: &BindPair,
    inputs_used: &mut [bool],
    outputs_used: &mut [bool],
) -> Result<(), Error> {
    // Checked indices prevent out-of-bounds access during coder graph construction.
    if bp.in_index >= inputs_used.len() as u64 || bp.out_index >= outputs_used.len() as u64 {
        return Err(Error::other("bind pair references an out-of-range stream"));
    }
    let (input, output) = (
        &mut inputs_used[bp.in_index as usize],
        &mut outputs_used[bp.out_index as usize],
    );
    if *input || *output {
        return Err(Error::other("bind pair references a stream used before"));
    }
    *input = true;
    *output = true;
    Ok(())
}

fn read_packed_streams(
    header: &mut impl Read,
    inputs_used: &mut [bool],
    count: usize,
    limits: &mut HeaderLimits,
) -> Result<Vec<u64>, Error> {
    if count == 0 {
        return Err(Error::other("Block has no packed streams"));
    }
    let mut packed = limits.vec(count, 0)?;
    if count == 1 {
        let index = inputs_used
            .iter()
            .position(|&used| !used)
            .ok_or_else(|| Error::other("Couldn't find stream's bind pair index"))?;
        packed[0] = index as u64;
    } else {
        for stream in &mut packed {
            let index = read_variable_u64(header)?;
            if index >= inputs_used.len() as u64 || inputs_used[index as usize] {
                return Err(Error::other(
                    "packed stream references an out-of-range or used stream",
                ));
            }
            inputs_used[index as usize] = true;
            *stream = index;
        }
    }
    Ok(packed)
}
