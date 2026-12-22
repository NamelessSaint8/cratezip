use super::{CountingWriter, Result};
use crate::{EncoderConfiguration, Error, encoder};
use crc32fast::Hasher;
use std::{
    cell::Cell,
    io::{Read, Write},
    rc::Rc,
};

#[derive(Debug)]
pub(super) struct EncodedStream {
    pub(super) packed_size: u64,
    pub(super) packed_crc: u32,
    pub(super) sizes: Vec<u64>,
    pub(super) crc: u32,
}

pub(super) fn create_writer<'a, O: Write + 'a>(
    methods: &[EncoderConfiguration],
    out: O,
    more_sizes: &mut Vec<Rc<Cell<usize>>>,
) -> Result<Box<dyn Write + 'a>> {
    let mut encoder: Box<dyn Write> = Box::new(out);
    for (index, method) in methods.iter().enumerate() {
        let counting = CountingWriter::new(encoder);
        if index != 0 {
            more_sizes.push(counting.counting());
        }
        encoder = Box::new(encoder::add_encoder(counting, method)?);
    }
    Ok(encoder)
}

/// Encode one stream and record the sizes of every coder output, along with the
/// CRCs of the original and packed bytes.
pub(super) fn encode_stream(
    output: &mut impl Write,
    methods: &[EncoderConfiguration],
    reader: &mut impl Read,
    context: impl Fn(&str) -> String,
) -> Result<EncodedStream> {
    let mut compressed = CompressWrapWriter::new(output);
    let mut more_sizes = Vec::with_capacity(methods.len() - 1);
    let (size, crc) = {
        let encoder = create_writer(methods, &mut compressed, &mut more_sizes)?;
        let mut input = CompressWrapWriter::new(encoder);
        let mut buf = [0; 4096];
        loop {
            let n = reader
                .read(&mut buf)
                .map_err(|e| Error::io_msg(e, context("read source")))?;
            if n == 0 {
                break;
            }
            input
                .write_all(&buf[..n])
                .map_err(|e| Error::io_msg(e, context("encode")))?;
        }
        input
            .flush()
            .map_err(|e| Error::io_msg(e, context("flush")))?;
        // The 7z encoders close their stream on the empty write after flush.
        let _ = input
            .write(&[])
            .map_err(|e| Error::io_msg(e, context("finish")))?;
        input.stats()
    };
    let (packed_size, packed_crc) = compressed.stats();
    let sizes = unpack_sizes(&more_sizes, size as u64);
    Ok(EncodedStream {
        packed_size: packed_size as u64,
        packed_crc,
        sizes,
        crc,
    })
}

fn unpack_sizes(intermediate: &[Rc<Cell<usize>>], input_size: u64) -> Vec<u64> {
    let mut sizes = Vec::with_capacity(intermediate.len() + 1);
    sizes.extend(intermediate.iter().map(|s| s.get() as u64));
    sizes.push(input_size);
    sizes
}

/// Compress the header in one write to retain the writer's header framing.
pub(super) fn encode_header(
    raw: &[u8],
    methods: &[EncoderConfiguration],
) -> std::io::Result<(Vec<u8>, EncodedStream)> {
    let mut output = Vec::with_capacity(raw.len() / 2);
    let mut compressed = CompressWrapWriter::new(&mut output);
    let mut more_sizes = Vec::new();
    {
        let mut encoder = create_writer(methods, &mut compressed, &mut more_sizes)
            .map_err(std::io::Error::other)?;
        encoder.write_all(raw)?;
        encoder.flush()?;
        let _ = encoder.write(&[])?;
    }
    let (size, packed_crc) = compressed.stats();
    let sizes = unpack_sizes(&more_sizes, raw.len() as u64);
    Ok((
        output,
        EncodedStream {
            packed_size: size as u64,
            packed_crc,
            sizes,
            crc: crc32fast::hash(raw),
        },
    ))
}

pub(super) struct CompressWrapWriter<W> {
    writer: W,
    crc: Hasher,
    bytes_written: usize,
}

impl<W> CompressWrapWriter<W> {
    pub(super) fn new(writer: W) -> Self {
        Self {
            writer,
            crc: Hasher::new(),
            bytes_written: 0,
        }
    }

    pub(super) fn stats(self) -> (usize, u32) {
        (self.bytes_written, self.crc.finalize())
    }
}

impl<W: Write> Write for CompressWrapWriter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let len = self.writer.write(buf)?;
        self.crc.update(&buf[..len]);
        self.bytes_written += len;
        Ok(len)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.writer.flush()
    }
}
