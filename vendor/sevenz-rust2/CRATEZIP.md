# CrateZip patch

This directory contains the `sevenz-rust2` 0.28.0 source from
[crates.io](https://crates.io/crates/sevenz-rust2/0.28.0). Its Apache-2.0
license is in `LICENSE`.

CrateZip adds the `deflate64` feature, the decoder dispatch for method
`04 01 09`, and a reader that checks the compressed end and decoded length.
The existing 7z reader still handles stream topology and CRC checks. The patch
can be removed once the pinned upstream version supports Deflate64 decoding.
