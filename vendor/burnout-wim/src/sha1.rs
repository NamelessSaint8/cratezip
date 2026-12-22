//! SHA-1, which a WIM file uses to name each stream.
//!
//! SHA-1 is not safe against a person who makes a collision on purpose. Here
//! it only finds a stream and checks that it decompressed as it went in, so
//! the format decides the hash, and a check of the drive uses SHA-256.

use ::sha1::Digest as _;
use std::io::{self, Write};

/// A SHA-1 digest.
pub type Digest = crate::StreamDigest;

/// A SHA-1 that takes bytes in parts.
#[derive(Clone, Default)]
pub struct Sha1 {
    digest: ::sha1::Sha1,
    length: u64,
}

impl Sha1 {
    pub fn new() -> Sha1 {
        Self::default()
    }

    pub fn update(&mut self, bytes: &[u8]) {
        self.length = self.length.wrapping_add(bytes.len() as u64);
        self.digest.update(bytes);
    }

    pub fn finish(self) -> Digest {
        self.digest.finalize().into()
    }

    /// The number of bytes offered to the digest before final padding.
    pub fn bytes_hashed(&self) -> u64 {
        self.length
    }
}

impl Write for Sha1 {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.update(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The SHA-1 of `bytes`.
pub fn sha1(bytes: &[u8]) -> Digest {
    ::sha1::Sha1::digest(bytes).into()
}

/// A digest as lower-case hex, as a person reads it.
pub fn hex(digest: &Digest) -> String {
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_test_vectors_of_fips_180_give_their_digests() {
        assert_eq!(hex(&sha1(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(
            hex(&sha1(b"abc")),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            hex(&sha1(
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
            )),
            "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
        );
        assert_eq!(
            hex(&sha1(&vec![b'a'; 1_000_000])),
            "34aa973cd4c4daa4f61eeb2bdbad27316534016f"
        );
    }

    #[test]
    fn cloned_streams_keep_independent_byte_counts_and_digests() {
        let mut prefix = Sha1::new();
        prefix.write_all(b"a").unwrap();
        let mut other = prefix.clone();
        prefix.update(b"bc");
        other.write_all(b"").unwrap();
        assert_eq!(prefix.bytes_hashed(), 3);
        assert_eq!(other.bytes_hashed(), 1);
        assert_eq!(
            hex(&prefix.finish()),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            hex(&other.finish()),
            "86f7e437faa5a7fce15d1ddcb9eaeaea377667b8"
        );
    }

    #[test]
    fn bytes_in_parts_give_the_same_digest() {
        let bytes: Vec<u8> = (0..1000u32).map(|i| (i * 7) as u8).collect();
        let whole = sha1(&bytes);
        for part in [1, 3, 63, 64, 65, 200] {
            let mut h = Sha1::new();
            for chunk in bytes.chunks(part) {
                h.update(chunk);
            }
            assert_eq!(h.finish(), whole, "parts of {part}");
        }
    }

    #[test]
    fn streaming_padding_boundaries_match_independent_vectors() {
        for (size, expected) in [
            (55, "c1c8bbdc22796e28c0e15163d20899b65621d65a"),
            (56, "c2db330f6083854c99d4b5bfb6e8f29f201be699"),
            (63, "03f09f5b158a7a8cdad920bddc29b81c18a551f5"),
            (64, "0098ba824b5c16427bd7a1122a5a442a25ec644d"),
            (65, "11655326c708d70319be2610e8a57d9a5b959d3b"),
            (119, "ee971065aaa017e0632a8ca6c77bb3bf8b1dfc56"),
            (120, "f34c1488385346a55709ba056ddd08280dd4c6d6"),
            (128, "ad5b3fdbcb526778c2839d2f151ea753995e26a0"),
        ] {
            let mut hash = Sha1::new();
            for chunk in vec![b'a'; size].chunks(13) {
                hash.write_all(chunk).unwrap();
            }
            hash.flush().unwrap();
            assert_eq!(hash.bytes_hashed(), size as u64);
            assert_eq!(hex(&hash.finish()), expected);
        }
    }
}
