---
phase: 09-technical-debt-remediation-and-quality-gates
verified: 2026-12-20T17:16:00Z
status: gaps_found
score: 4/7 must-haves verified
behavior_unverified: 3
overrides_applied: 0
gaps:
  - truth: "All scored files meet the floor and the native CodeScene health gate passes."
    status: failed
    reason: "7d8aadb direct inventory mean 9.96, one file at 9.38. The native PR check fails on eight new files below 10, with zero critical and nine advisory-rule files."
    artifacts:
      - path: ".planning/phases/09-technical-debt-remediation-and-quality-gates/evidence/7d8aadb-codescene.tsv"
      - path: ".planning/phases/09-technical-debt-remediation-and-quality-gates/evidence/7d8aadb-codescene-pr-check.json"
    missing: ["Owner review of the exact release and platform signature exceptions, then reverify the native check and full direct inventory."]
  - truth: "Comparable production metrics meet the standing complexity, MI, duplication, architecture, LOC and coupling objectives."
    status: failed
    reason: "First-party Rust max complexity 15, decisions 3023, duplication 0 and architecture violations 0 pass. Mean 3.23 and MI 13.65 fail. Physical/logical LOC and module edges 17445/4676/98 exceed release reference 15007/4666/65. Java, Python and Swift mean complexity targets remain open."
    artifacts:
      - path: ".planning/phases/09-technical-debt-remediation-and-quality-gates/evidence/d93e2d4-macos-headless.json"
      - path: ".planning/phases/09-technical-debt-remediation-and-quality-gates/evidence/d93e2d4-language-metrics.json"
    missing: ["Further genuine consolidation and owner-reviewed reconciliation of any necessary growth, with measured target compliance."]
  - truth: "Affected behavior and actual CI and native CodeScene gates pass without weakened scope."
    status: failed
    reason: "Local final full/headless tests passed 209/191. Native Windows ARM64 library and FAR tests passed 59/3. Windows and Linux installed GUI extraction, picker and archive creation workflows passed. Physical Apple-device smoke and native Windows/Linux drag delivery are still unverified. Real CodeScene health and structural checks remain failing."
    missing: ["Physical Apple-device smoke when available, real Windows/Linux drag delivery, and remaining quality gates before required-check activation."]
---

# Phase 9 verification

Phase goal remains open. The initial independent GSD verifier assessed 3/7 must-haves as verified. The follow-up evidence verifies a fourth must-have through the passing native CodeScene overall and changed-line coverage gates at `6e8162d` and `9c16c17`. The final exact `7d8aadb` candidate passed the same native coverage gates and all hosted platform coverage/test jobs. See the [execution record](09-EXECUTION.md) for comparable baseline and platform details.

## Goal achievement

| Requirement | Status | Current evidence |
|---|---|---|
| QUAL-01 Versioned quality policy and inventory | Verified | `QUALITY.md`, original frozen reference, release-derived policy, direct file hashes, pinned analyzers, actual Git comparison. |
| QUAL-02 Direct and native CodeScene | Open | 194 scored files mean 9.96, minimum 9.38 in the Android test provider. The actual-base safeguard at `7d8aadb` reports findings in 46 of 201 eligible files. [Native health result](evidence/7d8aadb-codescene-pr-check.json) fails for eight new files below 10 and nine advisory files, with zero critical findings and 26 improved files. |
| QUAL-03 Complexity and MI | Open | Rust 3,023 decisions, mean CC 3.23, max 15, MI 13.65. Java 3.02, Python 3.25 and Swift 3.60 remain above the mean target. JavaScript and FAR Rust meet all applicable absolute CC and MI targets. |
| QUAL-04 Production and native coverage | Verified at `7d8aadb` | Actual CodeScene coverage passed overall 96.0% and changed 96.5%. Windows x64 headless 95.85%, local macOS headless 96.90%, physical/emulated Android Java 97.64%, iPad simulator 94.03% hosted and 93.93% local. Every applicable critical floor passed. [Native coverage receipt](evidence/7d8aadb-codescene-coverage-pr-check.json). |
| QUAL-05 Duplication, architecture and growth | Open | Zero measured duplicate lines, zero violations of the explicit architecture rule. Rust PLOC/LLOC 17,445/4,676 and 98 detected edges exceed the active release-derived limits. |
| QUAL-06 Behavioral and gate acceptance | Open | Final local full-feature and instrumented headless tests passed 209/191. Native Windows and Linux installer/GUI and library evidence is recorded. Physical Apple-device smoke and native Windows/Linux drag delivery remain unverified, along with actual quality gates. |

