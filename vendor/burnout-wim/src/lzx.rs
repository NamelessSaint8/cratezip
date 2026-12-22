//! LZX, as a WIM file uses it.
//!
//! Each chunk of a resource is compressed alone, so each call here starts
//! with empty code lengths and the three recent offsets at 1. After the
//! chunk is decoded, the translation of x86 CALL targets is undone, with the
//! file size fixed at 12,000,000 as the WIM format fixes it.
//!
//! The description of the format is public: Microsoft documents LZX in
//! "LZX DELTA Compression and Decompression" and in the Cabinet SDK. This
//! code is new, and follows those descriptions.

use crate::{
    huffman::{Bits, Huffman},
    lz77::copy_match,
};

const MIN_MATCH: usize = 2;
const NUM_CHARS: usize = 256;
const LEN_SYMBOLS: usize = 249;
const PRETREE_SYMBOLS: usize = 20;
const ALIGNED_SYMBOLS: usize = 8;
const MAX_OFFSET_SLOTS: usize = 50;
const DEFAULT_BLOCK: usize = 32768;
/// The file size that the WIM format gives the translation of CALL targets.
const E8_FILE_SIZE: i32 = 12_000_000;

const VERBATIM: u32 = 1;
const ALIGNED: u32 = 2;
const UNCOMPRESSED: u32 = 3;

/// The count of offset slots for a window of `1 << order` bytes.
fn offset_slots(order: u32) -> Option<usize> {
    [30, 32, 34, 36, 38, 42, 50]
        .get(order.checked_sub(15)? as usize)
        .copied()
}

/// The extra bits and first offset of each slot are fixed by the format.
const OFFSET_SLOTS: [(u32, u32); MAX_OFFSET_SLOTS] = {
    let mut slots = [(0, 0); MAX_OFFSET_SLOTS];
    let mut offset = 0;
    let mut i = 0usize;
    while i < MAX_OFFSET_SLOTS {
        let bits = i.saturating_sub(2) as u32 / 2;
        let bits = if bits > 17 { 17 } else { bits };
        slots[i] = (bits, offset);
        offset += 1 << bits;
        i += 1;
    }
    slots
};

/// The window order for chunks of `chunk_bytes`: the smallest power of two
/// that holds a chunk, and at least 2^15.
pub fn window_order(chunk_bytes: u32) -> Option<u32> {
    let order = chunk_bytes
        .max(1)
        .checked_next_power_of_two()?
        .trailing_zeros()
        .max(15);
    offset_slots(order).map(|_| order)
}

/// Decompress one chunk into `out`, which has the size of the chunk before
/// compression.
pub fn decompress(input: &[u8], out: &mut [u8], order: u32) -> Result<(), String> {
    let slots = offset_slots(order).ok_or_else(|| format!("an LZX window of 2^{order} bytes"))?;
    let mut decoder = Decoder {
        bits: Bits::new(input),
        order,
        main_symbols: NUM_CHARS + 8 * slots,
        main_lens: [0; NUM_CHARS + 8 * MAX_OFFSET_SLOTS],
        len_lens: [0; LEN_SYMBOLS],
        recent: [1; 3],
    };
    let mut pos = 0;
    while pos < out.len() {
        pos = decoder.block(out, pos)?;
    }
    undo_e8(out);
    Ok(())
}

/// Lengths and recent offsets persist between blocks of one LZX chunk.
struct Decoder<'a> {
    bits: Bits<'a>,
    order: u32,
    main_symbols: usize,
    main_lens: [u8; NUM_CHARS + 8 * MAX_OFFSET_SLOTS],
    len_lens: [u8; LEN_SYMBOLS],
    recent: [usize; 3],
}

struct BlockCodes {
    main: Huffman,
    lengths: Huffman,
    aligned: Option<Huffman>,
}

