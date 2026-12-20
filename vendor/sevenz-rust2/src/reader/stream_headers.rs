use super::block_header::{read_block_crcs, read_block_sizes};
use super::*;

impl Archive {
    pub(super) fn read_pack_info<R: Read>(
        header: &mut R,
        archive: &mut Archive,
        limits: &mut HeaderLimits,
    ) -> Result<(), Error> {
        archive.pack_pos = read_variable_u64(header)?;
        let num_pack_streams = limits.count(
            read_variable_u64(header)?,
            "num pack streams exceeds the available input",
        )?;
        limits.check_streams(num_pack_streams, MAX_BLOCK_IN_STREAMS as usize)?;
        let mut nid = header.read_u8()?;
        if nid == K_SIZE {
            archive.pack_sizes = limits.vec(num_pack_streams, 0)?;
            for i in 0..archive.pack_sizes.len() {
                archive.pack_sizes[i] = read_variable_u64(header)?;
            }
            nid = header.read_u8()?;
        }

        if nid == K_CRC {
            (archive.pack_crcs_defined, archive.pack_crcs) =
                read_crc_values(header, num_pack_streams, limits)?;
            nid = header.read_u8()?;
        }

        if nid != K_END {
            return Err(Error::BadTerminatedPackInfo(nid));
        }

        Ok(())
    }
    pub(super) fn read_unpack_info<R: Read>(
        header: &mut R,
        archive: &mut Archive,
        limits: &mut HeaderLimits,
    ) -> Result<(), Error> {
        archive.blocks = Self::read_block_definitions(header, limits)?;
        let nid = header.read_u8()?;
        if nid != K_CODERS_UNPACK_SIZE {
            return Err(Error::other("Expected kCodersUnpackSize"));
        }

        for block in archive.blocks.iter_mut() {
            read_block_sizes(header, block, limits)?;
        }

        let mut nid = header.read_u8()?;
        if nid == K_CRC {
            read_block_crcs(header, &mut archive.blocks, limits)?;
            nid = header.read_u8()?;
        }
        if nid != K_END {
            return Err(Error::BadTerminatedUnpackInfo);
        }

        Ok(())
    }

    fn read_block_definitions<R: Read>(
        header: &mut R,
        limits: &mut HeaderLimits,
    ) -> Result<Vec<Block>, Error> {
        let nid = header.read_u8()?;
        if nid != K_FOLDER {
            return Err(Error::other("Expected kFolder"));
        }
        let num_blocks = limits.count(
            read_variable_u64(header)?,
            "num blocks exceeds the available input",
        )?;
        limits.check_streams(num_blocks, 1)?;

        let mut blocks = limits.with_capacity(num_blocks)?;
        let external = header.read_u8()?;
        if external != 0 {
            return Err(Error::ExternalUnsupported);
        }

        for _ in 0..num_blocks {
            blocks.push(Self::read_block(header, limits)?);
        }

        Ok(blocks)
    }

    pub(super) fn read_sub_streams_info<R: Read>(
        header: &mut R,
        archive: &mut Archive,
        limits: &mut HeaderLimits,
    ) -> Result<(), Error> {
        let mut nid = header.read_u8()?;
        let total_unpack_streams = read_substream_counts(
            header,
            &mut archive.blocks,
            nid == K_NUM_UNPACK_STREAM,
            limits,
        )?;
        if nid == K_NUM_UNPACK_STREAM {
            nid = header.read_u8()?;
        }

        let mut sub_streams_info = SubStreamsInfo {
            unpack_sizes: limits.vec(total_unpack_streams, 0)?,
            has_crc: limits.bit_set(total_unpack_streams)?,
            crcs: limits.vec(total_unpack_streams, 0)?,
        };

        read_substream_sizes(
            header,
            &archive.blocks,
            &mut sub_streams_info,
            nid == K_SIZE,
        )?;
        if nid == K_SIZE {
            nid = header.read_u8()?;
        }

        if nid == K_CRC {
            read_substream_crcs(header, &archive.blocks, &mut sub_streams_info, limits)?;
            nid = header.read_u8()?;
        }

        if nid != K_END {
            return Err(Error::BadTerminatedSubStreamsInfo);
        }

        archive.sub_streams_info = Some(sub_streams_info);
        Ok(())
    }
}

