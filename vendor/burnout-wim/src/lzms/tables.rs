//! Static slot tables derived from the original wimlib `lzms_common.c` tables.
//! Each slot covers exactly `1 << extra_bits` values. The next base and the
//! terminal sentinel follow from that width, so the paired arrays cannot drift.

use super::{MAX_NUM_OFFSET_SYMS, NUM_LENGTH_SYMS};

const fn slot_tables<const N: usize, const M: usize>(runs: &[(u8, usize)]) -> ([u32; M], [u8; N]) {
    assert!(M == N + 1);
    let mut bases = [0; M];
    let mut extra = [0; N];
    bases[0] = 1;
    let mut slot = 0;
    let mut run = 0;
    while run < runs.len() {
        let (bits, count) = runs[run];
        let end = slot + count;
        while slot < end {
            extra[slot] = bits;
            bases[slot + 1] = bases[slot] + (1u32 << bits);
            slot += 1;
        }
        run += 1;
    }
    assert!(slot == N);
    (bases, extra)
}

// (Extra bits, number of consecutive slots of that width.)
const OFFSET: ([u32; MAX_NUM_OFFSET_SYMS + 1], [u8; MAX_NUM_OFFSET_SYMS]) = slot_tables(&[
    (0, 8),
    (2, 9),
    (3, 7),
    (4, 10),
    (5, 15),
    (6, 15),
    (7, 20),
    (8, 20),
    (9, 30),
    (10, 33),
    (11, 40),
    (12, 42),
    (13, 45),
    (14, 60),
    (15, 73),
    (16, 80),
    (17, 85),
    (18, 95),
    (19, 105),
    (20, 6),
    (30, 1),
]);
const LENGTH: ([u32; NUM_LENGTH_SYMS + 1], [u8; NUM_LENGTH_SYMS]) = slot_tables(&[
    (0, 26),
    (1, 4),
    (2, 6),
    (3, 4),
    (4, 5),
    (5, 2),
    (6, 1),
    (7, 1),
    (8, 1),
    (9, 1),
    (10, 1),
    (16, 1),
    (30, 1),
]);

/// Offset slot => base value, including the maximum plus one sentinel.
pub static OFFSET_SLOT_BASE: [u32; MAX_NUM_OFFSET_SYMS + 1] = OFFSET.0;
/// Offset slot => number of extra (verbatim) bits.
pub static EXTRA_OFFSET_BITS: [u8; MAX_NUM_OFFSET_SYMS] = OFFSET.1;
/// Length slot => base value, including the maximum plus one sentinel.
pub static LENGTH_SLOT_BASE: [u32; NUM_LENGTH_SYMS + 1] = LENGTH.0;
/// Length slot => number of extra (verbatim) bits.
pub static EXTRA_LENGTH_BITS: [u8; NUM_LENGTH_SYMS] = LENGTH.1;

#[cfg(test)]
#[test]
fn all_slots_match_the_original_tables() {
    // SHA-256 of the original pinned arrays, with every u32 encoded little-endian.
    for (bases, extra, base_hash, extra_hash) in [
        (
            &OFFSET_SLOT_BASE[..],
            &EXTRA_OFFSET_BITS[..],
            "8f0b719da921f4d7d89cc9ea0c224f8c85ec17cd516ed703fdae743541f9ba97",
            "4f59518fef3b18e9e38bf062ac727156abe870747902060e84eea3556b63e3c0",
        ),
        (
            &LENGTH_SLOT_BASE[..],
            &EXTRA_LENGTH_BITS[..],
            "252f2acf23f2d9b12437bfdf07664eb0606c78e3ecdd2b4ed76c36bd9c183787",
            "47f73fe9329b109d7b3811a74b2b62f53abf682e02b5d94fdfb24b3db311e545",
        ),
    ] {
        let encoded: Vec<_> = bases.iter().flat_map(|value| value.to_le_bytes()).collect();
        assert_eq!(burnout_core::sha256(&encoded).to_string(), base_hash);
        assert_eq!(burnout_core::sha256(extra).to_string(), extra_hash);
    }
}

#[cfg(test)]
#[test]
fn a_slot_run_accumulates_widths_and_rejects_an_incomplete_table() {
    let runs = std::hint::black_box([(1, 2), (2, 1)]);
    let (bases, extra) = slot_tables::<3, 4>(&runs);
    assert_eq!(bases, [1, 3, 5, 9]);
    assert_eq!(extra, [1, 1, 2]);
    assert!(std::panic::catch_unwind(|| slot_tables::<4, 5>(&runs)).is_err());
}