impl Decoder<'_> {
    fn block(&mut self, out: &mut [u8], pos: usize) -> Result<usize, String> {
        let kind = self.bits.read(3);
        let size = if self.bits.read(1) == 1 {
            DEFAULT_BLOCK
        } else {
            self.bits.read(if self.order >= 16 { 24 } else { 16 }) as usize
        };
        if size == 0 {
            return Err("an LZX block of 0 bytes".to_string());
        }
        let end = pos + size.min(out.len() - pos);
        match kind {
            VERBATIM | ALIGNED => self.compressed(&mut out[..end], pos, kind == ALIGNED)?,
            UNCOMPRESSED => self.uncompressed(&mut out[pos..end])?,
            other => return Err(format!("an LZX block of type {other}")),
        }
        if self.bits.overrun() {
            return Err("the LZX data ends before the chunk does".to_string());
        }
        Ok(end)
    }

    fn codes(&mut self, aligned: bool) -> Result<BlockCodes, String> {
        let aligned = if aligned {
            let lens: [u8; ALIGNED_SYMBOLS] = std::array::from_fn(|_| self.bits.read(3) as u8);
            Some(Huffman::new(&lens)?)
        } else {
            None
        };
        read_lengths(&mut self.bits, &mut self.main_lens[..NUM_CHARS])?;
        read_lengths(
            &mut self.bits,
            &mut self.main_lens[NUM_CHARS..self.main_symbols],
        )?;
        let main = Huffman::new(&self.main_lens[..self.main_symbols])?;
        read_lengths(&mut self.bits, &mut self.len_lens)?;
        Ok(BlockCodes {
            main,
            lengths: Huffman::new(&self.len_lens)?,
            aligned,
        })
    }

    fn compressed(&mut self, out: &mut [u8], mut pos: usize, aligned: bool) -> Result<(), String> {
        let codes = self.codes(aligned)?;
        while pos < out.len() {
            let symbol = codes.main.decode(&mut self.bits)? as usize;
            if symbol < NUM_CHARS {
                out[pos] = symbol as u8;
                pos += 1;
                continue;
            }
            let symbol = symbol - NUM_CHARS;
            let header = symbol & 7;
            let mut length = header + MIN_MATCH;
            if header == 7 {
                length += codes.lengths.decode(&mut self.bits)? as usize;
            }
            let offset = self.match_offset(symbol >> 3, codes.aligned.as_ref())?;
            pos = copy_match(out, pos, offset, length)
                .map_err(|error| error.describe("LZX", "its block"))?;
        }
        Ok(())
    }

    fn match_offset(&mut self, slot: usize, aligned: Option<&Huffman>) -> Result<usize, String> {
        if slot < 3 {
            self.recent.swap(0, slot);
            return Ok(self.recent[0]);
        }
        let (extra, base) = OFFSET_SLOTS[slot];
        let suffix = match aligned.filter(|_| extra >= 3) {
            Some(tree) => (self.bits.read(extra - 3) << 3) + tree.decode(&mut self.bits)?,
            None => self.bits.read(extra),
        };
        let offset = (base + suffix) as usize - 2;
        self.recent = [offset, self.recent[0], self.recent[1]];
        Ok(offset)
    }

    fn uncompressed(&mut self, out: &mut [u8]) -> Result<(), String> {
        self.bits.align();
        let header = self
            .bits
            .take_bytes(12)
            .ok_or("an uncompressed LZX block ends in its header")?;
        for (recent, bytes) in self.recent.iter_mut().zip(header.chunks_exact(4)) {
            let value = u32::from_le_bytes(bytes.try_into().unwrap());
            if value == 0 {
                return Err("an uncompressed LZX block gives a recent offset of 0".to_string());
            }
            *recent = value as usize;
        }
        let bytes = self
            .bits
            .take_bytes(out.len())
            .ok_or("an uncompressed LZX block ends before its size")?;
        out.copy_from_slice(bytes);
        if out.len() % 2 == 1 {
            // The block keeps the stream on 16-bit words.
            let _ = self.bits.take_bytes(1);
        }
        Ok(())
    }
}

