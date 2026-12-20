---
phase: 09-technical-debt-remediation-and-quality-gates
verified: 2026-12-20T10:51:00Z
status: gaps_found
score: 3/7 must-haves verified
behavior_unverified: 0
overrides_applied: 0
gaps:
  - truth: "All scored files meet the floor and the native CodeScene health gate passes."
    status: failed
    reason: "ac4879a direct inventory mean 9.91, two files at 9.38; the native PR check fails on 27 new files below 10, with three critical and 28 advisory-rule findings."
    artifacts:
      - path: ".planning/phases/09-technical-debt-remediation-and-quality-gates/evidence/ac4879a-codescene.tsv"
      - path: ".planning/phases/09-technical-debt-remediation-and-quality-gates/evidence/ac4879a-codescene-pr-check.json"
    missing: ["Remediate remaining direct and native CodeScene findings with default rules and preserved contracts."]
  - truth: "Comparable production metrics meet the standing complexity, MI, duplication, architecture, LOC and coupling objectives."
    status: failed
    reason: "First-party Rust max complexity 15, decisions 3082, duplication 0 and architecture violations 0 pass. Mean 3.30 and MI 13.41 fail. Physical/logical LOC and module edges 17472/4725/94 exceed release reference 15007/4666/65. Other language mean and MI targets remain open."
    artifacts:
      - path: ".planning/phases/09-technical-debt-remediation-and-quality-gates/evidence/ac4879a-macos-headless.json"
      - path: ".planning/phases/09-technical-debt-remediation-and-quality-gates/evidence/ac4879a-windows-language-metrics.json"
    missing: ["Further genuine consolidation and owner-reviewed reconciliation of any necessary growth, with measured target compliance."]
  - truth: "Overall and critical coverage and native CodeScene changed coverage meet all declared floors."
    status: failed
    reason: "Mac headless 94.51% with all applicable critical floors passing; Windows 93.90% with all instrumented critical floors met; Android 93.93% with Activity 91.76%. Native CodeScene at ac4879a passes the 80% overall threshold with 80.5% and reports 80.2% changed against 95%."
    artifacts:
      - path: ".planning/phases/09-technical-debt-remediation-and-quality-gates/evidence/ac4879a-windows-headless.json"
      - path: ".planning/phases/09-technical-debt-remediation-and-quality-gates/evidence/ac4879a-codescene-coverage-pr-check.json"
    missing: ["Real test coverage of remaining critical and native CodeScene changed lines, including UI and FAR."]
  - truth: "Affected behavior and actual CI and native CodeScene gates pass without weakened scope."
    status: failed
    reason: "Local default/headless suites and prior native matrix passed; the final Windows symbolic-link test, all native platform tests, all native coverage jobs, eight hosted iPad tests and CodeScene submission passed at ac4879a. Real CodeScene health and coverage checks remain failing. Physical iOS and interactive Windows/Linux checks remain open."
    missing: ["Physical Apple-device and interactive Windows/Linux platform acceptance and the remaining real quality gates before required-check activation."]
---

# Phase 9 verification

Phase goal remains open. The initial independent GSD verifier assessed 3/7 must-haves as verified. The latest execution evidence independently confirms the same status, with improved metrics and real native coverage submission. See the [execution record](09-EXECUTION.md) for comparable baseline and platform details.

## Goal achievement

| Requirement | Status | Current evidence |
|---|---|---|
| QUAL-01 Versioned quality policy and inventory | Verified | `QUALITY.md`, original frozen reference, release-derived policy, direct file hashes, pinned analyzers, actual Git comparison. |
| QUAL-02 Direct and native CodeScene | Open | 175 scored files mean 9.91, minimum 9.38; two below floor. Staged safeguard passes over 41 eligible files at 3e5eeaf and the subsequent two one-file test changes, actual-base analysis fails with findings in 65 of 181 eligible files. [Native health result](evidence/ac4879a-codescene-pr-check.json) fails with 27 new files below 10, three critical and 28 advisory findings, 24 files improved. |
| QUAL-03 Complexity and MI | Open | Rust 3,082 decisions, mean CC 3.30, max 15, MI 13.41. Separate pinned language evidence records all maxima at or below 15; some mean and MI targets fail. |
| QUAL-04 Production and native coverage | Open | macOS 94.51% with applicable critical modules above 90%, Windows 93.90% with all instrumented critical floors passed, Android Java 93.93% and Activity 91.76%, iPad simulator 94.0% local and 94.15% hosted. [Native coverage receipt](evidence/ac4879a-codescene-coverage-pr-check.json) passes at 80.5% overall and fails at 80.2% changed. |
| QUAL-05 Duplication, architecture and growth | Open | Zero measured duplicate lines, zero violations of the explicit architecture rule. Rust LOC and detected module coupling exceed the active release-derived limits. |
| QUAL-06 Behavioral and gate acceptance | Open | 164 workspace and 160 instrumented headless tests passed, plus the final native CI matrix, real Android and iPad tests and upstream format replays. The current absolute metric and CodeScene gates fail. |

