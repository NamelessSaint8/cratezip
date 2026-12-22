//! Test-only LZMS encoder.
//!
//! The bit-level output routines are ported from wimlib's `lzms_compress.c`
//! (`lzms_range_encoder_*`, `lzms_write_bits`, `lzms_output_bitstream_flush`,
//! `lzms_encode_item`, `lzms_finalize`), so round-trip tests check the decoder
//! against the reference encoder's layout rather than against itself. Match
//! finding is a simple greedy search, built to exercise every item type
//! (literals, explicit/repeat LZ, explicit/repeat delta, long lengths and
//! offsets) rather than to compress well.
//!
//! Repeat-offset bookkeeping uses wimlib's *encoder* model (`prev`/`upcoming`
//! delayed insertion), which is independent of the decoder's immediate
//! insertion with delayed lookup; every repeat lookup asserts both models agree.

use super::adaptive::HuffEnc;
use super::bitstream::OutputBitstream;
use super::matches::Source;
use super::range::RangeEncoder;
use super::tables::*;
use super::*;

// ----------------------------------------------------------------------------
// Items and source-queue models
// ----------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
enum Item {
    Literal,
    Lz {
        source: Source<u32>,
        len: u32,
    },
    Delta {
        source: Source<DeltaOffset>,
        len: u32,
    },
}

impl Item {
    fn len(self) -> u32 {
        match self {
            Self::Literal => 1,
            Self::Lz { len, .. } | Self::Delta { len, .. } => len,
        }
    }

    fn stats_index(self) -> usize {
        match self {
            Self::Literal => 0,
            Self::Lz {
                source: Source::Explicit(_),
                ..
            } => 1,
            Self::Lz {
                source: Source::Repeat(_),
                ..
            } => 2,
            Self::Delta {
                source: Source::Explicit(_),
                ..
            } => 3,
            Self::Delta {
                source: Source::Repeat(_),
                ..
            } => 4,
        }
    }

    /// Prefer the current candidate unless the new one beats it by
    /// the required margin (explicit matches cost more bits).
    fn consider(&mut self, candidate: Self, margin: u32) {
        if candidate.len() > self.len() + margin {
            *self = candidate;
        }
    }
}

/// Independent wimlib encoder model: defer inserting the latest source
/// until the end of the *following* item, instead of the decoder's delayed
/// lookup. Removing a repeat always shifts toward the front.
struct DelayedQueue<T> {
    values: [T; 4],
    previous: Option<T>,
}

impl<T: Copy> DelayedQueue<T> {
    fn new(values: [T; 4]) -> Self {
        Self {
            values,
            previous: None,
        }
    }

    fn resolve(&mut self, source: Source<T>) -> T {
        match source {
            Source::Explicit(value) => value,
            Source::Repeat(index) => {
                let value = self.values[index];
                self.values.copy_within(index + 1..4, index);
                value
            }
        }
    }

    fn advance(&mut self, upcoming: Option<T>) {
        if let Some(value) = self.previous {
            self.values.copy_within(..3, 1);
            self.values[0] = value;
        }
        self.previous = upcoming;
    }
}

struct WimlibQueues {
    lz: DelayedQueue<u32>,
    delta: DelayedQueue<DeltaOffset>,
}

impl WimlibQueues {
    fn new() -> Self {
        Self {
            lz: DelayedQueue::new([1, 2, 3, 4]),
            delta: DelayedQueue::new([1, 2, 3, 4].map(|raw| DeltaOffset { power: 0, raw })),
        }
    }

    fn advance(&mut self, item: Item) {
        let (lz, delta) = match item {
            Item::Literal => (None, None),
            Item::Lz { source, .. } => (Some(self.lz.resolve(source)), None),
            Item::Delta { source, .. } => (None, Some(self.delta.resolve(source))),
        };
        self.lz.advance(lz);
        self.delta.advance(delta);
    }
}

impl DecoderQueues {
    fn apply(&mut self, item: Item) {
        match item {
            Item::Literal => self.literal(),
            Item::Lz { source, .. } => {
                self.lz(source);
            }
            Item::Delta { source, .. } => {
                self.delta(source);
            }
        }
    }
}

// ----------------------------------------------------------------------------
// Encoder
// ----------------------------------------------------------------------------

