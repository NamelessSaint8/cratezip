# CrateZip patch

This directory contains the published `burnout-wim` 3.4.1 source from
[crates.io](https://crates.io/crates/burnout-wim/3.4.1). The original crate archive
SHA-256 is `d5cb37a45c1bf7804a4e528714008ac549cf7fa8b988fe252c49fea2673a197a`,
matching CrateZip's registry lockfile entry. The exact upstream Git revision is
[`9064f205f804e8c5e43bb8c73ad3740b0d059d3d`](https://github.com/Stiven-Gjekaj/burnout/tree/9064f205f804e8c5e43bb8c73ad3740b0d059d3d/crates/burnout-wim).
The MIT license from that revision is preserved in `LICENSE` (Git blob
`8209576098b0408959645506020cf461dbea4090`). The upstream LZMS port attribution
and relicensing permission remain in its original source files. The packaged
WIM fixtures are synthetic and their generator is `tests/data/make.sh`.

The Phase 9 local patch is intended to provide bounded resource decoding and
verified chunk index reuse while preserving archive wire formats and the
existing public reader behavior. The patch is eligible for removal when the
upstream decoder offers equivalent checked allocation, resource validation,
stream completion and interoperability guarantees.


The local SHA-1 interface delegates to the already root-locked
[`sha1` 0.10.7](https://crates.io/crates/sha1/0.10.7) from RustCrypto.
Its published crate SHA-256 is
`a978451301f4db1d02937a4ab3ccce137717b81826e79b7d49ffe3244a13c3b8`;
the package's VCS metadata identifies revision
`0b32162344ab2bbc3749889370927ae49137d4ae`. CrateZip distributes this
dual-licensed dependency under Apache-2.0. Its published LICENSE-APACHE
SHA-256 is `a9040321c3712d8fd0b09cf52b17445de04a23a10165049ae187cd39e5c86be5`.
Both bundled Apache-2.0 license files have identical words to that license;
the upstream copyright attributions are carried in CrateZip's NOTICE.
The WIM format's SHA-1 wire digests and the checked streaming byte count
are unchanged.