The remaining verified must-haves are the versioned policy and frozen reference, the direct CodeScene inventory identifying genuine remediation priorities, and the checked-in classic spanned-ZIP fixture verified through actual library entry points. Four broader must-haves remain failing.

## Behavioral and integration evidence

- `cargo fmt --all -- --check` passed. `cargo test --locked --workspace --all-features --no-fail-fast` passed 164 executed tests, 13 intentional ignores, at `fe4f09f`. Pinned Rust 1.99.1 `node scripts/quality/check.mjs --coverage --targets` passed 160 instrumented tests, 13 intentional ignores; the measured quality limits correctly failed. [Full-feature tests](evidence/fe4f09f-default.json) · [Quality results](evidence/fe4f09f-quality.json).
- Quality checker Node fixtures passed positive, negative, invalid input, normalized vendor paths, duplicate-record union and comparable-profile checks. Production JavaScript coverage 98.78%. A separate measured test-source LCOV report covers 209/209 executable lines. [Test-source coverage](evidence/604ce5d-quality-test.info). The workflow generated the same 209/209 test-source coverage on actual Windows CI while preserving the production threshold.
- All four native test jobs and all three native production coverage jobs passed at 624f11b. The final fe4f09f Windows x64 native and coverage jobs passed, including the supplementary symbolic-link capture/restore test. All Windows and macOS instrumented critical modules meet 90%. Actual hosted iPad simulator coverage succeeded at c5b1b0e and 624f11b. The two later hosted runs failed different picker synchronization assertions. The 3e5eeaf run could not find the system Cancel element; the fe4f09f run passed cancellation and failed tapping the disabled destination button after file selection. Commit c8d7dbc reuses the existing enabled/hittable readiness expectation and adds a status assertion. Native submission at those two earlier revisions could not proceed without a valid iPad report. All eight local and all eight hosted final iPad tests passed at ac4879a. [Local result](evidence/ac4879a-ios-local-coverage.json) · [Hosted LCOV](evidence/ac4879a-ci-ios.info).
- CodeScene integration on the actual ac4879a PR revision successfully submitted the union of native, vendor, iPad and JavaScript coverage. The overall gate passed at 80.5% and changed coverage failed at 80.2%. Top unmeasured or uncovered source lines are in desktop browse/create, FAR, Android Activity and CLI compatibility. [Final CI jobs](evidence/ac4879a-ci-jobs.json).
- The Android physical storage paths, real provider, native ZIP workflows and cancellation before publication were verified on adopted/portable microSD. The live UI compression-cancel attempt completed before cancellation. Physical iOS devices were unavailable. macOS desktop extraction passed a native GUI byte-comparison test. Actual Linux ARM64 installed GUI shell extraction and uninstall passed on ac4879a, with unverified interactive picker/drag-and-drop and release packaging. Native Windows GUI and installer acceptance remain unverified.
- Pinned upstream format oracles and security audit passed with the existing seven dependency warnings. Original release and historical references remain preserved.

## Acceptance

The native GitHub checks must actually pass before the authorized remote protection change. Further source remediation, verified critical and changed-line coverage, and owner review of any necessary growth or nontrivial contract-specific policy exception are outstanding. The standing targets and scoring rules remain active. The final hosted iPad and submission jobs passed at ac4879a. The existing main ruleset is active and the native CodeScene coverage status is absent from its required checks. No remote settings were changed. This record identifies the source revision of each receipt.
