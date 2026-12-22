// CrateZip addition to sevenz-rust2. Licensed under Apache-2.0.

use ::deflate64::InflaterManaged;
use std::io::{self, BufRead, BufReader, Read};

/// The 64 KiB window, Huffman tables, inflater state and input buffer.
pub(super) const MEMORY_KIB: usize = 128;

pub struct Deflate64Reader<R> {
    input: BufReader<R>,
    inflater: Box<InflaterManaged>,
    remaining: u64,
}

impl<R: Read> Deflate64Reader<R> {
    pub(super) fn new(input: R, remaining: u64) -> Self {
        Self {
            input: BufReader::new(input),
            inflater: Box::new(InflaterManaged::new()),
            remaining,
        }
    }

    fn inflate(&mut self, output: &mut [u8]) -> io::Result<usize> {
        while !self.inflater.finished() {
            let input = self.input.fill_buf()?;
            let result = self.inflater.inflate(input, output);
            self.input.consume(result.bytes_consumed);
            if result.data_error {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Invalid Deflate64 stream",
                ));
            }
            if result.bytes_written != 0 {
                return Ok(result.bytes_written);
            }
            if result.bytes_consumed == 0 && !self.inflater.finished() {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "Incomplete Deflate64 stream",
                ));
            }
        }
        Ok(0)
    }
}

impl<R: Read> Read for Deflate64Reader<R> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if output.is_empty() {
            return Ok(0);
        }
        let count = output
            .len()
            .min(usize::try_from(self.remaining).unwrap_or(usize::MAX));
        let written = if count == 0 {
            0
        } else {
            let written = self.inflate(&mut output[..count])?;
            if written == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "Deflate64 stream ends before its declared size",
                ));
            }
            self.remaining -= written as u64;
            written
        };
        // The enclosing 7z reader can stop at the declared length. Validate
        // the compressed end here before it accepts the last decoded bytes.
        if self.remaining == 0 && self.inflate(&mut [0])? != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Deflate64 stream exceeds its declared size",
            ));
        }
        Ok(written)
    }
}
