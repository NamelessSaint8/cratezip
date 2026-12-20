use std::{io::Write, sync::Arc};

use super::*;
use crate::{Block, Coder, EncoderConfiguration, encoder};
#[derive(Debug, Clone, Default)]
pub(crate) struct UnpackInfo {
    pub(crate) blocks: Vec<BlockInfo>,
}

impl UnpackInfo {
    pub(crate) fn add(
        &mut self,
        methods: Arc<Vec<EncoderConfiguration>>,
        sizes: Vec<u64>,
        crc: u32,
    ) {
        self.blocks.push(BlockInfo {
            methods,
            sizes,
            crc,
            num_sub_unpack_streams: 1,
            ..Default::default()
        })
    }

    pub(super) fn add_multiple(
        &mut self,
        methods: Arc<Vec<EncoderConfiguration>>,
        encoded: EncodedStream,
        substreams: SubStreams,
    ) {
        self.blocks.push(BlockInfo {
            methods,
            sizes: encoded.sizes,
            crc: encoded.crc,
            num_sub_unpack_streams: substreams.sizes.len() as u64,
            sub_stream_crcs: substreams.crcs,
            sub_stream_sizes: substreams.sizes,
            raw: None,
        })
    }

    /// A block copied from another archive by [`ArchiveWriter::push_raw_block`], written back
    /// with the coders it was read with.
    pub(super) fn add_raw(&mut self, block: &Block, substreams: SubStreams) {
        self.blocks.push(BlockInfo {
            raw: Some(block.clone()),
            sizes: block.unpack_sizes.clone(),
            crc: block.crc as u32,
            num_sub_unpack_streams: substreams.sizes.len() as u64,
            sub_stream_sizes: substreams.sizes,
            sub_stream_crcs: substreams.crcs,
            ..Default::default()
        })
    }

    /// Writes the UnpackInfo. `with_block_crcs` writes the CRC of each block. The encoded header
    /// sets it. Data blocks store their CRCs in the SubStreamsInfo. A block with a CRC gets no CRC
    /// in the SubStreamsInfo.
    pub(crate) fn write_to<H: Write>(
        &mut self,
        header: &mut H,
        with_block_crcs: bool,
    ) -> std::io::Result<()> {
        header.write_all(&[K_UNPACK_INFO, K_FOLDER])?;
        write_u64(header, self.blocks.len() as u64)?;
        header.write_u8(0)?;
        let mut cache = Vec::with_capacity(32);
        for block in self.blocks.iter() {
            block.write_to(header, &mut cache)?;
        }
        header.write_u8(K_CODERS_UNPACK_SIZE)?;
        for size in self.blocks.iter().flat_map(|block| &block.sizes) {
            write_u64(header, *size)?;
        }
        if with_block_crcs {
            write_crcs(header, self.blocks.iter().map(|block| block.crc))?;
        }
        header.write_u8(K_END)?;
        Ok(())
    }

    pub(crate) fn write_substreams<H: Write>(&self, header: &mut H) -> std::io::Result<()> {
        header.write_u8(K_SUB_STREAMS_INFO)?;

        // Only write K_NUM_UNPACK_STREAM if any folder has != 1 substream.
        let needs_num_unpack_stream = self.blocks.iter().any(|f| f.num_sub_unpack_streams != 1);

        if needs_num_unpack_stream {
            header.write_u8(K_NUM_UNPACK_STREAM)?;
            for f in &self.blocks {
                write_u64(header, f.num_sub_unpack_streams)?;
            }
        }

        self.write_substream_sizes(header)?;
        let mut crcs = self
            .blocks
            .iter()
            .flat_map(BlockInfo::substream_crcs)
            .peekable();
        if crcs.peek().is_some() {
            write_crcs(header, crcs.copied())?;
        }

        header.write_u8(K_END)?;
        Ok(())
    }

    fn write_substream_sizes<H: Write>(&self, header: &mut H) -> std::io::Result<()> {
        // Only folders with multiple substreams need explicit sizes. Write N-1;
        // the reader computes the last size from the folder's unpack size.
        let folders = self.blocks.iter().filter(|f| f.sub_stream_sizes.len() > 1);
        if folders.clone().next().is_some() {
            header.write_u8(K_SIZE)?;
            for folder in folders {
                debug_assert_eq!(
                    folder.sub_stream_sizes.len(),
                    folder.num_sub_unpack_streams as usize
                );
                for size in &folder.sub_stream_sizes[..folder.sub_stream_sizes.len() - 1] {
                    write_u64(header, *size)?;
                }
            }
        }
        Ok(())
    }
}

