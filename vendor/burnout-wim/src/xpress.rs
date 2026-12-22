//! XPRESS with Huffman codes, as a WIM file uses it.
//!
//! Microsoft documents the format in [MS-XCA], "LZ77+Huffman". This code is
//! new, and follows the decompression steps of that document, with the same
//! place in the input for each read. That place matters, because the extra
//! bytes of a long match come from the input between the words of bits.

use crate::{
    huffman::{Bits, Huffman},
    lz77::copy_match,
};

const SYMBOLS: usize = 512;
const TABLE_BYTES: usize = SYMBOLS / 2;
const BLOCK: usize = 65536;
const MIN_MATCH: usize = 3;

fn length_bytes<const N: usize>(bits: &mut Bits) -> Result<[u8; N], String> {
    let bytes = bits
        .take_bytes(N)
        .ok_or("the XPRESS data ends in the length of a match")?;
    Ok(bytes.try_into().unwrap())
}

fn match_length(bits: &mut Bits, length: u32) -> Result<usize, String> {
    if length != 15 {
        return Ok(length as usize + MIN_MATCH);
    }
    let [length] = length_bytes(bits)?;
    if length != 255 {
        return Ok(length as usize + 15 + MIN_MATCH);
    }
    let length = u16::from_le_bytes(length_bytes(bits)?) as usize;
    if length < 15 {
        return Err("an XPRESS match gives a length below 15".to_string());
    }
    Ok(length + MIN_MATCH)
}

/// Decompress one chunk into `out`, which has the size of the chunk before
/// compression.
pub fn decompress(input: &[u8], out: &mut [u8]) -> Result<(), String> {
    let mut pos = 0usize;
    let mut at = 0usize;
    while pos < out.len() {
        (pos, at) = decode_block(input, out, pos, at)?;
    }
    Ok(())
}

fn decode_block(
    input: &[u8],
    out: &mut [u8],
    mut pos: usize,
    at: usize,
) -> Result<(usize, usize), String> {
    let table = input
        .get(at..at + TABLE_BYTES)
        .ok_or("the XPRESS data ends in its table of code lengths")?;
    let mut lens = [0u8; SYMBOLS];
    for (pair, &byte) in lens.chunks_exact_mut(2).zip(table) {
        pair.copy_from_slice(&[byte & 0x0F, byte >> 4]);
    }
    let code = Huffman::new(&lens)?;
    let mut bits = Bits::prefetched(input, at + TABLE_BYTES);
    let end = (pos + BLOCK).min(out.len());
    while pos < end {
        let symbol = code.decode(&mut bits)?;
        bits.prefetch();
        if symbol < 256 {
            out[pos] = symbol as u8;
            pos += 1;
            continue;
        }
        let symbol = symbol - 256;
        let length = match_length(&mut bits, symbol & 15)?;
        let count = symbol >> 4;
        let offset = ((1 << count) + bits.read(count)) as usize;
        bits.prefetch();
        // XPRESS permits a match to cross its Huffman block boundary.
        pos = copy_match(out, pos, offset, length)
            .map_err(|error| error.describe("XPRESS", "the chunk"))?;
    }
    if bits.overrun() {
        return Err("the XPRESS data ends before the chunk does".to_string());
    }
    Ok((pos, bits.position()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literals_come_through() {
        // Each of the 256 literals has a code of 8 bits, and the rest none.
        // The code of a byte is the byte itself.
        let mut input = vec![0x88u8; 128];
        input.extend_from_slice(&[0; 128]);
        input.extend_from_slice(&[b'i', b'h', 0, b'!']);
        let mut out = [0u8; 3];
        decompress(&input, &mut out).unwrap();
        assert_eq!(&out, b"hi!");
    }

    #[test]
    fn a_short_table_is_refused() {
        let mut out = [0u8; 3];
        let e = decompress(&[0x88; 100], &mut out).unwrap_err();
        assert!(e.contains("table of code lengths"), "{e}");
    }

    fn match_input(symbol: usize, word: u16, extra: &[u8]) -> Vec<u8> {
        // Two canonical one-bit codes: literal 'a' (0), match (1).
        let mut input = vec![0; TABLE_BYTES];
        input[b'a' as usize / 2] = 0x10;
        input[symbol / 2] = 1 << (4 * (symbol % 2));
        input.extend_from_slice(&word.to_le_bytes());
        input.extend_from_slice(&[0; 2]);
        input.extend_from_slice(extra);
        input
    }

    #[test]
    fn escaped_lengths_retain_interleaved_bytes_and_overlap() {
        for (extra, count) in [
            (&[2u8][..], 21),
            (&[255, 17, 0][..], 21),
            (&[255, 255, 255][..], 65539),
        ] {
            let input = match_input(271, 0x4000, extra);
            let mut out = vec![0; count];
            decompress(&input, &mut out).unwrap();
            assert_eq!(out, vec![b'a'; count]);
        }
    }

    #[test]
    fn offset_suffix_bits_follow_the_match_code() {
        // Match 272 is code 0; literals 'a' and 'b' are codes 10 and 11.
        let mut input = vec![0; TABLE_BYTES];
        input[b'a' as usize / 2] = 0x20;
        input[b'b' as usize / 2] = 2;
        input[272 / 2] = 1;
        // 10 11 0 0: two literals, a match of length 3, offset 2.
        input.extend_from_slice(&[0, 0xB0, 0, 0]);
        let mut out = [0; 5];
        decompress(&input, &mut out).unwrap();
        assert_eq!(&out, b"ababa");
    }

    #[test]
    fn invalid_matches_and_missing_escape_bytes_are_refused() {
        for (input, expected) in [
            (match_input(256, 0x8000, &[]), "reaches 1 bytes back"),
            (match_input(256, 0x4000, &[]), "past the end of the chunk"),
            (match_input(271, 0x4000, &[]), "ends in the length"),
            (match_input(271, 0x4000, &[255, 14, 0]), "length below 15"),
        ] {
            let error = decompress(&input, &mut [0; 3]).unwrap_err();
            assert!(error.contains(expected), "{error}");
        }
        let truncated = match_input(256, 0, &[]);
        assert!(decompress(&truncated, &mut [0; 100])
            .unwrap_err()
            .contains("ends before the chunk"));
    }
}
