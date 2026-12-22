//! Adaptive canonical Huffman alphabets and their slot-coded integer values.
//! Both coding directions rebuild from current frequencies, then halve them
//! to favour recent symbols, while using their respective lookup tables.

use super::bitstream::InputBitstream;
#[cfg(test)]
use super::bitstream::OutputBitstream;
#[cfg(test)]
use super::huffman::make_codewords;
use super::huffman::{
    make_codeword_lengths, make_decode_table, DECODE_TABLE_LENGTH_MASK, DECODE_TABLE_SYMBOL_SHIFT,
};
use super::tables::{EXTRA_LENGTH_BITS, EXTRA_OFFSET_BITS, LENGTH_SLOT_BASE, OFFSET_SLOT_BASE};
use super::{MAX_NUM_OFFSET_SYMS, NUM_DELTA_POWER_SYMS, NUM_LENGTH_SYMS, NUM_LITERAL_SYMS};

const MAX_CODEWORD_LENGTH: u32 = 15;

/// The adaptive alphabet size and interval between codebook updates.
#[derive(Clone, Copy)]
pub(super) struct CodeSpec {
    symbols: usize,
    rebuild: u32,
}

pub(super) const LITERAL_CODE: CodeSpec = CodeSpec {
    symbols: NUM_LITERAL_SYMS,
    rebuild: 1024,
};
pub(super) const OFFSET_CODE: CodeSpec = CodeSpec {
    symbols: MAX_NUM_OFFSET_SYMS,
    rebuild: 1024,
};
pub(super) const LENGTH_CODE: CodeSpec = CodeSpec {
    symbols: NUM_LENGTH_SYMS,
    rebuild: 512,
};
pub(super) const DELTA_POWER_CODE: CodeSpec = CodeSpec {
    symbols: NUM_DELTA_POWER_SYMS,
    rebuild: 512,
};

/// The canonical slot bases and corresponding counts of extra bits.
pub(super) struct SlotTable {
    base: &'static [u32],
    extra: &'static [u8],
}

impl SlotTable {
    pub(super) fn slot(&self, value: u32) -> usize {
        self.base[..self.extra.len()].partition_point(|&b| b <= value) - 1
    }
}

pub(super) static OFFSET_SLOTS: SlotTable = SlotTable {
    base: &OFFSET_SLOT_BASE,
    extra: &EXTRA_OFFSET_BITS,
};
pub(super) static LENGTH_SLOTS: SlotTable = SlotTable {
    base: &LENGTH_SLOT_BASE,
    extra: &EXTRA_LENGTH_BITS,
};

/// Canonical lengths shared by the encoder and decoder; the active
/// alphabet may shrink or grow between blocks without reallocating.
struct Codebook {
    num_syms: usize,
    rebuild_freq: u32,
    until: u32,
    freqs: Vec<u32>,
    lens: Vec<u8>,
    work: Vec<u32>,
}

impl Codebook {
    fn new(max_syms: usize, rebuild_freq: u32) -> Self {
        Self {
            num_syms: 0,
            rebuild_freq,
            until: 0,
            freqs: vec![0; max_syms],
            lens: vec![0; max_syms],
            work: vec![0; max_syms],
        }
    }

    fn reset(&mut self, num_syms: usize) {
        self.num_syms = num_syms;
        self.freqs.fill(0);
        self.freqs[..num_syms].fill(1);
        self.build();
    }

    fn lengths(&self) -> &[u8] {
        &self.lens[..self.num_syms]
    }

    fn build(&mut self) {
        let n = self.num_syms;
        let lens = &mut self.lens[..n];
        if n >= 2 {
            make_codeword_lengths(&self.freqs[..n], MAX_CODEWORD_LENGTH, lens, &mut self.work);
        } else {
            // For offset alphabets of blocks <= 2 bytes, wimlib's
            // builder is undefined. Retain our empty-code behaviour.
            lens.fill(0);
        }
        self.until = self.rebuild_freq;
    }

    #[inline]
    fn observe(&mut self, symbol: usize) -> bool {
        self.freqs[symbol] += 1;
        self.until -= 1;
        if self.until != 0 {
            return false;
        }
        self.rebuild();
        true
    }

    // Keep the occasional adaptive rebuild off the per-symbol path, as in
    // the original decoder. Both the encoder and decoder use this update.
    #[cold]
    fn rebuild(&mut self) {
        self.build();
        for freq in &mut self.freqs[..self.num_syms] {
            *freq = (*freq >> 1) + 1;
        }
    }
}

pub(super) struct AdaptiveHuffman {
    code: Codebook,
    table_bits: u32,
    table: Vec<u16>,
}

impl AdaptiveHuffman {
    pub(super) fn new(spec: CodeSpec) -> Self {
        Self {
            code: Codebook::new(spec.symbols, spec.rebuild),
            table_bits: 0,
            table: Vec::new(),
        }
    }

    pub(super) fn init(&mut self, num_syms: usize) {
        self.code.reset(num_syms);
        self.build_table();
    }

    #[cold]
    fn build_table(&mut self) {
        self.table_bits =
            make_decode_table(&mut self.table, self.code.lengths(), MAX_CODEWORD_LENGTH)
                .expect("complete adaptive code");
    }

    pub(super) fn decode_slot(&mut self, bits: &mut InputBitstream, slots: &SlotTable) -> u32 {
        let slot = self.decode(bits);
        slots.base[slot] + bits.read_bits(u32::from(slots.extra[slot]))
    }

    #[inline]
    pub(super) fn decode(&mut self, is: &mut InputBitstream) -> usize {
        is.ensure_bits(MAX_CODEWORD_LENGTH);

        let entry = self.table[is.peek_bits(self.table_bits) as usize];
        let symbol = (entry >> DECODE_TABLE_SYMBOL_SHIFT) as usize;
        is.remove_bits((entry & DECODE_TABLE_LENGTH_MASK) as u32);

        if self.code.observe(symbol) {
            self.build_table();
        }
        symbol
    }
}

#[cfg(test)]
pub(super) struct HuffEnc {
    code: Codebook,
    codewords: Vec<u32>,
}

#[cfg(test)]
impl HuffEnc {
    pub(super) fn new(spec: CodeSpec, num_syms: usize) -> Self {
        let n = num_syms.max(1);
        let mut code = Codebook::new(n, spec.rebuild);
        code.reset(num_syms);
        let mut codewords = vec![0; n];
        make_codewords(code.lengths(), &mut codewords);
        Self { code, codewords }
    }

    pub(super) fn encode_slot(&mut self, value: u32, slots: &SlotTable, os: &mut OutputBitstream) {
        let slot = slots.slot(value);
        self.encode(slot, os);
        os.write_bits(value - slots.base[slot], u32::from(slots.extra[slot]));
    }

    pub(super) fn encode(&mut self, sym: usize, os: &mut OutputBitstream) {
        let lens = self.code.lengths();
        assert!(lens.len() >= 2 && sym < lens.len());
        os.write_bits(self.codewords[sym], u32::from(lens[sym]));
        if self.code.observe(sym) {
            make_codewords(self.code.lengths(), &mut self.codewords);
        }
    }
}
