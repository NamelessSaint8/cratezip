# CrateZip patch

This directory contains the `sevenz-rust2` 0.28.0 source from
[crates.io](https://crates.io/crates/sevenz-rust2/0.28.0). Its Apache-2.0
license is in `LICENSE`.

CrateZip adds the `deflate64` feature, the decoder dispatch for method
`04 01 09`, and a reader that checks the compressed end and decoded length.
The 7z reader still handles stream topology and CRC checks.

Phase 9 also consolidates reader header and coder graph validation, writer
stream accounting and raw block publication, codec framing, and utility
traversal. Public archive APIs and the upstream archive wire format are
retained. Regression checks include the vendored unit tests, optional native
codec round trips, and byte-level interoperability with 7-Zip 26.06.

The latest upstream version inspected during Phase 9 was 0.28.0. It does not
include the required Deflate64 decoder, so the local fork is still necessary.
Retiring it requires an upstream version with equivalent decoding and archive
validation and a successful independent compatibility replay.
