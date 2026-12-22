---
phase: technical-debt-remediation-and-quality-gates
plan: "04"
status: complete
completed: 2026-12-20
requirements: [QUAL-02, QUAL-03, QUAL-04, QUAL-05]
---

# Archive format and metadata remediation

Refactored archive format readers, writers, split streams and WIM metadata/capture/restore at their protocol and platform boundaries. Kept bounds, resource validation, CRC/length verification, staging, data-loss protection, encryption and independent source fixtures. The patched sevenz-rust2 dependency retains the required Deflate64 behavior and its original provenance. Direct vendor scores now average 9.91 with minimum 9.51; the previously lowest reader scored 3.22. All changed scored format source files meet the 9.50 floor. Representative direct scores increased from 6.27 to 10.00 for WIM image, 7.32 to 10.00 for CAB, 8.02 to 10.00 for ISO and 8.22 to 10.00 for RAR. [Current direct inventory](evidence/fe4f09f-codescene.tsv).

The matching macOS headless profile at fe4f09f has 94.51% production coverage with every applicable critical floor passing. The actual Windows x64 profile reached 93.90% production coverage (10,725/11,422) and WIM capture reached 99.39%, with no instrumented critical source below 90%. Verified native tests exercise NTFS alternate streams, hard links, protected DACL and relative symbolic-link capture/restoration. [Windows report](evidence/fe4f09f-windows-headless.json). The matching macOS and Windows native source reports and cross-platform Rust regression suites include actual archive operations. The independent 7-Zip 26.06, UnRAR 7.30 and age 1.3.1 replays passed on macOS; the 17-case format oracle and advertised capability inventory retained their behavior. Full-feature local and instrumented tests passed, and all native coverage job artifacts at fe4f09f were generated successfully.

Cargo Audit 0.23.0 reported zero vulnerabilities and seven inherited transitive dependency warnings with the unchanged lockfile. [Audit receipt](evidence/cargo-audit.json). The pinned upstream release cannot retire the local Deflate64 patch; targeted vendor code analysis and actual vendor format tests remain recorded. Unsupported parity cases remain tracked in the existing matrix. Standing whole-PR CodeScene, absolute mean/MI and checked growth gates are still open in 09-06.
