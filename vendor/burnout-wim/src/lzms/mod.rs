//! The LZMS decompressor: the compression of `install.esd` and of solid WIM
//! resources.
//!
//! # Origin and licence
//!
//! This is a port to Rust, by Stiven Gjekaj, of the LZMS decompressor of
//! wimlib (`lzms_decompress.c` and parts of `lzms_common.c`), which Eric
//! Biggers wrote. wimlib gives that code under the LGPL. On 2026-11-13 Eric
//! Biggers gave his permission to use this port under the MIT licence, which
//! is the licence of Burnout. The test encoder in `test_encoder.rs` ports
//! parts of `lzms_compress.c` under the same permission, and it is built for
//! the tests only.
//!
//! # The format
//!
//! LZMS is the compression of the Compression API of Windows 8 and later
//! (`COMPRESS_ALGORITHM_LZMS`). This module decompresses one raw block, as
//! `Decompress()` does with `COMPRESS_ALGORITHM_LZMS | COMPRESS_RAW`. The
//! block does not hold its uncompressed size, so the caller gives it. A WIM
//! file records it beside each chunk.
//!
//! The block is read as little-endian units of 16 bits from **both ends**:
//!
//! * A stream forwards from the start feeds an adaptive binary range decoder.
//!   It decides the type of each item: a literal, an LZ match or a delta
//!   match, with an explicit or a repeated offset.
//! * A stream backwards from the end gives adaptive Huffman symbols
//!   (literals, length slots, offset slots, delta powers) and verbatim extra
//!   bits, with the most significant bit first in each unit.
//!
//! After all items are decoded, an x86 filter is undone over the output.

#![forbid(unsafe_code)]

mod adaptive;
mod bitstream;
mod huffman;
mod matches;
mod range;
mod tables;
mod x86;

#[cfg(test)]
mod test_encoder;

use adaptive::{
    AdaptiveHuffman, DELTA_POWER_CODE, LENGTH_CODE, LENGTH_SLOTS, LITERAL_CODE, OFFSET_CODE,
    OFFSET_SLOTS,
};
use bitstream::InputBitstream;
use matches::{DecoderQueues, DeltaOffset, MatchOffset};
use range::{Probabilities, RangeDecoder};
#[cfg(test)]
use tables::{EXTRA_LENGTH_BITS, EXTRA_OFFSET_BITS, LENGTH_SLOT_BASE, OFFSET_SLOT_BASE};

// ---------------------------------------------------------------------------
// Constants (lzms_constants.h)
// ---------------------------------------------------------------------------

/// Largest uncompressed block size accepted (1 GiB), as in wimlib.
pub const MAX_BUFFER_SIZE: usize = 1 << 30;

const NUM_LITERAL_SYMS: usize = 256;
const NUM_LENGTH_SYMS: usize = 54;
const NUM_DELTA_POWER_SYMS: usize = 8;
const MAX_NUM_OFFSET_SYMS: usize = 799;
const MAX_NUM_SYMS: usize = 799;

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

/// Decompression failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The compressed buffer has odd length or is shorter than 4 bytes.
    InvalidInputLength,
    /// The requested output size exceeds [`MAX_BUFFER_SIZE`].
    OutputTooLarge,
    /// The compressed data is invalid (a match points before the start of the
    /// output, runs past its end, or a delta offset overflows).
    Corrupt,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Error::InvalidInputLength => "LZMS input must be an even number of bytes, at least 4",
            Error::OutputTooLarge => "LZMS output size exceeds 1 GiB",
            Error::Corrupt => "LZMS data is corrupt",
        })
    }
}

impl std::error::Error for Error {}

// ---------------------------------------------------------------------------
// Shared helpers (lzms_common.c)
// ---------------------------------------------------------------------------

/// Number of offset slots (= size of the LZ and delta offset alphabets) for a
/// block with the given uncompressed size.
pub(crate) fn num_offset_slots(uncompressed_size: usize) -> usize {
    if uncompressed_size < 2 {
        return 0;
    }
    1 + OFFSET_SLOTS.slot((uncompressed_size - 1) as u32)
}