fn write_crcs(header: &mut impl Write, crcs: impl Iterator<Item = u32>) -> std::io::Result<()> {
    header.write_all(&[K_CRC, 1])?; // all CRCs defined.
    for crc in crcs {
        header.write_u32(crc)?;
    }
    Ok(())
}

#[derive(Debug, Clone, Default)]
pub(crate) struct BlockInfo {
    pub(crate) methods: Arc<Vec<EncoderConfiguration>>,
    /// Set for a block copied as it was encoded, whose coders are written from here rather than
    /// from `methods`.
    pub(crate) raw: Option<Block>,
    pub(crate) sizes: Vec<u64>,
    pub(crate) crc: u32,
    pub(crate) num_sub_unpack_streams: u64,
    pub(crate) sub_stream_sizes: Vec<u64>,
    pub(crate) sub_stream_crcs: Vec<u32>,
}

impl BlockInfo {
    fn substream_crcs(&self) -> &[u32] {
        match self.num_sub_unpack_streams {
            0 => &[],
            1 => self
                .sub_stream_crcs
                .get(..1)
                .unwrap_or_else(|| std::slice::from_ref(&self.crc)),
            _ => &self.sub_stream_crcs,
        }
    }

    pub(crate) fn write_to<W: Write>(
        &self,
        header: &mut W,
        cache: &mut Vec<u8>,
    ) -> std::io::Result<()> {
        if let Some(block) = &self.raw {
            return write_raw_block(block, header);
        }
        cache.clear();
        let mut num_coders = 0;
        for mc in self.methods.iter() {
            num_coders += 1;
            self.write_single_codec(mc, cache)?;
        }
        write_u64(header, num_coders as u64)?;
        header.write_all(cache)?;
        for i in 0..num_coders - 1 {
            write_u64(header, i as u64 + 1)?;
            write_u64(header, i as u64)?;
        }
        Ok(())
    }

    fn write_single_codec<H: Write>(
        &self,
        mc: &EncoderConfiguration,
        out: &mut H,
    ) -> std::io::Result<()> {
        let id = mc.method.id();
        let mut temp = [0u8; 256];
        let props = encoder::get_options_as_properties(mc.method, mc.options.as_ref(), &mut temp);
        let mut codec_flags = id.len() as u8;
        if !props.is_empty() {
            codec_flags |= 0x20;
        }
        out.write_u8(codec_flags)?;
        out.write_all(id)?;
        if !props.is_empty() {
            out.write_u8(props.len() as u8)?;
            out.write_all(props)?;
        }
        Ok(())
    }
}

/// Write a block's coders back as the reader parsed them: the inverse of `read_block`, so that a
/// coder chain of any shape, bind pairs and several packed streams included, survives the trip.
fn write_raw_block<W: Write>(block: &Block, header: &mut W) -> std::io::Result<()> {
    write_u64(header, block.coders.len() as u64)?;
    for coder in &block.coders {
        write_raw_coder(coder, header)?;
    }
    for pair in &block.bind_pairs {
        write_u64(header, pair.in_index)?;
        write_u64(header, pair.out_index)?;
    }
    // A single packed stream is implied: the one input no bind pair consumes.
    if block.packed_streams.len() > 1 {
        for stream in &block.packed_streams {
            write_u64(header, *stream)?;
        }
    }
    Ok(())
}

fn write_raw_coder<W: Write>(coder: &Coder, header: &mut W) -> std::io::Result<()> {
    let id = coder.encoder_method_id();
    let simple = coder.num_in_streams == 1 && coder.num_out_streams == 1;
    let mut flags = id.len() as u8;
    if !simple {
        flags |= 0x10;
    }
    if !coder.properties.is_empty() {
        flags |= 0x20;
    }
    header.write_u8(flags)?;
    header.write_all(id)?;
    if !simple {
        write_u64(header, coder.num_in_streams)?;
        write_u64(header, coder.num_out_streams)?;
    }
    if !coder.properties.is_empty() {
        write_u64(header, coder.properties.len() as u64)?;
        header.write_all(&coder.properties)?;
    }
    Ok(())
}
