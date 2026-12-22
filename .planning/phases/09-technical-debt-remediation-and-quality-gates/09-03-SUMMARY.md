---
phase: technical-debt-remediation-and-quality-gates
plan: "03"
status: complete
completed: 2026-12-20
requirements: [QUAL-02, QUAL-03, QUAL-04, QUAL-05]
---

# CLI, archive core and transactional edit remediation

Shared archive detection, read and write dispatch, selection, input validation, staging and publication now have cohesive boundaries. The existing library exports, CLI compatibility grammar, separate-output edit semantics, encrypted formats, member metadata and cancel/error paths remain covered by the normal public entry points. The shared rollback fix preserves a destination when backup movement succeeds but the subsequent verification fails. Skip reporting counts archive entries without counting implicitly generated directories.

The supplemental same-analyzer CLI/core/edit cluster comparison from 4feab12 to fe4f09f measures 1,333 to 1,305 decisions, mean CC 5.00 to 3.30 and max CC 178 to 15. The full independent gate continues to measure all first-party Rust production. [Cluster receipt](evidence/fe4f09f-core-comparable.json). The 27 scored current cluster files average 9.85, minimum 9.53. `cli_compat.rs` improved 3.90 to 9.68, `edit.rs` 3.96 to 9.68, `lib.rs` 5.29 to 10.00 and `main.rs` 7.20 to 10.00. [Inventory](evidence/fe4f09f-codescene.tsv).

Full local workspace and instrumented headless tests passed 164 and 160 executed tests respectively, with 13 intentional ignores in each. Archive-core production line coverage measured 97.11% on macOS and above 96% on Windows. All explicitly declared instrumented critical floors in both profiles pass. Focused tests cover actual member selection, collision/rollback, symlink traversal, interruption and alternate publication. The pinned upstream format replays passed on macOS, and the native cross-platform test matrix passed at 3e5eeaf.

The remaining absolute mean, MI, LOC, coupling and native CodeScene whole-PR gates remain active in the final remediation plan. This batch met its scoped health, complexity reduction and behavior criteria.
