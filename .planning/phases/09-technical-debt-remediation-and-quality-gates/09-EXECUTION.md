---
phase: 09
status: executing
branch: quality/phase-9-remediation
pr: 2
---

# Phase 9 execution record

The owner authorized atomic commits on an isolated release-derived branch, publication for real CI, reconciliation of the historical reference for release feature growth and activation of required protections only after passing checks. The working branch is published as [draft PR #2](https://github.com/NamelessSaint8/cratezip/pull/2). `origin/main` remains the actual proposed merge base. The frozen original source reference is preserved in `scripts/quality/reference-883b081.json`.

## Verified comparable measurements

| Measurement | Release reference | Observed improvement | Standing target |
|---|---:|---:|---:|
| CodeScene all scored files mean | 9.03 (113) | 9.91 (175 at 3e5eeaf) | ≥9.75 |
| Minimum CodeScene | 3.22 | 9.38 (two below at 3e5eeaf) | ≥9.50 |
| Vendored score mean / minimum | 9.18 / 3.22 | 9.91 / 9.51 (43) | ≥9.75 / ≥9.50 |
| Rust max CC / functions over 15 | 178 / 43 | 15 / 0 (3e5eeaf) | ≤15 / 0 |
| Rust mean CC | 4.32 | 3.30 (3e5eeaf) | <2 |
| Rust absolute decisions | 3,121 | 3,082 (3e5eeaf) | ≤3,121 |
| Rust mean MI | 12.91 | 13.70 at e0af68f; 13.41 at 3e5eeaf | ≥20 |
| Rust physical / logical LOC | 15,007 / 4,666 | 17,472 / 4,725 (3e5eeaf) | Controlled and reviewed growth |
| Measured duplicated lines | 56 | 0 | 0 |
| Coupling edges / explicit violations | 65 / 0 | 94 / 0 | No unnecessary growth / 0 |
| macOS headless Rust production | 86.91% | 94.51% (10,131/10,720, 3e5eeaf) | ≥80% |
| Windows headless Rust production | 82.31% | 93.70% (10,702/11,422, 3e5eeaf) | ≥80% |
| Archive-core coverage | Prior library floor | 97.11% macOS; 96.64% Windows | ≥90% |
| Quality JavaScript tooling | Unmeasured | 98.78% real Node coverage | ≥95% tooling test line coverage |

All instrumented critical macOS headless modules at 3e5eeaf meet 90% and the stronger non-regression floors, including RAR 93.17% and WIM image 98.60%. Windows-only WIM native sources remain uninstrumented in the macOS profile. The matching Windows x64 profile at 3e5eeaf measured 93.70% overall; WIM capture at 88.41% is the only instrumented critical file below 90%. Native CodeScene coverage submission at 624f11b succeeded and returned failing gates of 78.1% overall and 77.5% changed. [Native coverage result](evidence/624f11b-codescene-coverage-pr-check.json). See [macOS native-headless report](evidence/3e5eeaf-macos-headless.json), [Windows headless report](evidence/3e5eeaf-windows-headless.json), and [direct CodeScene inventory](evidence/3e5eeaf-codescene.tsv). The actual-base CodeScene comparison at 624f11b failed on 66 files with findings across 178 eligible changed files. The final staged comparison from e0af68f to 3e5eeaf passed across 41 eligible changed files, with two stable below-floor files; the direct actual-base CodeScene analysis still failed. Both receipts are preserved. The actual-base review governs the draft PR. The exact 3e5eeaf analysis failed with findings in 65 files across 181 eligible files. The native [CodeScene PR check](https://codescene.io/projects/89507/delta/results/8976856) failed with 27 new files below 10, three critical-rule findings and 28 advisory-rule findings; 24 files improved. The direct and native measurements are separate. [Native receipt](evidence/3e5eeaf-codescene-pr-check.json).

## Implemented batches

- 09-02: Release reconciliation and pinned coverage workflow. JavaScript coverage, Windows/macOS/Linux native and separately instrumented vendored coverage, normalized LCOV artifacts and a lossless union of covered/uncovered executable lines. The GitHub CodeScene CLI rejected a glob and then rejected the `.lcov` suffix; both issues were identified from actual job logs and the merged artifact now uses `.info`. Native submission succeeded at 624f11b and emitted the actual failing coverage gate. The workflow now also submits a distinct measured JavaScript test-file report (209/209 executable lines locally); the stronger independent production test coverage gate remains active. The CI reference retains measured historical limits and tightens demonstrated gains.
- 09-03: Shared archive dispatch, discovery, transactional extraction, CLI switch grammar and edit planning. Public entry points and independent format oracles retained. Fixed a concurrent move/backup verification rollback race that could remove destination contents. Fixed skip-report counts when archive member paths created implicit directory ancestors. Tests exercise real rollback, collision, symlink and cancel paths.
- 09-04: CAB, ISO, SquashFS, WIM reader/writer/restore, RAR, ZIP spans, Android sparse, AR/CPIO, Debian, DMG and other format validation remediation. Vendored 7z reader, writer, decoder, encoder, frame and utility changes preserve the Deflate64 patch and wire format. Independent pinned 7-Zip 26.06, UnRAR 7.30 and age 1.3.1 replays passed. Remaining upstream vendor replacement is unavailable at the pinned release. Cargo Audit 0.23.0 measured zero vulnerabilities and seven existing warnings against the unchanged lockfile. [Audit report](evidence/cargo-audit.json).
- 09-05: Desktop native Dioxus extraction passed byte comparison. Android browse, extract, compress and multipart/stream probe passed on physical tablet with app installs and private data on adopted microSD and test files/captures on portable microSD. Real JaCoCo device coverage reached 90.77% overall (344/379), with archive job 92.96%, document store 97.22%, streams 100% and activity 85.16%. The eight iPad simulator picker and workflow tests passed; Xcode measured 96.25% app summary coverage, and the real unique executable line union measured 94.0%. Physical iOS hardware was unavailable. The real GitHub iPad simulator job at c5b1b0e passed and uploaded 94.15% unique production line coverage on the runner. [Android coverage](evidence/android-device-coverage.json) · [iOS coverage](evidence/ios-simulator-final-coverage.json). Java/Python/JavaScript/FAR/Swift production static profiles are separately measured and checked in CI. [Language metrics](evidence/3e5eeaf-language-metrics.json). The independent AST analyzer cannot parse a conditional-field pattern in the vendor encoder; targeted actual vendor complexity and tests are retained separately.
- 09-06: Direct file inventory, local regression and pinned format replays. Final local full-feature workspace suite passed 164 tests; pinned instrumented headless suite passed 160 tests, each with 13 intentional ignores. Real cross-platform CI on earlier verified branch revisions passed the four native test jobs and three native coverage artifact jobs. The timestamp fixture failure exposed by later Windows CI was corrected with a write-capable file handle. At 624f11b, all four GitHub native test jobs and all three native production coverage jobs passed. Additional platform-specific path and WIM metadata tests passed on Windows x64 at 3e5eeaf. The new Windows symbolic-link round-trip test at 604ce5d targets the final instrumented WIM capture deficit and awaits its real CI run. Phase completion requires the final comparable metrics and real passing native quality and coverage checks, and the current standing targets must remain enforceable.

The two remaining below-floor direct reviews at 3e5eeaf were `mobile/android/test/PipeProvider.java` (required framework override signature) and `scripts/capture-upstream-baseline.py` (overall complexity). Neither has a suppression or modified scoring rule. The user-approved branch protection activation remains pending successful required checks. No public release or store distribution is part of this phase execution.

## Remaining phase gates

The independent Rust gate now meets its reduction in absolute decisions, maximum complexity, zero measured duplication, and explicit architecture compliance. `--targets` makes the remaining mean and MI objectives executable. Physical Rust LOC grew by 2,465, logical LOC by 59, and measured crate-module edges by 29 as responsibilities were separated. The original limits are active, alongside the tighter measured decision, max-complexity, duplication and coverage references. These growth and maintainability gates remain failing; an owner-reviewed architectural rationale and further genuine consolidation are needed.

The separate measured language report records Java mean CC 3.38/MI 21.06, Python 4.00/27.86, JavaScript 1.98/14.02, FAR Rust 3.14/14.52 and Swift 3.93/MI unavailable. All measured maxima are at most 15. Mean complexity and supported maintainability deficits remain open.

Remaining native evidence includes the final Windows ARM64/x64 and Linux/macOS matrix, the iPad CI artifact, final native CodeScene health and coverage status, physical Apple-device smoke, Android activity coverage and native GUI/installer acceptance on Windows/Linux. No branch-protection change is authorized until the real required checks pass.
