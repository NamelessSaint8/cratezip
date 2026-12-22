//! Adaptive probability contexts and the forward binary range stream.

use super::bitstream::Words;
use super::matches::Source;

const REP_DECISIONS: usize = 2;

const NUM_MAIN_PROBS: usize = 16;
const NUM_MATCH_PROBS: usize = 32;
const NUM_SOURCE_PROBS: usize = 64;

const PROBABILITY_BITS: u32 = 6;
const PROBABILITY_DENOMINATOR: u32 = 1 << PROBABILITY_BITS;
const INITIAL_PROBABILITY: u32 = 48;
const INITIAL_RECENT_BITS: u64 = 0x0000_0000_5555_5555;

/// Adaptive probability for one range-coder context state: the probability
/// of a 0 bit is (number of zeros in the last 64 bits coded here) / 64.
#[derive(Clone, Copy)]
struct ProbabilityEntry {
    num_recent_zero_bits: u32,
    /// Most recent 64 bits; low-order bit is newest.
    recent_bits: u64,
}

impl ProbabilityEntry {
    const INIT: Self = Self {
        num_recent_zero_bits: INITIAL_PROBABILITY,
        recent_bits: INITIAL_RECENT_BITS,
    };

    /// Probability (out of 64) that the next bit is 0, clamped to [1, 63].
    #[inline]
    fn probability(&self) -> u32 {
        self.num_recent_zero_bits.clamp(1, 63)
    }

    #[inline]
    fn update(&mut self, bit: u32) {
        // The bit falling out of the 64-bit window was a zero iff its top bit
        // is 0; adjust the zero count for the bit leaving and the bit arriving.
        let delta = (self.recent_bits >> (PROBABILITY_DENOMINATOR - 1)) as i32 - bit as i32;
        self.num_recent_zero_bits = self.num_recent_zero_bits.wrapping_add(delta as u32);
        self.recent_bits = (self.recent_bits << 1) | bit as u64;
    }
}

/// The last N coded bits select an adaptive probability entry. Both
/// directions update the context after using that entry.
#[derive(Clone, Copy)]
pub(super) struct Context<const N: usize> {
    state: usize,
    entries: [ProbabilityEntry; N],
}

impl<const N: usize> Context<N> {
    const INIT: Self = Self {
        state: 0,
        entries: [ProbabilityEntry::INIT; N],
    };

    fn probability(&self) -> u32 {
        self.entries[self.state].probability()
    }

    fn update(&mut self, bit: u32) {
        self.entries[self.state].update(bit);
        self.state = ((self.state << 1) | bit as usize) & (N - 1);
    }
}

pub(super) struct Probabilities {
    pub(super) main: Context<NUM_MAIN_PROBS>,
    pub(super) match_: Context<NUM_MATCH_PROBS>,
    pub(super) lz: Context<NUM_SOURCE_PROBS>,
    pub(super) delta: Context<NUM_SOURCE_PROBS>,
    pub(super) lz_rep: [Context<NUM_SOURCE_PROBS>; REP_DECISIONS],
    pub(super) delta_rep: [Context<NUM_SOURCE_PROBS>; REP_DECISIONS],
}

impl Probabilities {
    pub(super) fn new() -> Self {
        Self {
            main: Context::INIT,
            match_: Context::INIT,
            lz: Context::INIT,
            delta: Context::INIT,
            lz_rep: [Context::INIT; REP_DECISIONS],
            delta_rep: [Context::INIT; REP_DECISIONS],
        }
    }
}

/// A binary arithmetic interval. Both coding directions normalize it and
/// select a subinterval in exactly the same way; the returned displacement
/// shifts the decoder's code or the encoder's lower bound.
struct Interval(u32);

impl Interval {
    const INITIAL: Self = Self(u32::MAX);

    fn normalize(&mut self) -> bool {
        if self.0 > 0xffff {
            return false;
        }
        self.0 <<= 16;
        true
    }

    fn split(&self, probability: u32) -> u32 {
        (self.0 >> PROBABILITY_BITS) * probability
    }

    fn select(&mut self, bound: u32, upper: bool) -> u32 {
        if upper {
            self.0 -= bound;
            bound
        } else {
            self.0 = bound;
            0
        }
    }
}

pub(super) struct RangeDecoder<'a> {
    /// Relevant low part of the current range; kept above 0xffff.
    range: Interval,
    /// Current code value within the range.
    code: u32,
    words: Words<'a>,
}

