//! Canonical Huffman code construction and table-driven decoding.
//!
//! LZMS requires the *exact* code that wimlib's `make_canonical_huffman_code()`
//! produces from a set of frequencies (priority-queue Huffman, ties broken in
//! favour of leaves), so [`make_codeword_lengths`] preserves its sorting,
//! tree construction, length limiting, and canonical length assignment.
//! Only the codeword *lengths* are needed by a decoder: the decode table is
//! built directly from them.
//!
//! A complete canonical code has a direct lookup table indexed by its
//! longest codeword. Each `u16` entry is `(symbol << 4) | length`.

pub const DECODE_TABLE_SYMBOL_SHIFT: u32 = 4;
pub const DECODE_TABLE_LENGTH_MASK: u16 = (1 << DECODE_TABLE_SYMBOL_SHIFT) - 1;

const NUM_SYMBOL_BITS: u32 = 10;
const SYMBOL_MASK: u32 = (1 << NUM_SYMBOL_BITS) - 1;
const FREQ_MASK: u32 = !SYMBOL_MASK;

#[inline]
const fn make_entry(symbol: u32, length: u32) -> u16 {
    ((symbol << DECODE_TABLE_SYMBOL_SHIFT) | length) as u16
}

/// Compute the canonical-Huffman codeword lengths for `freqs`, writing them to
/// `lens`. `work` must hold at least `freqs.len()` entries.
///
/// Requires `2 <= freqs.len() <= 1024` and every frequency `< 2^22` (both always
/// hold in LZMS: alphabets have at most 799 symbols, and frequencies are
/// periodically halved).
pub fn make_codeword_lengths(
    freqs: &[u32],
    max_codeword_len: u32,
    lens: &mut [u8],
    work: &mut [u32],
) {
    let num_syms = freqs.len();
    debug_assert!((2..=1 << NUM_SYMBOL_BITS).contains(&num_syms));
    let a = &mut work[..num_syms];

    lens[..num_syms].fill(0);
    let a = sorted_leaves(freqs, a);
    let num_used = a.len();

    match a {
        [] => return,
        [key] => {
            // wimlib gives a lone symbol and a second symbol 1-bit codes.
            lens[0] = 1;
            lens[(*key & SYMBOL_MASK).max(1) as usize] = 1;
            return;
        }
        _ => {}
    }

    build_tree(a);

    let mut len_counts = [0u32; 16];
    compute_length_counts(a, num_used - 2, &mut len_counts, max_codeword_len);

    // First half of gen_codewords(): longest codewords go to the
    // least-frequent symbols.
    let mut i = 0usize;
    for len in (1..=max_codeword_len).rev() {
        for _ in 0..len_counts[len as usize] {
            lens[(a[i] & SYMBOL_MASK) as usize] = len as u8;
            i += 1;
        }
    }
}

/// wimlib orders leaves by (frequency, symbol). Small adaptive frequencies
/// permit linear counting sort, with the packed-key sort as a bounded fallback.
fn sorted_leaves<'a>(freqs: &[u32], work: &'a mut [u32]) -> &'a mut [u32] {
    const BUCKETS: usize = 128;
    let maximum = freqs.iter().copied().max().unwrap_or(0) as usize;
    let used = if maximum < BUCKETS {
        let mut offsets = [0usize; BUCKETS];
        for &freq in freqs {
            offsets[freq as usize] += 1;
        }
        let mut used = 0;
        for offset in &mut offsets[1..maximum + 1] {
            used += std::mem::replace(offset, used);
        }
        for (sym, &freq) in freqs.iter().enumerate().filter(|(_, f)| **f != 0) {
            let offset = &mut offsets[freq as usize];
            work[*offset] = sym as u32 | (freq << NUM_SYMBOL_BITS);
            *offset += 1;
        }
        used
    } else {
        let mut used = 0;
        for (sym, &freq) in freqs.iter().enumerate().filter(|(_, f)| **f != 0) {
            work[used] = sym as u32 | (freq << NUM_SYMBOL_BITS);
            used += 1;
        }
        work[..used].sort_unstable();
        used
    };
    &mut work[..used]
}

