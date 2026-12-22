---
phase: technical-debt-remediation-and-quality-gates
plan: "06"
status: complete
completed: 2026-12-22
requirements: [QUAL-01, QUAL-02, QUAL-03, QUAL-04, QUAL-05, QUAL-06]
---

# First-party quality and protected merge

The owner-approved first-party profile measures 2,828 decisions across 1,417 functions (mean 2.995765702), maximum 15, 17,214 physical and 4,482 logical production lines, 91 detected edges and corrected MI 14.71. Duplicate lines and explicit architecture violations both measure zero. The Rust MI milestones and complexity stretch goal remain recorded for continued improvement. Local full and instrumented headless suites pass 292 and 271 tests, respectively. The last production batch preserves independently verified archive outputs and improves mixed initramfs listing, integrity testing and manifest medians by 37.93%, 43.33% and 22.74%. [Windows report](evidence/b2e665c-windows-headless.json) · [Language profiles](evidence/b2e665c-ci-language-metrics.json) · [Performance replay](evidence/2848484-performance.json).

Exact revision `b2e665c` passes all 14 checks on attempt 1, including all four native test jobs, three native production coverage jobs, the structural check, Python tooling, Android, hosted iPad and both native CodeScene checks. The eleven simulator picker and workflow tests and coverage conversion complete in 16m 19s. macOS headless production coverage is 97.99%, Windows 96.94%, Android 99.18%, and iPad Swift 334/349 (95.70%). All 72 Windows Rust source hashes match the exact Git blobs after line-ending normalization, and all five additional language profiles match the local pinned results. [Hosted run 51000570038](https://github.com/NamelessSaint8/cratezip/actions/runs/51000570038).

Native CodeScene passes six health gates with 26 improved files and 15 previously approved contract suppressions. Native coverage is 96.8% overall and 97.2% for new and changed code. The direct inventory scores 206 of 231 files at mean 9.96670, with zero yellow or red. The previously approved Android framework override retains its 9.38 score. [CodeScene analysis 9002216](https://codescene.io/projects/89507/delta/results/9002216) · [Direct inventory](evidence/b2e665c-codescene.tsv).

GitHub merged [PR #2](https://github.com/NamelessSaint8/cratezip/pull/2) into `main` at `12a7ff4bbc975324bb003aac7da9da3da9311367` after all checks passed. The merge tree equals the tested candidate tree. Main ruleset 30025902 remains active with seven required contexts and zero bypass actors. [Hosted receipt](evidence/b2e665c-hosted-receipt.json).

The exact candidate also passes all six physical iPad picker tests, with byte-identical inputs and independently verified split extraction and ZIP creation. [Physical iPad receipt](evidence/b2e665c-physical-ipad-receipt.json).

The pinned WIM dependency candidate remains isolated under plan 09-07. Its independent structural acceptance and integration against the merged main tree are pending.