The verified must-haves include the versioned policy and frozen reference, the direct CodeScene inventory, the checked-in classic spanned-ZIP fixture verified through normal library entry points, and actual coverage gate acceptance at `7d8aadb`. Three broader must-haves remain failing.

## Earlier behavioral and integration evidence

- `cargo fmt --all -- --check` passed. `cargo test --locked --workspace --all-features --no-fail-fast` passed 164 executed tests, 13 intentional ignores, at `fe4f09f`. Pinned Rust 1.99.1 `node scripts/quality/check.mjs --coverage --targets` passed 160 instrumented tests, 13 intentional ignores; the measured quality limits correctly failed. [Full-feature tests](evidence/fe4f09f-default.json) · [Quality results](evidence/fe4f09f-quality.json).
- Quality checker Node fixtures passed positive, negative, invalid input, normalized vendor paths, duplicate-record union and comparable-profile checks. Production JavaScript coverage 98.78%. A separate measured test-source LCOV report covers 209/209 executable lines. [Test-source coverage](evidence/604ce5d-quality-test.info). The workflow generated the same 209/209 test-source coverage on actual Windows CI while preserving the production threshold.
- All four native test jobs and all three native production coverage jobs passed at 624f11b. The final fe4f09f Windows x64 native and coverage jobs passed, including the supplementary symbolic-link capture/restore test. All Windows and macOS instrumented critical modules meet 90%. Actual hosted iPad simulator coverage succeeded at c5b1b0e and 624f11b. The two later hosted runs failed different picker synchronization assertions. The 3e5eeaf run could not find the system Cancel element; the fe4f09f run passed cancellation and failed tapping the disabled destination button after file selection. Commit c8d7dbc reuses the existing enabled/hittable readiness expectation and adds a status assertion. Native submission at those two earlier revisions could not proceed without a valid iPad report. All eight local and all eight hosted final iPad tests passed at ac4879a. [Local result](evidence/ac4879a-ios-local-coverage.json) · [Hosted LCOV](evidence/ac4879a-ci-ios.info).
- CodeScene integration on the actual ac4879a PR revision successfully submitted the union of native, vendor, iPad and JavaScript coverage. The overall gate passed at 80.5% and changed coverage failed at 80.2%. Top unmeasured or uncovered source lines are in desktop browse/create, FAR, Android Activity and CLI compatibility. [Final CI jobs](evidence/ac4879a-ci-jobs.json).
- The Android physical storage paths, real provider, native ZIP workflows and cancellation before publication were verified on adopted/portable microSD. The live UI compression-cancel attempt completed before cancellation. Physical iOS devices were unavailable. macOS desktop extraction passed a native GUI byte-comparison test. Actual Linux ARM64 installed GUI shell extraction and uninstall passed on ac4879a, with unverified interactive picker/drag-and-drop and release packaging. Native Windows GUI and installer acceptance remain unverified.
- Pinned upstream format oracles and security audit passed with the existing seven dependency warnings. Original release and historical references remain preserved.

## Follow-up platform and integrity evidence

