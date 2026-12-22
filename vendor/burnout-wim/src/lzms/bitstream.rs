//! Little-endian 16-bit units that carry Huffman symbols and extra bits
//! backwards from the end of an LZMS block.

/// A zero-padded sequence of little-endian words. The range and Huffman
/// streams each have their own cursor into the same block, at opposite ends.
pub(super) struct Words<'a>(std::slice::ChunksExact<'a, u8>);

impl<'a> Words<'a> {
    pub(super) fn new(input: &'a [u8]) -> Self {
        Self(input.chunks_exact(2))
    }

    pub(super) fn front(&mut self) -> u16 {
        Self::word(self.0.next())
    }

    fn back(&mut self) -> u16 {
        Self::word(self.0.next_back())
    }

    fn word(bytes: Option<&[u8]>) -> u16 {
        bytes.map_or(0, |b| u16::from_le_bytes([b[0], b[1]]))
    }
}

pub(super) struct InputBitstream<'a> {
    /// Buffered bits, left-aligned (next bit is bit 63).
    bitbuf: u64,
    bitsleft: u32,
    words: Words<'a>,
}

impl<'a> InputBitstream<'a> {
    pub(super) fn new(input: &'a [u8]) -> Self {
        Self {
            bitbuf: 0,
            bitsleft: 0,
            words: Words::new(input),
        }
    }

    /// Ensure at least `num_bits` (<= 32) bits are buffered. Once the start of
    /// the input is reached, zero bits are supplied (as in wimlib).
    #[inline]
    pub(super) fn ensure_bits(&mut self, num_bits: u32) {
        if self.bitsleft >= num_bits {
            return;
        }
        while self.bitsleft <= 48 {
            let unit = self.words.back();
            self.bitbuf |= u64::from(unit) << (48 - self.bitsleft);
            self.bitsleft += 16;
        }
    }

    #[inline]
    pub(super) fn peek_bits(&self, num_bits: u32) -> u32 {
        // Two shifts so that num_bits == 0 yields 0 without UB/overflow.
        ((self.bitbuf >> 1) >> (63 - num_bits)) as u32
    }

    #[inline]
    pub(super) fn remove_bits(&mut self, num_bits: u32) {
        self.bitbuf <<= num_bits;
        self.bitsleft -= num_bits;
    }

    #[inline]
    pub(super) fn read_bits(&mut self, num_bits: u32) -> u32 {
        self.ensure_bits(num_bits);
        let bits = self.peek_bits(num_bits);
        self.remove_bits(num_bits);
        bits
    }
}

#[cfg(test)]
pub(super) struct OutputBitstream {
    bitbuf: u64,
    bitcount: u32,
    /// Units in the order written; they are laid out back-to-front.
    units: Vec<u16>,
}

#[cfg(test)]
impl OutputBitstream {
    pub(super) fn new() -> Self {
        Self {
            bitbuf: 0,
            bitcount: 0,
            units: Vec::new(),
        }
    }

    pub(super) fn write_bits(&mut self, bits: u32, num_bits: u32) {
        self.bitcount += num_bits;
        self.bitbuf = (self.bitbuf << num_bits) | u64::from(bits);
        while self.bitcount >= 16 {
            self.bitcount -= 16;
            self.units.push((self.bitbuf >> self.bitcount) as u16);
        }
    }

    pub(super) fn append_to(mut self, out: &mut Vec<u8>) {
        if self.bitcount != 0 {
            self.units
                .push((self.bitbuf << (16 - self.bitcount)) as u16);
        }
        for unit in self.units.iter().rev() {
            out.extend_from_slice(&unit.to_le_bytes());
        }
    }
}