pub struct Options {
    /// Allow delta matches.
    pub delta: bool,
    /// Max match length (useful for forcing many short items).
    pub max_len: u32,
    /// Allow length-1 repeat matches (legal, though wimlib never emits them).
    pub len1_reps: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            delta: true,
            max_len: LENGTH_SLOT_BASE[NUM_LENGTH_SYMS] - 1,
            len1_reps: false,
        }
    }
}

struct Search<'a> {
    data: &'a [u8],
    pos: usize,
    max: usize,
}

impl Search<'_> {
    fn lz_len(&self, off: usize) -> u32 {
        if off == 0 || off > self.pos {
            return 0;
        }
        let mut n = 0;
        while n < self.max && self.data[self.pos + n] == self.data[self.pos + n - off] {
            n += 1;
        }
        n as u32
    }

    fn delta_len(&self, offset: DeltaOffset) -> u32 {
        let Some(stride) = offset.stride() else {
            return 0;
        };
        if offset.raw == 0 || stride.reach > self.pos {
            return 0;
        }
        let mut n = 0;
        while n < self.max && self.data[self.pos + n] == stride.predict(self.data, self.pos + n) {
            n += 1;
        }
        n as u32
    }
}

/// Greedy match finder, independent of the wire encoder. Hash chains
/// over three-byte prefixes bound the search for explicit LZ matches.
struct MatchFinder<'a> {
    data: &'a [u8],
    opts: &'a Options,
    head: Vec<usize>,
    prev: Vec<usize>,
    inserted: usize,
}

impl<'a> MatchFinder<'a> {
    const HBITS: u32 = 15;

    fn new(data: &'a [u8], opts: &'a Options) -> Self {
        Self {
            data,
            opts,
            head: vec![usize::MAX; 1 << Self::HBITS],
            prev: vec![usize::MAX; data.len()],
            inserted: 0,
        }
    }

    fn hash(&self, p: usize) -> usize {
        let d = self.data;
        let v = u32::from(d[p]) | u32::from(d[p + 1]) << 8 | u32::from(d[p + 2]) << 16;
        (v.wrapping_mul(0x9E37_79B1) >> (32 - Self::HBITS)) as usize
    }

    fn insert_through(&mut self, pos: usize) {
        while self.inserted + 3 <= self.data.len() && self.inserted <= pos {
            let h = self.hash(self.inserted);
            self.prev[self.inserted] = self.head[h];
            self.head[h] = self.inserted;
            self.inserted += 1;
        }
    }

    fn repeats(&self, search: &Search, wq: &WimlibQueues, dq: &DecoderQueues) -> Item {
        let mut best = Item::Literal;
        let mut required = if self.opts.len1_reps { 1 } else { 2 };
        for idx in 0..3 {
            let off = wq.lz.values[idx];
            assert_eq!(off, dq.peek_lz(idx), "LZ queue models disagree");
            let len = search.lz_len(off as usize);
            if len >= required {
                best = Item::Lz {
                    source: Source::Repeat(idx),
                    len,
                };
                required = len + 1;
            }
        }
        if !self.opts.delta {
            return best;
        }
        for idx in 0..3 {
            let offset = wq.delta.values[idx];
            assert_eq!(offset, dq.peek_delta(idx), "delta queue models disagree");
            let len = search.delta_len(offset);
            best.consider(
                Item::Delta {
                    source: Source::Repeat(idx),
                    len,
                },
                1,
            );
        }
        best
    }

    fn explicit_lz(&self, search: &Search, best: &mut Item) {
        if search.pos + 3 > self.data.len() {
            return;
        }
        // The search bound includes the just-inserted position, which
        // cannot match itself. Follow at most 31 older candidates.
        let mut cand = self.prev[search.pos];
        for _ in 0..31 {
            if cand == usize::MAX {
                break;
            }
            let off = search.pos - cand;
            let len = search.lz_len(off);
            best.consider(
                Item::Lz {
                    source: Source::Explicit(off as u32),
                    len,
                },
                1,
            );
            cand = self.prev[cand];
        }
    }

