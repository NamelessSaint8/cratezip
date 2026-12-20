---
phase: technical-debt-remediation-and-quality-gates
plan: "01"
status: complete
completed: 2026-12-20
requirements: [QUAL-01, QUAL-04, QUAL-06]
---

# First remediation batch

Applied the Intake quality targets in the canonical `QUALITY.md`, linked the three agent instruction files, reused PR #1's pinned independent checker, CI, historical ratchet and CodeScene Configuration as code. The checker now recognizes both historical and current Rust crate names, identifies the CLI adapter layer and checks logical as well as physical LOC. An isolated replay of the original frozen source passed. A deliberately tighter isolated reference failed all eight expected global checks. The current source still fails the frozen reference, and the new measured baseline is retained as evidence pending owner-reviewed reconciliation rather than changing existing thresholds.

The CodeScene inventories and [comparable local measurements](09-LOCAL-MEASUREMENTS.json) retain hashes and the exact scope. The native project overall score is 8.71 and hotspot score 7.88; cloud hotspot and goal queries returned empty results. The direct review includes the maintained tree and vendor dependency.

## Comparable results

| Metric | Before | After | Standing target |
| --- | ---: | ---: | ---: |
| First-party Code Health mean | 8.99 (85) | 9.01 (86, including the new quality checker) | ≥9.75 |
| First-party minimum | 3.90 | 3.90 | ≥9.50 |
| First-party files below 9.50 | 46 | 45 | 0 |
| All scored files including vendor mean | 9.03 (113) | 9.06 (114) | ≥9.75 |
| All scored files including vendor minimum | 3.22 | 3.22 | ≥9.50 |
| Rust mean CC | 4.34 | 4.32 | <2 |
| Rust decisions | 3,125 | 3,121 | Decreasing |
| Rust maximum CC / functions above 15 | 178 / 44 | 178 / 43 | ≤15 / 0 |
| Rust mean MI | 12.93 | 12.91 | ≥20, then ≥25, then >30 |
| Rust physical / logical LOC | 14,985 / 4,665 | 15,007 / 4,666 | Controlled, reviewed changes |
| Duplicate lines | 56 | 56 | 0 |
| Detected module edges / violations | 65 / 0 | 65 / 0 | No unnecessary growth / 0 |
| macOS headless production line coverage | 86.88% (8,024/9,236) | 86.91% (8,037/9,247) | ≥80% |
| ZIP span Code Health | 8.60 | 10.00 | ≥9.50 |
| ZIP span independent maximum CC | 36 | 13 | ≤15 |
| ZIP span macOS headless coverage | 95.20% (218/229) | 96.25% (231/240) | ≥90% |

The original detector reported 60 module edges before the crate-name correction. Re-running the original source with the corrected detector yields 65, which is the comparable reference above. The ZIP span change introduces a typed end record and cohesive directory/member normalization while removing duplicate decisions via array containment and single selection logic. It adds 22 measured physical lines and one logical line, and aggregate MI falls by 0.02 (within the original 0.1-point tolerance). The increase is recorded for owner review of any reference adjustment. The CodeScene result removes all reported smells, with real decision reduction and maximum complexity below 15. The source changed files were reviewed before and after: ZIP span test 9.54 → 9.54, quality checker 10.00 → 10.00.

The new checked-in Info-ZIP fixture exercises three volume selections, inspect/test/extract through the library and CLI, byte equality, missing and truncated parts, and occupied destination integrity without an external tool on the test host. The independently generated Info-ZIP replay still passes. Classic ZIP64 spans and classic split writes remain unsupported in the existing format matrix.

## Verification

| Command / check | Result |
| --- | --- |
| `cargo fmt --all -- --check` | Pass |
| `cargo test --locked --no-default-features` (baseline, Rust 1.95) | 92 passed, 13 ignored |
| `cargo test --locked --no-default-features --test zip_span_infozip` | 3 passed, independent oracle ignored by default |
| `cargo test --locked --no-default-features --test zip_span_infozip phase2_classic_span_oracle_acceptance -- --ignored --exact --nocapture` | 1 passed, independent Info-ZIP 3.0 list/test/extract and rollback |
| `cargo test --locked` (Rust 1.95, macOS) | 94 passed, 13 ignored |
| `RUSTUP_TOOLCHAIN=1.99.1 node scripts/quality/check.mjs --measure --coverage` (with pinned tools on PATH, macOS ARM64) | 94 passed, 13 ignored; coverage profile measured |
| `node scripts/quality/check.mjs` against isolated `883b081` source (pinned tools on PATH) | Pass |
| Same checker against isolated deliberately tightened policy | Fail as expected, 8 global check messages |
| Same checker against current working tree | Fail, previously accumulated debt against the old frozen reference |
| CodeHealth Git safeguard | Issues found, 11 eligible files checked. ZIP span improved; pre-existing edits to `src/lib.rs`, `src/desktop.rs`, `src/cli_compat.rs`, and `src/edit.rs` degraded |
| CodeHealth actual-base change-set review (`origin/main`) | Failed, 117 eligible files checked, including accumulated compatibility and vendor changes. ZIP span improved. |
| PR #1 native CodeScene gates | Health passed, coverage failed (58% overall, 0% changed), integration submission and native test matrix passed on the old base |

## Open quality work

Mac ARM64 instrumented headless coverage is distinct from the existing frozen Windows x64 profile. Current Mac critical gap examples include `split` at 89.71%, `dmg_encrypted` at 88.39%, archive overwrite at 80.50%, WIM reader at 83.53%, WIM writer at 86.76%, WIM restore at 76.81%, 7z module at 71.30%, and CLI compatibility at 83.91%. Desktop, Mac services, iOS bridge and Windows-specific sources are absent from this headless coverage profile. Plan 09-02 establishes matching Windows and additional coverage evidence and resolves the integration/source-base mismatch. Plans 09-03 through 09-06 continue measured debt remediation. Vendor `reader.rs` at 3.22 is the lowest scored file across both inventories, and upgrading the patched upstream dependency is a priority. No remote mutation or commit was performed. The real Windows, Linux, Android and iOS runs on the modified tree remain pending.
