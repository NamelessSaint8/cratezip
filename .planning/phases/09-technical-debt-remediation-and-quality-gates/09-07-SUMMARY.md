---
phase: technical-debt-remediation-and-quality-gates
plan: "07"
status: complete
completed: 2026-12-22
requirements: [QUAL-03, QUAL-04, QUAL-05, QUAL-06]
---

# Qualified WIM decoder integration

The bounded pinned decoder replaces redundant CrateZip metadata and resource validation through shared implementations. The existing extraction worker and queue, archive interfaces, metadata correctness and private decoder Rust 1.77 minimum are preserved. Combined production size falls by 111 physical lines and 360 logical lines. Combined decisions fall by 104. The exact owner-approved vendor and tooling references are enforced through the existing required jobs. [Local qualification](evidence/d523358-wim-local-receipt.json).

The integrated release build extracts five measured archive workloads 27.64% to 62.18% faster. Many-file LZX improves 33.98%. Independent 7-Zip and wimlib verify the extracted bytes and archive round trip, and the damaged archive fails before publication. [Performance](evidence/d523358-wim-performance.json) · [Interoperability](evidence/d523358-wim-interoperability.json).

All 14 checks pass on exact revision `699e044`. The hosted Windows first-party coverage is 10412/10746 (96.89%), and the native decoder union covers 2164/2178 (99.36%). Each relocated metadata file retains 100%. The pinned static profiles, 71 first-party Rust hashes, 21 decoder Rust hashes and all 5 additional language profiles agree across the local and hosted builds. Native CodeScene passes 6 health gates, with 96.8% overall coverage and 98.5% coverage on changed code. The direct inventory scores 236 files at mean 9.97093, with zero yellow or red. [Exact hosted run](https://github.com/NamelessSaint8/cratezip/actions/runs/51008911378) · [Native CodeScene analysis](https://codescene.io/projects/89507/delta/results/9002794).

GitHub merged [PR #3](https://github.com/NamelessSaint8/cratezip/pull/3) into protected `main` at `02ad72563c4a27a5446e1e72f3cc29e649dc1e06` after all checks passed. The merge tree matches the tested PR head. The existing seven required contexts remained enforced with no bypass actors. [Hosted receipt](evidence/699e044-wim-hosted-receipt.json).