// ---------------------------------------------------------------------------
// Decompressor
// ---------------------------------------------------------------------------

/// Reusable LZMS decompressor. Holds ~300 KiB of tables; reuse it across
/// blocks to avoid reallocating.
pub struct Decompressor {
    literal: AdaptiveHuffman,
    lz_offset: AdaptiveHuffman,
    length: AdaptiveHuffman,
    delta_offset: AdaptiveHuffman,
    delta_power: AdaptiveHuffman,
    last_target_usages: Box<[i32; 65536]>,
}

impl Default for Decompressor {
    fn default() -> Self {
        Self::new()
    }
}

impl Decompressor {
    pub fn new() -> Self {
        Self {
            literal: AdaptiveHuffman::new(LITERAL_CODE),
            lz_offset: AdaptiveHuffman::new(OFFSET_CODE),
            length: AdaptiveHuffman::new(LENGTH_CODE),
            delta_offset: AdaptiveHuffman::new(OFFSET_CODE),
            delta_power: AdaptiveHuffman::new(DELTA_POWER_CODE),
            last_target_usages: vec![0i32; 65536]
                .into_boxed_slice()
                .try_into()
                .expect("65536 entries"),
        }
    }

    /// Decompress one raw LZMS block. `output.len()` must be exactly the
    /// original uncompressed size.
    pub fn decompress(&mut self, input: &[u8], output: &mut [u8]) -> Result<(), Error> {
        // LZMS data is a sequence of 16-bit units, and the range decoder needs
        // at least 32 bits to start.
        if input.len() & 1 != 0 || input.len() < 4 {
            return Err(Error::InvalidInputLength);
        }
        if output.len() > MAX_BUFFER_SIZE {
            return Err(Error::OutputTooLarge);
        }

        let out_len = output.len();
        let mut rd = RangeDecoder::new(input);
        let mut is = InputBitstream::new(input);

        let mut probs = Probabilities::new();
        let n_off = num_offset_slots(out_len);
        self.literal.init(NUM_LITERAL_SYMS);
        self.lz_offset.init(n_off);
        self.length.init(NUM_LENGTH_SYMS);
        self.delta_offset.init(n_off);
        self.delta_power.init(NUM_DELTA_POWER_SYMS);

        let mut queues = DecoderQueues::new();
        let mut pos = 0;
        while pos < out_len {
            if rd.decode_bit(&mut probs.main) == 0 {
                output[pos] = self.literal.decode(&mut is) as u8;
                pos += 1;
                queues.literal();
                continue;
            }

            let offset = if rd.decode_bit(&mut probs.match_) == 0 {
                let source = rd.decode_source(&mut probs.lz, &mut probs.lz_rep, || {
                    self.lz_offset.decode_slot(&mut is, &OFFSET_SLOTS)
                });
                MatchOffset::Lz(queues.lz(source))
            } else {
                let source = rd.decode_source(&mut probs.delta, &mut probs.delta_rep, || {
                    DeltaOffset {
                        // Power precedes the raw offset.
                        power: self.delta_power.decode(&mut is) as u32,
                        raw: self.delta_offset.decode_slot(&mut is, &OFFSET_SLOTS),
                    }
                });
                MatchOffset::Delta(queues.delta(source))
            };
            let length = self.length.decode_slot(&mut is, &LENGTH_SLOTS) as usize;
            pos = offset.copy(output, pos, length)?;
        }

        x86::x86_filter(output, &mut self.last_target_usages, true);
        Ok(())
    }
}

/// Decompress one raw LZMS block into `output`, whose length must be exactly
/// the uncompressed size.
pub fn decompress(input: &[u8], output: &mut [u8]) -> Result<(), Error> {
    Decompressor::new().decompress(input, output)
}