impl<'a> RangeDecoder<'a> {
    /// Requires `input.len() >= 4`.
    pub(super) fn new(input: &'a [u8]) -> Self {
        let mut words = Words::new(input);
        let code = (u32::from(words.front()) << 16) | u32::from(words.front());
        Self {
            range: Interval::INITIAL,
            code,
            words,
        }
    }

    /// Decode one bit, updating the adaptive context.
    #[inline]
    pub(super) fn decode_bit<const N: usize>(&mut self, context: &mut Context<N>) -> u32 {
        // Normalize. Past the end of the input, zero bits are shifted in.
        if self.range.normalize() {
            self.code = (self.code << 16) | u32::from(self.words.front());
        }

        let bound = self.range.split(context.probability());
        let upper = self.code >= bound;
        self.code -= self.range.select(bound, upper);
        let bit = u32::from(upper);
        context.update(bit);
        bit
    }

    /// A zero discriminator means an explicit source follows in the
    /// backwards stream. Otherwise two bits select one of three repeats.
    pub(super) fn decode_source<T>(
        &mut self,
        context: &mut Context<64>,
        reps: &mut [Context<64>; REP_DECISIONS],
        explicit: impl FnOnce() -> T,
    ) -> Source<T> {
        if self.decode_bit(context) == 0 {
            return Source::Explicit(explicit());
        }
        Source::Repeat(
            reps.iter_mut()
                .position(|context| self.decode_bit(context) == 0)
                .unwrap_or(REP_DECISIONS),
        )
    }
}

#[cfg(test)]
pub(super) struct RangeEncoder {
    lower_bound: u64,
    range: Interval,
    cache: u16,
    cache_size: u32,
    /// wimlib starts `next` one unit *before* the buffer so that the first
    /// (dummy) cache unit is discarded.
    skip_first: bool,
    out: Vec<u8>,
}

#[cfg(test)]
impl RangeEncoder {
    pub(super) fn new() -> Self {
        Self {
            lower_bound: 0,
            range: Interval::INITIAL,
            cache: 0,
            cache_size: 1,
            skip_first: true,
            out: Vec::new(),
        }
    }

    fn shift_low(&mut self) {
        if (self.lower_bound as u32) < 0xffff_0000 || (self.lower_bound >> 32) as u32 != 0 {
            for _ in 0..self.cache_size {
                if self.skip_first {
                    self.skip_first = false;
                } else {
                    let v = self.cache.wrapping_add((self.lower_bound >> 32) as u16);
                    self.out.extend_from_slice(&v.to_le_bytes());
                }
                self.cache = 0xffff;
            }
            self.cache_size = 0;
            self.cache = ((self.lower_bound >> 16) & 0xffff) as u16;
        }
        self.cache_size += 1;
        self.lower_bound = (self.lower_bound & 0xffff) << 16;
    }

    pub(super) fn finish(mut self) -> Vec<u8> {
        for _ in 0..4 {
            self.shift_low();
        }
        self.out
    }

    fn encode_bit(&mut self, bit: u32, prob: u32) {
        if self.range.normalize() {
            self.shift_low();
        }
        let bound = self.range.split(prob);
        self.lower_bound += u64::from(self.range.select(bound, bit != 0));
    }

    pub(super) fn encode_ctx_bit<const N: usize>(&mut self, bit: u32, context: &mut Context<N>) {
        let prob = context.probability();
        context.update(bit);
        self.encode_bit(bit, prob);
    }

    /// Encode the discriminator and unary-coded repeat index. An explicit
    /// source still needs its value written to the backwards stream.
    pub(super) fn encode_source<T>(
        &mut self,
        source: Source<T>,
        context: &mut Context<64>,
        reps: &mut [Context<64>; REP_DECISIONS],
    ) -> Option<T> {
        match source {
            Source::Explicit(value) => {
                self.encode_ctx_bit(0, context);
                Some(value)
            }
            Source::Repeat(index) => {
                self.encode_ctx_bit(1, context);
                for (i, context) in reps.iter_mut().enumerate().take(index + 1) {
                    self.encode_ctx_bit(u32::from(i < index), context);
                }
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probability_entry_matches_spec() {
        let mut e = ProbabilityEntry::INIT;
        assert_eq!(e.probability(), 48);
        for _ in 0..64 {
            e.update(1);
        }
        assert_eq!(e.num_recent_zero_bits, 0);
        assert_eq!(e.probability(), 1); // clamped
        for _ in 0..64 {
            e.update(0);
        }
        assert_eq!(e.num_recent_zero_bits, 64);
        assert_eq!(e.probability(), 63); // clamped
    }
}