    fn explicit_delta(&self, search: &Search, best: &mut Item) {
        for power in 0..8 {
            for raw in 1..=4 {
                let offset = DeltaOffset { power, raw };
                let len = search.delta_len(offset);
                best.consider(
                    Item::Delta {
                        source: Source::Explicit(offset),
                        len,
                    },
                    2,
                );
            }
        }
    }

    fn best(&mut self, pos: usize, wq: &WimlibQueues, dq: &DecoderQueues) -> Item {
        self.insert_through(pos);
        let search = Search {
            data: self.data,
            pos,
            max: (self.data.len() - pos).min(self.opts.max_len as usize),
        };
        let mut best = self.repeats(&search, wq, dq);
        self.explicit_lz(&search, &mut best);
        if self.opts.delta {
            self.explicit_delta(&search, &mut best);
        }
        best
    }
}

/// Own the adaptive codes and both halves of the compressed bitstream.
struct Encoder {
    rc: RangeEncoder,
    os: OutputBitstream,
    probs: Probabilities,
    lit: HuffEnc,
    lzo: HuffEnc,
    length: HuffEnc,
    dlo: HuffEnc,
    power: HuffEnc,
}

impl Encoder {
    fn new(n_off: usize) -> Self {
        Self {
            rc: RangeEncoder::new(),
            os: OutputBitstream::new(),
            probs: Probabilities::new(),
            lit: HuffEnc::new(LITERAL_CODE, NUM_LITERAL_SYMS),
            lzo: HuffEnc::new(OFFSET_CODE, n_off),
            length: HuffEnc::new(LENGTH_CODE, NUM_LENGTH_SYMS),
            dlo: HuffEnc::new(OFFSET_CODE, n_off),
            power: HuffEnc::new(DELTA_POWER_CODE, NUM_DELTA_POWER_SYMS),
        }
    }

    fn encode(&mut self, item: Item, literal: u8) {
        let is_match = !matches!(item, Item::Literal);
        self.rc
            .encode_ctx_bit(u32::from(is_match), &mut self.probs.main);
        match item {
            Item::Literal => {
                self.lit.encode(literal as usize, &mut self.os);
                return;
            }
            Item::Lz { source, .. } => {
                self.rc.encode_ctx_bit(0, &mut self.probs.match_);
                if let Some(offset) =
                    self.rc
                        .encode_source(source, &mut self.probs.lz, &mut self.probs.lz_rep)
                {
                    self.lzo.encode_slot(offset, &OFFSET_SLOTS, &mut self.os);
                }
            }
            Item::Delta { source, .. } => {
                self.rc.encode_ctx_bit(1, &mut self.probs.match_);
                if let Some(offset) =
                    self.rc
                        .encode_source(source, &mut self.probs.delta, &mut self.probs.delta_rep)
                {
                    self.power.encode(offset.power as usize, &mut self.os);
                    self.dlo
                        .encode_slot(offset.raw, &OFFSET_SLOTS, &mut self.os);
                }
            }
        }
        self.length
            .encode_slot(item.len(), &LENGTH_SLOTS, &mut self.os);
    }

    fn finish(self) -> Vec<u8> {
        let mut out = self.rc.finish();
        self.os.append_to(&mut out);
        out
    }
}

pub fn compress(input: &[u8], opts: &Options) -> Vec<u8> {
    compress_with_stats(input, opts).0
}

/// Returns the compressed data and counts of [literal, lz explicit, lz rep, delta explicit, delta rep].
pub fn compress_with_stats(input: &[u8], opts: &Options) -> (Vec<u8>, [usize; 5]) {
    let mut stats = [0; 5];
    let mut data = input.to_vec();
    let mut ltu = Box::new([0i32; 65536]);
    super::x86::x86_filter(&mut data, &mut ltu, false);
    let n_off = num_offset_slots(data.len());
    let mut encoder = Encoder::new(n_off);
    let mut finder = MatchFinder::new(&data, opts);
    let mut wq = WimlibQueues::new();
    let mut dq = DecoderQueues::new();
    let mut pos = 0;
    while pos < data.len() {
        let item = if n_off >= 2 {
            finder.best(pos, &wq, &dq)
        } else {
            Item::Literal
        };
        encoder.encode(item, data[pos]);
        stats[item.stats_index()] += 1;
        wq.advance(item);
        dq.apply(item);
        pos += item.len() as usize;
    }
    (encoder.finish(), stats)
}