- At `d93e2d4`, all 209 full-feature and 191 instrumented headless tests passed with 13 intentional ignores each. `cargo fmt --all -- --check`, seven Node quality tests and three Python language-ratchet tests passed. CodeScene direct ratings of the new CLI, NSIS and coverage-normalizer source changes are 10.00. [Full tests](evidence/d93e2d4-full-tests.json) · [Headless tests](evidence/d93e2d4-headless-tests.json) · [Pinned macOS coverage](evidence/d93e2d4-macos-headless.json).
- Full native Rust workspace coverage now retains actual executed source records previously omitted by LLVM's default filename filter. The 18 mounted desktop tests passed, with 671/678 executed source lines covered. The strict independent production AST mask and vendor coverage scope remain in place. [Desktop test coverage](evidence/7a3ba9b-desktop-ui-tests.info).
- NSIS fixtures were generated using MakeNSIS 3.08, with independent pinned 7-Zip 26.06 byte comparisons and actual corruption/duplicate/size-limit failures. A genuine unsupported compression combination previously published compressed bytes as extracted data and now fails closed. NSIS reader production coverage reached 105/108 (97.22%). CLI normal-entry regression coverage reached 611/626 (97.60%), parser 230/231 and three supporting parser/source modules at 100%.
- Native Windows 11 ARM64 UTM library tests passed 59 with one expected ignore, and FAR exported ABI tests passed all three. Installer installation, registered extraction shell action, CLI listing, uninstall and preservation of the user's original installation passed. Native Windows and Linux ARM64 desktop file-picker opening, ZIP integrity testing, extraction, native save and 7z creation restored identical bytes. [Windows native](evidence/62d22a7-windows-native.json) · [Windows desktop receipt](evidence/edc3e76-windows-ui-verification.txt) · [Linux native](evidence/62d22a7-linux-native.json) · [Linux desktop receipt](evidence/10b9ae2-linux-native.json).
- The genuine Android JaCoCo converter and six negative report-validation tests cover all 47 converter executable lines. Replaying the converter under instrumentation produced byte-identical LCOV to the actual Android report. [Converter evidence](evidence/df5cfc6-jacoco-converter.info). Five real iOS Rust C ABI tests cover 69/70 unique executable lines and preserve all five exports, verified by the iOS simulator release build and Swift link. [ABI evidence](evidence/d93e2d4-ios-rust-abi.json). All 24 actual pinned external interoperability test invocations passed under local workspace instrumentation. The measured native workspace/test line profile increased from 17,409/19,776 to 19,242/19,776. [Oracle evidence](evidence/6e8162d-native-oracle-coverage.json).
- Physical Android package/private data paths were confirmed on adopted microSD and test data/captures on portable microSD. Physical and emulated production coverage reached 373/382 (97.64%), with all critical classes above 90%. All eight iPad simulator tests passed with 325/346 (93.93%) unique local Swift executable lines hit. The owner deferred physical iOS smoke while hardware is unavailable. [Android device](evidence/5373ddc-android-device.json) · [Android emulator](evidence/5373ddc-android-emulator.json) · [iPad simulator](evidence/4460dfb-ios-simulator.json).

## Acceptance

The latest local exact source `d93e2d4` preserves the frozen historical limits and all standing objectives. The JavaScript normalized workspace source selector required a measured reference adjustment for twelve additional production lines, two decisions and MI 23.06 to 22.38, with mean CC improving from 1.83 to 1.81. The new production scope retains actual test and zero-hit source records. The prior language evidence remains available and the change is visible for owner review in the draft PR. Windows and macOS overall floors were tightened to 95.83% and 96.89%, and the Windows WIM restore floor remains 98.90%.

All four native test jobs, three native coverage jobs, Android, iPad, Python tooling and native CodeScene submission passed on the exact `6e8162d`, `9c16c17` and final `7d8aadb` revisions. The structurally failing independent quality check and native CodeScene contract findings prevented overall quality acceptance. The exact required contract exceptions listed in the execution record are awaiting owner review. Native Windows and Linux drag-and-drop has not been verified by actual delivery. Physical Apple-device smoke is deferred. The original quality gates remain active and the protected-branch settings are unchanged. The owner authorized required-check activation conditional on passing actual checks. The actual final source CI run [50653724532](https://github.com/NamelessSaint8/cratezip/actions/runs/50653724532) completed with both CodeScene coverage thresholds passing. [Complete job receipt](evidence/7d8aadb-ci-jobs.json). The Android synchronization change passed four consecutive actual local emulator invocations and the same-head hosted probe and converter. An additional real system-picker synchronization fix passed all eight local iPad simulator tests at `374a405`. The Linux hosted oracle suite passed all 24 tests at `d93e2d4`, and the Windows production coverage measured 95.85%.