/// Read code lengths through a pretree. Each length is coded as its change
/// from the length that the previous block gave the same symbol.
fn read_lengths(bits: &mut Bits, lens: &mut [u8]) -> Result<(), String> {
    let pre: [u8; PRETREE_SYMBOLS] = std::array::from_fn(|_| bits.read(4) as u8);
    let pretree = Huffman::new(&pre)?;
    let mut i = 0;
    while i < lens.len() {
        let previous = lens[i] as u32;
        let (run, delta) = match pretree.decode(bits)? {
            symbol @ 0..=16 => (1, symbol),
            // These two run codes reset the length to zero.
            17 => (4 + bits.read(4) as usize, previous),
            18 => (20 + bits.read(5) as usize, previous),
            _ => {
                let run = 4 + bits.read(1) as usize;
                let next = pretree.decode(bits)?;
                if next > 17 {
                    return Err(format!("a run of code lengths gives the symbol {next}"));
                }
                (run, next)
            }
        };
        let stop = (i + run).min(lens.len());
        lens[i..stop].fill(((previous + 17 - delta) % 17) as u8);
        i = stop;
    }
    Ok(())
}

/// Undo the translation of the targets of x86 CALL instructions.
fn undo_e8(data: &mut [u8]) {
    let tail = data.len().saturating_sub(10);
    let mut i = 0;
    while i < tail {
        if data[i] != 0xE8 {
            i += 1;
            continue;
        }
        let at = i as i32;
        let target = i32::from_le_bytes(data[i + 1..i + 5].try_into().unwrap());
        let relative = if target >= 0 {
            (target < E8_FILE_SIZE).then(|| target - at)
        } else {
            (target >= -at).then(|| target + E8_FILE_SIZE)
        };
        if let Some(r) = relative {
            data[i + 1..i + 5].copy_from_slice(&r.to_le_bytes());
        }
        i += 5;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::huffman::pack_test_bits;

    #[test]
    fn the_slots_give_their_extra_bits_and_offsets() {
        assert_eq!(
            &OFFSET_SLOTS[..10],
            &[
                (0, 0),
                (0, 1),
                (0, 2),
                (0, 3),
                (1, 4),
                (1, 6),
                (2, 8),
                (2, 12),
                (3, 16),
                (3, 24)
            ]
        );
        assert_eq!(OFFSET_SLOTS[29], (13, 24576));
        assert_eq!(OFFSET_SLOTS[36], (17, 262144));
        assert_eq!(OFFSET_SLOTS[37], (17, 393216));
    }

    #[test]
    fn a_chunk_size_gives_its_window() {
        assert_eq!(window_order(32768), Some(15));
        assert_eq!(window_order(4096), Some(15));
        assert_eq!(window_order(65536), Some(16));
        assert_eq!(window_order(2 * 1024 * 1024), Some(21));
        assert_eq!(window_order(4 * 1024 * 1024), None);
        assert_eq!(window_order(u32::MAX), None);
    }

    #[test]
    fn an_uncompressed_block_copies_its_bytes() {
        // Both block-size widths, then the word boundary, recent offsets,
        // five literal bytes and one pad byte.
        for (order, shift) in [(15, 12), (16, 4)] {
            let header: u32 = (3 << 29) | (5 << shift);
            let mut input = ((header >> 16) as u16).to_le_bytes().to_vec();
            input.extend_from_slice(&(header as u16).to_le_bytes());
            for r in [1u32, 2, 3] {
                input.extend_from_slice(&r.to_le_bytes());
            }
            input.extend_from_slice(b"hello\0");
            let mut out = [0u8; 5];
            decompress(&input, &mut out, order).unwrap();
            assert_eq!(&out, b"hello");
            input[4..8].fill(0);
            assert!(decompress(&input, &mut out, order)
                .unwrap_err()
                .contains("recent offset of 0"));
        }
    }

    fn pretree_lengths(count: usize, changes: &[(usize, u8)]) -> String {
        // Every pretree symbol has a five-bit canonical code. Encode only
        // the length changes needed by a freshly initialized block.
        let mut bits = "0101".repeat(PRETREE_SYMBOLS);
        for index in 0..count {
            let delta = changes
                .iter()
                .find(|&&(symbol, _)| symbol == index)
                .map_or(0, |&(_, delta)| delta);
            bits.push_str(&format!("{delta:05b}"));
        }
        bits
    }

    #[test]
    fn an_aligned_block_matches_the_explicit_offset_suffix() {
        // Slot 8 has base 16 and three aligned bits. Suffix 1 gives offset 15.
        // The main tree has codes 10 ('a'), 11 ('b'), and 0 (match length 2).
        let bits = [
            format!("{ALIGNED:03b}0{:016b}", 17),
            "011".repeat(ALIGNED_SYMBOLS),
            pretree_lengths(NUM_CHARS, &[(b'a' as usize, 15), (b'b' as usize, 15)]),
            pretree_lengths(8 * offset_slots(15).unwrap(), &[(64, 16)]),
            pretree_lengths(LEN_SYMBOLS, &[]),
            format!("10{}0001", "11".repeat(14)),
        ]
        .concat();
        let mut out = [0u8; 17];
        decompress(&pack_test_bits(&bits), &mut out, 15).unwrap();
        assert_eq!(&out, b"abbbbbbbbbbbbbbab");
    }

    #[test]
    fn truncated_compressed_block_and_invalid_lengths_are_refused() {
        let bits = [
            format!("{VERBATIM:03b}0{:016b}", 128),
            pretree_lengths(NUM_CHARS, &[(b'a' as usize, 16)]),
            pretree_lengths(8 * offset_slots(15).unwrap(), &[]),
            pretree_lengths(LEN_SYMBOLS, &[]),
        ]
        .concat();
        assert!(decompress(&pack_test_bits(&bits), &mut [0; 128], 15)
            .unwrap_err()
            .contains("ends before the chunk"));
        assert!(decompress(&[0; 4], &mut [0; 4], 15)
            .unwrap_err()
            .contains("block of 0 bytes"));
        let invalid = pack_test_bits(&format!("{} 10011 0 10010", "0101".repeat(PRETREE_SYMBOLS)));
        assert!(read_lengths(&mut Bits::new(&invalid), &mut [0; 4])
            .unwrap_err()
            .contains("symbol 18"));
    }

    #[test]
    fn a_block_of_an_unknown_type_is_refused() {
        let mut out = [0u8; 4];
        // Type 0, and the bit of the default size.
        let e = decompress(&[0x00, 0x10, 0, 0], &mut out, 15).unwrap_err();
        assert!(e.contains("type 0"), "{e}");
    }

    #[test]
    fn the_translation_of_call_targets_is_undone() {
        let mut data = vec![0u8; 32];
        data[0] = 0xE8;
        data[1..5].copy_from_slice(&105i32.to_le_bytes());
        data[10] = 0xE8;
        data[11..15].copy_from_slice(&(-3i32).to_le_bytes());
        data[20] = 0xE8;
        data[21..25].copy_from_slice(&(E8_FILE_SIZE).to_le_bytes());
        // An E8 in the last 10 bytes stays as it is.
        data[25] = 0xE8;
        data[26..30].copy_from_slice(&7i32.to_le_bytes());
        let mut want = data.clone();
        want[1..5].copy_from_slice(&105i32.to_le_bytes());
        want[11..15].copy_from_slice(&(E8_FILE_SIZE - 3).to_le_bytes());
        undo_e8(&mut data);
        assert_eq!(data, want);

        let mut short = [0xE8, 1, 0, 0, 0, 0, 0, 0, 0, 0];
        undo_e8(&mut short);
        assert_eq!(short[1], 1);
    }
}