/// Port of wimlib's `build_tree()`: builds the Huffman tree in place in `a`
/// (two-queue method; leaves win frequency ties). On return, each non-root
/// node's high bits hold its parent's index.
fn build_tree(a: &mut [u32]) {
    // Each slot has at least two live nodes. An exhausted queue has a
    // sentinel frequency larger than every packed frequency.
    let frequency = |node: Option<&u32>| node.map_or(u32::MAX, |word| word & FREQ_MASK);
    let mut leaf = 0;
    let mut parent = 0;
    for slot in 0..a.len() - 1 {
        let parent_bits = (slot as u32) << NUM_SYMBOL_BITS;
        let second_leaf = frequency(a.get(leaf + 1));
        let first_parent = frequency(a[..slot].get(parent));
        let sum = if second_leaf <= first_parent {
            let sum = (a[leaf] & FREQ_MASK) + second_leaf;
            leaf += 2;
            sum
        } else if frequency(a[..slot].get(parent + 1)) < frequency(a.get(leaf)) {
            let sum = first_parent + (a[parent + 1] & FREQ_MASK);
            a[parent] = parent_bits | (a[parent] & SYMBOL_MASK);
            a[parent + 1] = parent_bits | (a[parent + 1] & SYMBOL_MASK);
            parent += 2;
            sum
        } else {
            let sum = (a[leaf] & FREQ_MASK) + first_parent;
            a[parent] = parent_bits | (a[parent] & SYMBOL_MASK);
            leaf += 1;
            parent += 1;
            sum
        };
        a[slot] = sum | (a[slot] & SYMBOL_MASK);
    }
}

/// Port of wimlib's `compute_length_counts()`, including its length-limiting
/// heuristic (which never triggers for valid LZMS data, but is kept so the
/// result is identical in all cases).
fn compute_length_counts(
    a: &mut [u32],
    root_idx: usize,
    len_counts: &mut [u32; 16],
    max_codeword_len: u32,
) {
    for c in len_counts.iter_mut().take(max_codeword_len as usize + 1) {
        *c = 0;
    }
    len_counts[1] = 2;

    // Root has depth 0.
    a[root_idx] &= SYMBOL_MASK;

    for node in (0..root_idx).rev() {
        let parent = (a[node] >> NUM_SYMBOL_BITS) as usize;
        let parent_depth = a[parent] >> NUM_SYMBOL_BITS;
        let depth = parent_depth + 1;
        a[node] = (a[node] & SYMBOL_MASK) | (depth << NUM_SYMBOL_BITS);

        let len = if depth < max_codeword_len {
            depth as usize
        } else {
            (1..max_codeword_len as usize)
                .rev()
                .find(|&len| len_counts[len] != 0)
                .expect("a shorter codeword is available")
        };
        len_counts[len] -= 1;
        len_counts[len + 1] += 2;
    }
}

/// Build the complete canonical table with the smallest sufficient bit width.
/// The empty alphabet retains a single zero entry. All other incomplete or
/// invalid prefix codes are rejected. The caller bounds code lengths to 15.
pub fn make_decode_table(table: &mut Vec<u16>, lens: &[u8], max_codeword_len: u32) -> Option<u32> {
    let layout = crate::huffman::canonical_layout(lens, max_codeword_len as usize).ok()?;
    if layout.used == 0 {
        table.clear();
        table.push(0);
        return Some(0);
    }
    if layout.remaining != 0 {
        return None;
    }
    let width = layout.counts.iter().rposition(|&count| count != 0)?;
    let mut symbols = [0u16; super::MAX_NUM_SYMS];
    let symbols = &mut symbols[..layout.used];
    layout.sort_symbols(lens, symbols);
    table.resize(1 << width, 0);
    layout.fill_root(table, symbols, make_entry);
    Some(width as u32)
}