/// Decompress one raw LZMS block of known uncompressed size into a new `Vec`.
pub fn decompress_to_vec(input: &[u8], uncompressed_size: usize) -> Result<Vec<u8>, Error> {
    if uncompressed_size > MAX_BUFFER_SIZE {
        return Err(Error::OutputTooLarge);
    }
    let mut out = vec![0u8; uncompressed_size];
    decompress(input, &mut out)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_tables_are_consistent() {
        for i in 0..MAX_NUM_OFFSET_SYMS {
            assert_eq!(
                OFFSET_SLOT_BASE[i + 1] - OFFSET_SLOT_BASE[i],
                1 << EXTRA_OFFSET_BITS[i]
            );
        }
        for i in 0..NUM_LENGTH_SYMS {
            assert_eq!(
                LENGTH_SLOT_BASE[i + 1] - LENGTH_SLOT_BASE[i],
                1 << EXTRA_LENGTH_BITS[i]
            );
        }
        assert_eq!(OFFSET_SLOT_BASE[MAX_NUM_OFFSET_SYMS], 1_180_427_428 + 1);
        assert_eq!(LENGTH_SLOT_BASE[NUM_LENGTH_SYMS], 1_073_809_578 + 1);
    }

    #[test]
    fn rejects_bad_lengths() {
        let mut out = [0u8; 4];
        assert_eq!(
            decompress(&[0; 3], &mut out),
            Err(Error::InvalidInputLength)
        );
        assert_eq!(
            decompress(&[0; 2], &mut out),
            Err(Error::InvalidInputLength)
        );
    }

    #[test]
    fn delta_copy_checks_overflow_and_preserves_overlapping_recurrence() {
        let mut output = [1, 3, 0, 0, 0, 0];
        let valid = DeltaOffset { power: 0, raw: 1 };
        assert_eq!(valid.copy_match(&mut output, 2, 4), Ok(6));
        assert_eq!(output, [1, 3, 5, 7, 9, 11]);

        for (offset, pos, length) in [
            (
                DeltaOffset {
                    power: 1,
                    raw: u32::MAX,
                },
                2,
                1,
            ),
            (
                DeltaOffset {
                    power: 0,
                    raw: u32::MAX,
                },
                2,
                1,
            ),
            (DeltaOffset { power: 0, raw: 2 }, 2, 1),
            (valid, 2, 5),
        ] {
            assert_eq!(
                offset.copy_match(&mut output, pos, length),
                Err(Error::Corrupt)
            );
            assert_eq!(output, [1, 3, 5, 7, 9, 11]);
        }
        assert_eq!(
            decompress_to_vec(&[], MAX_BUFFER_SIZE + 1),
            Err(Error::OutputTooLarge),
        );
    }

    #[test]
    fn default_decoder_and_public_errors() {
        let data = b"reusable LZMS default decoder";
        let compressed = test_encoder::compress(data, &test_encoder::Options::default());
        let mut decoder = Decompressor::default();
        let mut output = vec![0; data.len()];
        decoder.decompress(&compressed, &mut output).unwrap();
        assert_eq!(&output, data);

        let invalid = decoder.decompress(&[0; 3], &mut output).unwrap_err();
        let oversized = decompress_to_vec(&[], MAX_BUFFER_SIZE + 1).unwrap_err();
        let corrupt = decoder.decompress(&[0xff; 4], &mut output).unwrap_err();
        for (error, expected, message) in [
            (
                invalid,
                Error::InvalidInputLength,
                "LZMS input must be an even number of bytes, at least 4",
            ),
            (
                oversized,
                Error::OutputTooLarge,
                "LZMS output size exceeds 1 GiB",
            ),
            (corrupt, Error::Corrupt, "LZMS data is corrupt"),
        ] {
            assert_eq!(error, expected);
            assert_eq!(error.to_string(), message);
        }
    }

    #[test]
    fn num_offset_slots_small() {
        assert_eq!(num_offset_slots(0), 0);
        assert_eq!(num_offset_slots(1), 0);
        assert_eq!(num_offset_slots(2), 1);
        assert_eq!(num_offset_slots(9), 8);
        assert_eq!(num_offset_slots(10), 9);
    }
}