fn read_crc_values(
    header: &mut impl Read,
    count: usize,
    limits: &mut HeaderLimits,
) -> Result<(BitSet, Vec<u64>), Error> {
    let defined = read_all_or_bits(header, count, limits)?;
    let mut values = limits.vec(count, 0)?;
    for (index, crc) in values.iter_mut().enumerate() {
        if defined.contains(index) {
            *crc = header.read_u32()? as u64;
        }
    }
    Ok((defined, values))
}

fn read_substream_counts(
    header: &mut impl Read,
    blocks: &mut [Block],
    explicit: bool,
    limits: &HeaderLimits,
) -> Result<usize, Error> {
    if !explicit {
        for block in blocks.iter_mut() {
            block.num_unpack_sub_streams = 1;
        }
        return Ok(blocks.len());
    }
    let mut total = 0usize;
    for block in blocks.iter_mut() {
        let count = limits.count(
            read_variable_u64(header)?,
            "numStreams exceeds the available input",
        )?;
        block.num_unpack_sub_streams = count;
        // Every sub-stream consumes header bytes. Keep the sum bounded before allocation.
        total = total
            .checked_add(count)
            .filter(|&count| count <= limits.len)
            .ok_or_else(|| Error::other("total unpack streams exceeds available input"))?;
        limits.check_streams(total, 1)?;
    }
    Ok(total)
}

fn read_substream_sizes(
    header: &mut impl Read,
    blocks: &[Block],
    info: &mut SubStreamsInfo,
    explicit: bool,
) -> Result<(), Error> {
    let mut next = 0;
    for block in blocks {
        if block.num_unpack_sub_streams == 0 {
            continue;
        }
        let preceding = if explicit {
            block.num_unpack_sub_streams - 1
        } else {
            0
        };
        let sum = read_preceding_sizes(header, &mut info.unpack_sizes[next..next + preceding])?;
        next += preceding;
        // The last size is the block total less the preceding sizes.
        info.unpack_sizes[next] = block.get_unpack_size().checked_sub(sum).ok_or_else(|| {
            Error::other("sum of unpack sizes of block exceeds total unpack size")
        })?;
        next += 1;
    }
    Ok(())
}

fn read_preceding_sizes(header: &mut impl Read, sizes: &mut [u64]) -> Result<u64, Error> {
    let mut sum = 0u64;
    for size in sizes {
        *size = read_variable_u64(header)?;
        sum = sum
            .checked_add(*size)
            .ok_or_else(|| Error::other("sub-stream size sum overflow"))?;
    }
    Ok(sum)
}

fn has_single_block_crc(block: &Block) -> bool {
    block.num_unpack_sub_streams == 1 && block.has_crc
}

fn read_substream_crcs(
    header: &mut impl Read,
    blocks: &[Block],
    info: &mut SubStreamsInfo,
    limits: &mut HeaderLimits,
) -> Result<(), Error> {
    let num_digests = blocks
        .iter()
        .filter(|block| !has_single_block_crc(block))
        .map(|block| block.num_unpack_sub_streams)
        .sum();
    let (defined, values) = read_crc_values(header, num_digests, limits)?;
    let mut next_crc = 0;
    let mut next_missing_crc = 0;
    for block in blocks {
        if has_single_block_crc(block) {
            info.has_crc.insert(next_crc);
            info.crcs[next_crc] = block.crc;
            next_crc += 1;
            continue;
        }
        for _ in 0..block.num_unpack_sub_streams {
            set_substream_crc(
                info,
                next_crc,
                values[next_missing_crc],
                defined.contains(next_missing_crc),
            );
            next_crc += 1;
            next_missing_crc += 1;
        }
    }
    Ok(())
}

fn set_substream_crc(info: &mut SubStreamsInfo, index: usize, value: u64, defined: bool) {
    if defined {
        info.has_crc.insert(index);
    } else {
        info.has_crc.remove(index);
    }
    info.crcs[index] = value;
}