/// Canonical output codewords (second half of wimlib's gen_codewords).
#[cfg(test)]
pub(super) fn make_codewords(lens: &[u8], codewords: &mut [u32]) {
    crate::huffman::canonical_layout(lens, 15)
        .expect("adaptive canonical code")
        .write_codewords(lens, codewords);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uniform_frequencies_give_balanced_code() {
        let freqs = [1u32; 256];
        let mut lens = [0u8; 256];
        let mut work = [0u32; 256];
        make_codeword_lengths(&freqs, 15, &mut lens, &mut work);
        assert!(lens.iter().all(|&l| l == 8));
    }

    #[test]
    fn ties_favour_leaves() {
        // freqs 1,1,2: leaves (1,1) merge -> node 2. Then leaf 2 vs node 2:
        // tie, leaf preferred first, giving lengths [2,2,1].
        let freqs = [1u32, 1, 2];
        let mut lens = [0u8; 3];
        let mut work = [0u32; 3];
        make_codeword_lengths(&freqs, 15, &mut lens, &mut work);
        assert_eq!(lens, [2, 2, 1]);
    }

    #[test]
    fn empty_singleton_and_invalid_prefix_codes() {
        let mut lens = [0xff; 4];
        let mut work = [0; 4];
        let mut table = vec![0xffff; 4];
        make_codeword_lengths(&[0; 4], 15, &mut lens, &mut work);
        assert_eq!(lens, [0; 4]);
        assert_eq!(make_decode_table(&mut table, &lens, 15), Some(0));
        assert_eq!(table, [0]);

        make_codeword_lengths(&[0, 0, 7, 0], 15, &mut lens, &mut work);
        assert_eq!(lens, [1, 0, 1, 0]);
        let width = make_decode_table(&mut table, &lens, 15).unwrap();
        assert_eq!(width, 1);
        let prefixes = std::array::from_fn::<_, 4, _>(|i| table[i >> (2 - width)]);
        assert_eq!(
            prefixes,
            [
                make_entry(0, 1),
                make_entry(0, 1),
                make_entry(2, 1),
                make_entry(2, 1)
            ]
        );
        assert_eq!(make_decode_table(&mut table, &[1, 1, 1], 15), None);
        assert_eq!(make_decode_table(&mut table, &[2, 2], 15), None);
    }

    #[test]
    fn length_limit_retains_complete_prefix_code() {
        let frequencies = [1, 1, 2, 3, 5, 8, 13, 21, 34, 55, 89, 144];
        let mut lens = [0; 12];
        let mut work = [0; 12];
        make_codeword_lengths(&frequencies, 5, &mut lens, &mut work);
        assert!(lens.iter().all(|len| (1..=5).contains(len)));
        assert!(lens.windows(2).all(|pair| pair[0] >= pair[1]));
        let mut table = Vec::new();
        assert_eq!(make_decode_table(&mut table, &lens, 5), Some(5));
        for (symbol, len) in lens.into_iter().enumerate() {
            assert_eq!(
                table
                    .iter()
                    .filter(|&&entry| entry == make_entry(symbol as u32, u32::from(len)))
                    .count(),
                1 << (5 - len),
            );
        }
    }

    #[test]
    fn decode_table_roundtrip_with_long_codewords() {
        // Skewed frequencies force longer codes than the former root width.
        let mut freqs = vec![1u32; 799];
        for (i, f) in freqs.iter_mut().enumerate().take(20) {
            *f = 1 << (20 - i);
        }
        let mut lens = vec![0u8; 799];
        let mut work = vec![0u32; 799];
        make_codeword_lengths(&freqs, 15, &mut lens, &mut work);
        assert!(lens.iter().any(|&l| l > 11), "want long codewords");
        let mut cws = vec![0; lens.len()];
        make_codewords(&lens, &mut cws);
        let mut table = Vec::new();
        let width = make_decode_table(&mut table, &lens, 15).unwrap();
        for sym in 0..799 {
            let (cw, len) = (cws[sym], lens[sym] as u32);
            let start = cw << (width - len);
            let end = (cw + 1) << (width - len);
            for &entry in &table[start as usize..end as usize] {
                assert_eq!((entry >> DECODE_TABLE_SYMBOL_SHIFT) as usize, sym);
                assert_eq!((entry & DECODE_TABLE_LENGTH_MASK) as u32, len);
            }
        }
    }
}
