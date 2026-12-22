//! Canonical Huffman codes, and the bit reader of LZX.
//!
//! LZX reads its bits from 16-bit little-endian words, the high bit first.
//! A code is canonical: the lengths alone give each code, shorter codes come
//! first, and codes of the same length go in the order of their symbols.

/// The longest code that LZX uses.
pub const MAX_LEN: usize = 16;

/// The bits of a short code that the first table looks up at once.
const FAST_BITS: u32 = 10;

/// Length statistics and the canonical order of all coded symbols. Empty
/// lengths are excluded; the caller chooses whether unused prefix space is
/// permitted and provides storage for exactly the used symbols.
#[derive(Debug)]
pub(crate) struct CanonicalLayout {
    pub(crate) counts: [u32; MAX_LEN + 1],
    pub(crate) used: usize,
    pub(crate) remaining: u32,
    first: [u32; MAX_LEN + 1],
    start: [u32; MAX_LEN + 1],
}

fn coded_symbols(lengths: &[u8]) -> impl Iterator<Item = (usize, usize)> + '_ {
    lengths
        .iter()
        .map(|&length| length as usize)
        .enumerate()
        .filter(|&(_, length)| length != 0)
}

pub(crate) fn canonical_layout(lengths: &[u8], max_len: usize) -> Result<CanonicalLayout, String> {
    if lengths.len() > usize::from(u16::MAX) + 1 {
        return Err("a code has more than 65536 symbols".to_string());
    }
    let mut counts = [0u32; MAX_LEN + 1];
    let slots = counts
        .get_mut(..=max_len)
        .ok_or("unsupported maximum Huffman code length")?;
    for (_, length) in coded_symbols(lengths) {
        *slots
            .get_mut(length)
            .ok_or_else(|| format!("a code of {length} bits, longer than {max_len}"))? += 1;
    }
    let mut first = [0; MAX_LEN + 1];
    let mut start = [0; MAX_LEN + 1];
    let (mut code, mut used) = (0, 0);
    for length in 1..=max_len {
        code = (code + counts[length - 1]) << 1;
        if code + counts[length] > 1u32 << length {
            return Err("the lengths of a code give more codes than fit".to_string());
        }
        first[length] = code;
        start[length] = used;
        used += counts[length];
    }
    Ok(CanonicalLayout {
        counts,
        used: used as usize,
        remaining: (1u32 << max_len) - first[max_len] - counts[max_len],
        first,
        start,
    })
}

impl CanonicalLayout {
    pub(crate) fn sort_symbols(&self, lengths: &[u8], sorted: &mut [u16]) {
        debug_assert_eq!(sorted.len(), self.used);
        let mut next = self.start;
        for (symbol, length) in coded_symbols(lengths) {
            sorted[next[length] as usize] = symbol as u16;
            next[length] += 1;
        }
    }