// ----------------------------------------------------------------------------
// Round-trip and robustness tests
// ----------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// xorshift64* — deterministic test data without extra dependencies.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }
        fn byte(&mut self) -> u8 {
            (self.next() >> 56) as u8
        }
    }

    fn roundtrip_with(data: &[u8], opts: &Options) -> usize {
        let c = compress(data, opts);
        assert!(
            c.len() % 2 == 0 && c.len() >= 4,
            "bad compressed length {}",
            c.len()
        );
        let d = decompress_to_vec(&c, data.len()).expect("decompress failed");
        assert!(d == data, "round-trip mismatch (len {})", data.len());
        c.len()
    }

    fn roundtrip(data: &[u8]) -> usize {
        roundtrip_with(data, &Options::default())
    }

    #[test]
    fn tiny_inputs() {
        for n in 0..40 {
            let data: Vec<u8> = (0..n).map(|i| b"abracadabra"[i % 11]).collect();
            roundtrip(&data);
        }
    }

    #[test]
    fn text_and_repeats() {
        let text = b"It was the best of times, it was the worst of times, it was the age of wisdom, \
                     it was the age of foolishness, it was the epoch of belief, it was the epoch of incredulity. ";
        let mut data = Vec::new();
        for _ in 0..200 {
            data.extend_from_slice(text);
        }
        let c = roundtrip(&data);
        assert!(c < data.len() / 10, "should compress well, got {c}");
    }

    #[test]
    fn random_data_exercises_literal_rebuilds() {
        let mut r = Rng(1);
        let data: Vec<u8> = (0..300_000).map(|_| r.byte()).collect();
        roundtrip(&data);
    }

    #[test]
    fn short_items_and_len1_reps() {
        // Lots of short matches -> many rep-queue transitions and rebuilds.
        let mut r = Rng(7);
        let mut data = Vec::new();
        while data.len() < 200_000 {
            let k = (r.next() % 6) as usize;
            if k == 0 || data.len() < 64 {
                data.push(r.byte() & 0x0f);
            } else {
                let off = 1 + (r.next() % 48) as usize;
                let off = off.min(data.len());
                for _ in 0..(1 + r.next() % 5) {
                    let b = data[data.len() - off];
                    data.push(b);
                }
            }
        }
        roundtrip_with(
            &data,
            &Options {
                max_len: 7,
                len1_reps: true,
                ..Default::default()
            },
        );
        roundtrip_with(
            &data,
            &Options {
                delta: false,
                ..Default::default()
            },
        );
    }

    #[test]
    fn delta_matches_on_ramps() {
        // 16-bit little-endian ramp interleaved with a 32-bit ramp and noise:
        // ideal for delta matches with several powers.
        let mut r = Rng(3);
        let mut data = Vec::new();
        for i in 0..30_000u32 {
            data.extend_from_slice(&((i * 3) as u16).to_le_bytes());
            if i % 1000 == 0 {
                data.push(r.byte());
            }
        }
        for i in 0..20_000u32 {
            data.extend_from_slice(&(i.wrapping_mul(0x01010101)).to_le_bytes());
        }
        // RGB gradient (span 4 with alpha).
        for pixel in 0..64 * 256u32 {
            let (x, y) = (pixel % 256, pixel / 256);
            data.extend_from_slice(&[x as u8, y as u8 * 4, (x + y) as u8, 0xff]);
        }
        let c = roundtrip(&data);
        assert!(
            c < data.len() / 4,
            "delta data should compress, got {c} / {}",
            data.len()
        );
    }

    #[test]
    fn delta_items_are_actually_emitted() {
        // Guard against the test silently not exercising delta paths: with
        // delta disabled this data compresses far worse.
        let data: Vec<u8> = (0..100_000u32)
            .flat_map(|i| ((i * 7) as u16).to_le_bytes())
            .collect();
        let with = compress(&data, &Options::default()).len();
        let without = compress(
            &data,
            &Options {
                delta: false,
                ..Default::default()
            },
        )
        .len();
        assert!(with * 4 < without, "with={with} without={without}");
        roundtrip(&data);
    }

    #[test]
    fn x86_code_is_filtered_and_restored() {
        let mut r = Rng(11);
        let mut data = Vec::new();
        for k in 0..30_000u32 {
            match r.next() % 5 {
                0 => {
                    data.push(0xE8);
                    data.extend_from_slice(
                        &(0x4000u32.wrapping_sub(data.len() as u32)).to_le_bytes(),
                    );
                }
                1 => {
                    data.extend_from_slice(&[0x48, 0x8D, 0x05]);
                    data.extend_from_slice(
                        &(0x9000u32.wrapping_sub(data.len() as u32)).to_le_bytes(),
                    );
                }
                2 => {
                    data.extend_from_slice(&[0xFF, 0x15]);
                    data.extend_from_slice(
                        &(0x9100u32.wrapping_sub(data.len() as u32)).to_le_bytes(),
                    );
                }
                3 => {
                    data.extend_from_slice(&[0xF0, 0x83, 0x05]);
                    data.extend_from_slice(&(k & 0xff).to_le_bytes());
                    data.push(1);
                }
                _ => data.extend_from_slice(&[0x55, 0x89, 0xE5, 0xE9, r.byte(), 0, 0, 0]),
            }
        }
        // Confirm the filter really changes this data, then round-trip.
        let mut f = data.clone();
        super::x86::x86_filter(&mut f, &mut Box::new([0i32; 65536]), false);
        assert_ne!(f, data);
        roundtrip(&data);
    }

    #[test]
    fn long_matches_and_far_offsets() {
        // > 2^16 run (uses the 16- and 30-extra-bit length slots region) and
        // a repeat of a 1 MiB-old random chunk (large offset slots).
        let mut r = Rng(5);
        let chunk: Vec<u8> = (0..50_000).map(|_| r.byte()).collect();
        let mut data = chunk.clone();
        data.extend(std::iter::repeat(0x41).take(200_000));
        data.extend((0..1_100_000).map(|_| r.byte()));
        data.extend_from_slice(&chunk);
        roundtrip(&data);
    }

    #[test]
    fn decompressor_is_reusable() {
        let mut dec = Decompressor::new();
        let mut r = Rng(9);
        for n in [1000usize, 5, 70_000, 2, 0, 33] {
            let data: Vec<u8> = (0..n)
                .map(|i| if i % 3 == 0 { r.byte() } else { (i / 3) as u8 })
                .collect();
            let c = compress(&data, &Options::default());
            let mut out = vec![0u8; n];
            dec.decompress(&c, &mut out).unwrap();
            assert_eq!(out, data);
        }
    }

    #[test]
    fn every_item_type_and_rep_slot_is_exercised() {
        let mut r = Rng(17);
        let mut data = Vec::new();
        for i in 0..40_000u32 {
            data.extend_from_slice(&((i * 5) as u16).to_le_bytes());
            if r.next() % 50 == 0 {
                data.extend_from_slice(b"some text, some text");
            }
            if r.next() % 70 == 0 {
                data.push(r.byte());
            }
        }
        let (c, stats) = compress_with_stats(
            &data,
            &Options {
                max_len: 9,
                ..Default::default()
            },
        );
        assert!(stats.iter().all(|&n| n > 50), "stats {stats:?}");
        assert_eq!(decompress_to_vec(&c, data.len()).unwrap(), data);
    }

    #[test]
    fn garbage_input_never_panics() {
        let mut r = Rng(42);
        for iter in 0..3000 {
            let in_len = 4 + 2 * (r.next() % 300) as usize;
            let input: Vec<u8> = (0..in_len).map(|_| r.byte()).collect();
            let out_len = (r.next() % 4000) as usize;
            let mut out = vec![0u8; out_len];
            let _ = decompress(&input, &mut out); // Ok or Err, but no panic
            let _ = iter;
        }
    }

    #[test]
    fn bit_flips_never_panic() {
        let mut r = Rng(43);
        let data: Vec<u8> = (0..20_000u32)
            .map(|i| (i % 251) as u8 ^ (i / 97) as u8)
            .collect();
        let good = compress(&data, &Options::default());
        for _ in 0..2000 {
            let mut c = good.clone();
            let i = (r.next() as usize) % c.len();
            c[i] ^= 1 << (r.next() % 8);
            let mut out = vec![0u8; data.len()];
            let _ = decompress(&c, &mut out);
        }
    }
}