    /// Fill a direct prefix table from the checked canonical code ranges.
    /// Longer codewords remain for the caller's fallback lookup.
    pub(crate) fn fill_root<T: Copy>(
        &self,
        table: &mut [T],
        symbols: &[u16],
        encode: impl Fn(u32, u32) -> T,
    ) {
        debug_assert!(table.len().is_power_of_two());
        let root_bits = table.len().trailing_zeros() as usize;
        for len in 1..=root_bits {
            let copies = 1usize << (root_bits - len);
            let count = self.counts[len] as usize;
            let symbol = self.start[len] as usize;
            let pos = self.first[len] as usize * copies;
            // Equal-length codewords occupy contiguous runs of prefix entries.
            for (entries, &symbol) in table[pos..pos + count * copies]
                .chunks_exact_mut(copies)
                .zip(&symbols[symbol..symbol + count])
            {
                entries.fill(encode(u32::from(symbol), len as u32));
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn write_codewords(&self, lengths: &[u8], words: &mut [u32]) {
        let mut next = self.first;
        for (&length, word) in lengths.iter().zip(words) {
            let code = &mut next[length as usize];
            *word = *code;
            *code += 1;
        }
    }
}

/// Bits read from 16-bit little-endian words, the high bit first.
pub struct Bits<'a> {
    data: &'a [u8],
    /// The byte of the next word.
    pos: usize,
    /// The bits not yet read, at the top of the word.
    buf: u32,
    left: u32,
}

impl<'a> Bits<'a> {
    pub fn new(data: &'a [u8]) -> Bits<'a> {
        Bits {
            data,
            pos: 0,
            buf: 0,
            left: 0,
        }
    }

    /// XPRESS holds two words ahead before decoding a symbol.
    pub(crate) fn prefetched(data: &'a [u8], pos: usize) -> Self {
        let mut bits = Self::new(data);
        bits.pos = pos;
        bits.ensure(32);
        bits
    }

    /// Hold at least `n` bits. Past the end of the data words read as zero.
    /// The initial XPRESS prefetch of 32 bits starts from an empty buffer.
    #[inline]
    fn ensure(&mut self, n: u32) {
        while self.left < n {
            let word = self
                .data
                .get(self.pos..)
                .and_then(|tail| tail.first_chunk())
                .map_or(0, |bytes| u16::from_le_bytes(*bytes) as u32);
            self.pos += 2;
            self.buf |= word << (16 - self.left);
            self.left += 16;
        }
    }

    /// XPRESS eagerly refills after each code or offset, before reading
    /// any interleaved extended match length from the underlying bytes.
    #[inline]
    pub(crate) fn prefetch(&mut self) {
        self.ensure(16);
    }

    #[inline]
    pub(crate) fn position(&self) -> usize {
        self.pos
    }

    /// The next 16 bits, and no bit is read.
    #[inline]
    pub fn peek16(&mut self) -> u32 {
        self.ensure(16);
        self.buf >> 16
    }

    #[inline]
    pub fn consume(&mut self, n: u32) {
        debug_assert!(n <= self.left);
        self.buf = self.buf.checked_shl(n).unwrap_or(0);
        self.left -= n;
    }

    /// Read `n` bits, `n` at most 32.
    #[inline]
    pub fn read(&mut self, n: u32) -> u32 {
        if n > 16 {
            let high = self.read(n - 16);
            return (high << 16) | self.read(16);
        }
        self.ensure(n);
        let value = self.buf.checked_shr(32 - n).unwrap_or(0);
        self.consume(n);
        value
    }

    /// Go to the next word, as an uncompressed block of LZX needs. The place
    /// counts the bits that were read, and not the bits that the reader holds
    /// ahead. A place that is on a word already skips a whole word.
    pub fn align(&mut self) {
        let part = self.left % 16;
        let skip = if part == 0 { 16 } else { part };
        if self.left >= skip {
            self.left -= skip;
        } else {
            // The reader holds no bit, so the word to skip is the next one.
            self.pos += 2;
        }
        // The whole words that the reader holds ahead are not read yet.
        self.pos -= (self.left / 16) as usize * 2;
        self.buf = 0;
        self.left = 0;
    }

    /// Bytes after the buffered words. LZX aligns first for raw blocks;
    /// XPRESS leaves its buffered words intact for interleaved lengths.
    pub fn take_bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        let bytes = self.data.get(self.pos..self.pos.checked_add(n)?)?;
        self.pos += n;
        Some(bytes)
    }

    /// The reader read words past the end of the data.
    pub fn overrun(&self) -> bool {
        self.pos > self.data.len() + 4
    }
}

/// A Huffman code, from the length of the code of each symbol.
#[derive(Debug)]
pub struct Huffman {
    /// For each value of the first `FAST_BITS` bits: the symbol and its
    /// length, or 0 for a longer code.
    fast: Vec<u32>,
    layout: CanonicalLayout,
    sorted: Vec<u16>,
}

impl Huffman {
    /// The code for these lengths. A length of 0 means that the symbol has
    /// no code. Too many short codes is an error. Too few is allowed, and a
    /// code that is not given fails when it is read.
    pub fn new(lengths: &[u8]) -> Result<Huffman, String> {
        let layout = canonical_layout(lengths, MAX_LEN)?;
        let mut sorted = vec![0; layout.used];
        layout.sort_symbols(lengths, &mut sorted);
        let mut fast = vec![0; 1 << FAST_BITS];
        layout.fill_root(&mut fast, &sorted, |symbol, len| (symbol << 5) | len);
        Ok(Huffman {
            fast,
            layout,
            sorted,
        })
    }

    /// Read one symbol of LZX.
    #[inline]
    pub fn decode(&self, bits: &mut Bits) -> Result<u32, String> {
        let (symbol, len) = self.lookup(bits.peek16())?;
        bits.consume(len);
        Ok(symbol)
    }

    /// The symbol whose code starts the 16 bits of `peek`, the first bit at
    /// the top, and the length of its code.
    #[inline]
    pub fn lookup(&self, peek: u32) -> Result<(u32, u32), String> {
        let entry = self.fast[(peek >> (16 - FAST_BITS)) as usize];
        if entry != 0 {
            return Ok((entry >> 5, entry & 31));
        }
        for len in FAST_BITS as usize + 1..=MAX_LEN {
            let code = peek >> (16 - len);
            let index = code.wrapping_sub(self.layout.first[len]);
            if index < self.layout.counts[len] {
                let symbol = self.sorted[(self.layout.start[len] + index) as usize] as u32;
                return Ok((symbol, len as u32));
            }
        }
        Err("the data holds a code that the Huffman table does not give".to_string())
    }
}

/// Bits, the high bit first, packed into 16-bit little-endian words.
#[cfg(test)]
pub(crate) fn pack_test_bits(bits: &str) -> Vec<u8> {
    let bits: Vec<u8> = bits
        .bytes()
        .filter(|b| *b != b' ')
        .map(|b| b - b'0')
        .collect();
    let mut out = Vec::new();
    for word in bits.chunks(16) {
        let mut w = 0u16;
        for (i, b) in word.iter().enumerate() {
            w |= (*b as u16) << (15 - i);
        }
        out.extend_from_slice(&w.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bits_come_from_words_high_bit_first() {
        let data = [0x34, 0x12, 0x78, 0x56];
        let mut b = Bits::new(&data);
        assert_eq!(b.read(4), 0x1);
        assert_eq!(b.read(8), 0x23);
        assert_eq!(b.read(8), 0x45);
        assert_eq!(b.read(12), 0x678);
        assert!(!b.overrun());
        let mut b = Bits::new(&data);
        assert_eq!(b.read(17), 0x1234 << 1);
        assert_eq!(b.read(15), 0x5678 & 0x7FFF);
    }

    #[test]
    fn align_skips_to_the_next_word_and_a_whole_word_when_aligned() {
        let data = [0xFF, 0xFF, 1, 2, 3, 4];
        let mut b = Bits::new(&data);
        b.read(3);
        b.align();
        assert_eq!(b.take_bytes(2), Some(&[1u8, 2][..]));
        let mut b = Bits::new(&data);
        b.align();
        assert_eq!(b.take_bytes(4), Some(&[1u8, 2, 3, 4][..]));
        assert_eq!(b.take_bytes(1), None);
        // 16 bits read are on a word, so the next word is skipped.
        let mut b = Bits::new(&data);
        b.read(16);
        b.align();
        assert_eq!(b.take_bytes(2), Some(&[3u8, 4][..]));
    }

    #[test]
    fn align_does_not_skip_a_word_that_the_reader_holds_ahead() {
        let data = [0xFF, 0xFF, 1, 2, 3, 4];
        let mut b = Bits::new(&data);
        b.read(3);
        // The peek loads the second word, and reads no bit of it.
        b.peek16();
        b.read(10);
        b.align();
        assert_eq!(b.take_bytes(2), Some(&[1u8, 2][..]));
    }

    #[test]
    fn a_canonical_code_decodes_its_symbols() {
        // Lengths 2, 1, 3, 3 give the codes 10, 0, 110 and 111.
        let h = Huffman::new(&[2, 1, 3, 3]).unwrap();
        let data = pack_test_bits("0 10 110 111 0 111");
        let mut b = Bits::new(&data);
        let got: Vec<u32> = (0..6).map(|_| h.decode(&mut b).unwrap()).collect();
        assert_eq!(got, [1, 0, 2, 3, 1, 3]);
    }

    #[test]
    fn a_long_code_decodes_past_the_fast_table() {
        // Symbol i has length i + 1, and the last two share 16.
        let mut lengths: Vec<u8> = (1..=16).collect();
        lengths.push(16);
        let h = Huffman::new(&lengths).unwrap();
        let ones = |n: usize| "1".repeat(n);
        let data = pack_test_bits(&format!("{}0 {}1 {}0", ones(12), ones(15), ones(15)));
        let mut b = Bits::new(&data);
        assert_eq!(h.decode(&mut b).unwrap(), 12);
        assert_eq!(h.decode(&mut b).unwrap(), 16);
        assert_eq!(h.decode(&mut b).unwrap(), 15);
    }

    #[test]
    fn too_many_codes_are_refused_and_a_missing_code_fails() {
        assert!(Huffman::new(&[1, 1, 1]).unwrap_err().contains("more codes"));
        assert!(Huffman::new(&[1, 2, 2, 3])
            .unwrap_err()
            .contains("more codes"));
        assert!(Huffman::new(&[17]).unwrap_err().contains("longer than"));
        let h = Huffman::new(&[1, 0]).unwrap();
        let data = pack_test_bits("1");
        assert!(h.decode(&mut Bits::new(&data)).is_err());
    }

    #[test]
    fn shared_root_preserves_unused_prefixes_and_complete_wide_codes() {
        let lengths = [1, 3, 3, 3, 3];
        let layout = canonical_layout(&lengths, 3).unwrap();
        let mut sorted = [0; 5];
        layout.sort_symbols(&lengths, &mut sorted);
        let mut root = [0; 4];
        layout.fill_root(&mut root, &sorted, |symbol, len| (symbol << 5) | len);
        assert_eq!((layout.start[3], layout.first[3]), (1, 4));
        assert_eq!(root, [1, 1, 0, 0]);

        let mut wide = [0; 16];
        layout.fill_root(&mut wide, &sorted, |symbol, len| (symbol << 5) | len);
        assert_eq!((layout.used, layout.remaining), (5, 0));
        assert_eq!(
            wide,
            [1, 1, 1, 1, 1, 1, 1, 1, 35, 35, 67, 67, 99, 99, 131, 131]
        );
    }

    #[test]
    fn canonical_layout_reports_unused_space_and_symbol_order() {
        let lengths = [0, 2, 1, 2, 0];
        let layout = canonical_layout(&lengths, 2).unwrap();
        assert_eq!(layout.used, 3);
        assert_eq!(layout.remaining, 0);
        assert_eq!(&layout.counts[..3], &[0, 1, 2]);
        let mut sorted = [0; 3];
        layout.sort_symbols(&lengths, &mut sorted);
        assert_eq!(sorted, [2, 1, 3]);
        let mut words = [0; 5];
        layout.write_codewords(&lengths, &mut words);
        assert_eq!(words, [0, 2, 0, 3, 1]);
        let incomplete = canonical_layout(&[0, 2, 0], 2).unwrap();
        assert_eq!((incomplete.used, incomplete.remaining), (1, 3));
        assert!(canonical_layout(&[3], 2)
            .unwrap_err()
            .contains("longer than 2"));
        assert!(canonical_layout(&[], MAX_LEN + 1).is_err());
        assert!(Huffman::new(&vec![0; 65537])
            .unwrap_err()
            .contains("more than 65536"));
    }
}
