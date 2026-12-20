---
phase: 09-technical-debt-remediation-and-quality-gates
verified: 2026-12-20T09:50:48Z
status: gaps_found
score: 3/7 must-haves verified
behavior_unverified: 0
overrides_applied: 0
gaps:
  - truth: "CodeScene project 89507 and the local inventory are reconciled with the actual release-derived source; every scored file is at least 9.50 and new code passes the native 10/10 gate."
    status: failed
    reason: "The latest completed CodeScene PR check (c5b1b0e) failed: 28 new files are below 10.00, three critical-rule violations remain, and the recorded direct inventory has two files below 9.50. The current f558941 check is queued, not a pass."
    artifacts:
      - path: "CodeScene PR check for c5b1b0e"
        issue: "CodeScene Code Health Review (main) is FAILURE; capture-upstream-baseline.py and PipeProvider.java are 9.39."
      - path: ".planning/phases/09-technical-debt-remediation-and-quality-gates/evidence/e0af68f-codescene.tsv"
        issue: "166 scored files average 9.903, but PipeProvider.java and capture-upstream-baseline.py are 9.38."
    missing:
      - "Remediate the two below-floor files and every CodeScene PR-gate violation without suppression or weakened scoring."
      - "Re-run direct inventory and the actual-base CodeScene review on the final head."
  - truth: "Comparable production metrics meet the versioned targets: mean complexity below 2, maximum at most 15, MI at least 20, zero duplication, architecture compliance, and controlled LOC/coupling."
    status: failed
    reason: "The latest first-party Rust static receipt has mean CC 3.30 and mean MI 13.55. Physical/logical LOC and module edges grew to 17,472/4,725/94 from the release-derived 15,007/4,666/65. Other measured production languages also exceed the mean-complexity target or MI floor."
    artifacts:
      - path: ".planning/phases/09-technical-debt-remediation-and-quality-gates/evidence/ddb50fa-static.json"
        issue: "Only max CC 15, no above-15 functions, zero duplicates, and zero architecture violations meet their targets; mean CC and MI do not."
      - path: ".planning/phases/09-technical-debt-remediation-and-quality-gates/evidence/language-metrics.json"
        issue: "Java 3.38, Python 4.02, FAR Rust 3.14, and Swift 3.93 mean CC; JavaScript MI 14.02 and FAR Rust MI 14.52 are below 20."
    missing:
      - "Reduce or explicitly owner-reconcile the failed target metrics while retaining the frozen reference and absolute decision evidence."
      - "Repeat static measurement for the final commit, not only ddb50fa."
  - truth: "Overall production coverage is at least 80%, critical modules at least 90%, and native CodeScene changed coverage at least 95% with explicit platform scope."
    status: failed
    reason: "macOS headless coverage passes, but the last comparable Windows measurement contains critical modules below 90% (including wim_links 0%, wim_restore 50.47%, wim_write/image 48.4%, and archive_publish 72.64%). The current PR has no completed native CodeScene coverage result."
    artifacts:
      - path: ".planning/phases/09-technical-debt-remediation-and-quality-gates/evidence/cabf506-macos-headless.json"
        issue: "94.19% overall and all instrumented critical modules at least 90%, but Windows-only WIM and desktop/native sources are uninstrumented."
      - path: ".planning/phases/09-technical-debt-remediation-and-quality-gates/evidence/872ef1b-windows-headless.json"
        issue: "86.66% overall but several required critical modules are below 90%."
      - path: ".github/workflows/tests.yml"
        issue: "Coverage submission is wired, but final-head jobs remain in progress and the native CodeScene coverage check has not passed."
    missing:
      - "Obtain same-revision Windows/native coverage satisfying every declared critical floor and a passing CodeScene changed-line result of at least 95%."
  - truth: "Affected normal, failure, cancellation, interoperability, device-storage, and native-platform checks pass, and actual CI and CodeScene checks pass without weakened scope."
    status: failed
    reason: "Focused archive and physical Android provider behavior pass, but final-head CI is still in progress. The completed CodeScene failure is for the earlier c5b1b0e head; current f558941 has no passing result. Earlier receipts cannot prove the final PR head."
    artifacts:
      - path: "GitHub Actions run 50609631574"
        issue: "The final-head CrateZip test/coverage jobs were QUEUED or IN_PROGRESS at verification update."
      - path: "CodeScene PR check for c5b1b0e"
        issue: "Completed FAILURE on an earlier draft-PR head; current-head replacement check is pending."
    missing:
      - "Pass the complete actual-head CI/native matrix and both native CodeScene checks before activating branch protection."
---

# Phase 9: Technical Debt Remediation and Quality Gates — Verification Report

**Phase Goal:** Bring CrateZip's production, test and fixture code to the standing engineering quality objectives while preserving archive and platform contracts.
**Verified:** 2026-12-20T09:50:48Z
**Status:** gaps_found
**Re-verification:** No — initial verification

## Goal Achievement

### Observable Truths

| # | Truth | Status | Evidence |
| --- | --- | --- | --- |
| 1 | CodeScene inventory meets the 9.75 mean, 9.50 per-file, and native 10/10 new-code contract on the actual release-derived PR. | ✗ FAILED | Direct `e0af68f` inventory: 166 scored, 9.903 mean, two at 9.38. The latest completed CodeScene PR check (`c5b1b0e`) is **FAILURE**: 28 new files below 10.00 and 3 critical violations; `f558941` is queued and has no passing result. |
| 2 | Comparable production metrics meet the standing complexity, MI, duplication, architecture, LOC, and coupling objectives. | ✗ FAILED | `ddb50fa-static.json`: CC 3.30 (target <2), MI 13.55 (target >=20), 17,472/4,725 LOC and 94 edges versus the 15,007/4,666/65 release reference. Max CC 15, zero duplicates, and zero architecture violations pass. On `f558941`, CI now invokes the absolute Rust and separately measured-language target gates; this does not make the documented deficient measurements compliant. |
| 3 | Overall and critical coverage plus CodeScene changed coverage meet their stated floors on all claimed platforms. | ✗ FAILED | Exact macOS `c5b1b0e` coverage improved to 94.37% (149 headless and 153 all-feature tests; archive core 97.11%). Android physical JaCoCo union is 90.77% overall, but Activity is 85.16%. Windows evidence has multiple critical modules below 90%, and the final PR's native coverage/CodeScene coverage jobs are not complete. |
| 4 | Final normal, failure, cancellation, interoperability, storage, and platform gates pass on the actual source without reduced scope. | ✗ FAILED | The focused ZIP-span test and a final-source physical Android provider probe pass, but the complete current-head CI is still in progress and no passing native CodeScene result exists. Earlier CI runs and older receipts cannot prove final `f558941`. |
| 5 | Quality objectives and frozen references are versioned for contributors. | ✓ VERIFIED | `QUALITY.md`, `scripts/quality/reference-883b081.json`, `scripts/quality/policy.json`, `AGENTS.md`, and the workflow establish and link the frozen/reference policy. |
| 6 | Local CodeScene measurement identifies real 1.0-derived remediation priorities. | ✓ VERIFIED | The direct score inventory contains file hashes/findings; the actual-base analysis records 172 eligible files and 65 files with findings. |
| 7 | A checked-in classic spanned-ZIP fixture exercises real extraction through the instrumented library. | ✓ VERIFIED | `tests/zip_span_infozip.rs` is substantive and its first/later/final-disk extraction test passed directly (1/1 in 0.08s). |

**Score:** 3/7 truths verified (0 present, behavior-unverified)

### Required Artifacts

| Artifact | Expected | Status | Details |
| --- | --- | --- | --- |
| `QUALITY.md` + `scripts/quality/policy.json` + `scripts/quality/check.mjs` | Versioned policy, ratchet, and absolute Rust targets | ✓ VERIFIED | `f558941` adds `--targets`; `checkObjectives()` asserts absolute Rust complexity, MI, duplication, architecture and coverage objectives in addition to non-regression. CI invokes it. |
| `scripts/quality/measure-languages.py` | Separate Java/Python/JavaScript/FAR Rust/Swift production targets | ✓ VERIFIED | Uses pinned analyzers, writes a report, and rejects the supported mean/max/MI target failures; the CI quality job invokes it with `--targets`. |
| `.codescene/custom-quality-gates.json` | `pay_down_tech_debt` configuration | ⚠️ PARTIAL | Present and selects the profile, but its actual PR result is a failure; configuration-as-code/required-check activation is correctly still pending. |
| `.github/workflows/tests.yml` | Native/JavaScript/iOS coverage collection, absolute targets, and CodeScene submission | ⚠️ PARTIAL | `--coverage --targets`, language targets, and artifact merge are wired, but the final-head workflow is unfinished and no successful CodeScene coverage receipt exists. |
| `tests/zip_span_infozip.rs` | Portable extraction/failure fixture | ✓ VERIFIED | Four real tests, including the passing focused extraction check above. |
| Phase-9 evidence receipts | Comparable static, CodeScene, platform and security evidence | ⚠️ PARTIAL | Substantive receipts exist, but the static/direct inventory receipts predate current `f558941` changes. |

### Key Link Verification

| From | To | Via | Status | Details |
| --- | --- | --- | --- | --- |
| `.github/workflows/tests.yml` | `scripts/quality/check.mjs` | `Code quality non-regression` job with `--coverage --targets` | WIRED | The final workflow invokes both the ratchet and absolute Rust checks; current job is QUEUED/IN_PROGRESS. |
| `.github/workflows/tests.yml` | `scripts/quality/measure-languages.py` | pinned separate-language `--targets` job step | WIRED | The measurement script produces `languages.json` and exits nonzero for target failures; final result is pending. |
| `.github/workflows/tests.yml` | CodeScene project 89507 | merged `combined.info` and `cs-coverage check` | PARTIAL | Submission command is present, but no current passing coverage check was available. |
| `scripts/quality/check.mjs` | standing Rust policy targets | `checkReport(..., --targets)` -> `checkObjectives()` | WIRED | `f558941` asserts absolute mean/max complexity, MI, duplication, architecture, production coverage, and every instrumented critical module when `--targets` is passed. |
| `tests/zip_span_infozip.rs` | `src` archive APIs | direct library calls | WIRED | Named focused test executed and passed. |

### Data-Flow Trace (Level 4)

| Artifact | Data Variable / source | Produces Real Data | Status |
| --- | --- | --- | --- |
| CodeScene coverage integration | Downloaded native/headless/iOS LCOV artifacts -> normalized `coverage/combined.info` -> `cs-coverage check` | Yes, by workflow design; final actual-head output unavailable | ⚠️ PENDING |
| Separate production languages | source files -> pinned RCA/Lizard profiles -> `languages.json` -> target-failure exit | Yes, source-profiled by `measure-languages.py`; final CI result unavailable | ⚠️ PENDING |
| ZIP span fixture test | Checked-in multipart fixture -> archive API -> extracted bytes | Yes; direct test asserted successful extraction from all volume selections | ✓ FLOWING |

### Behavioral Spot-Checks

| Behavior | Command | Result | Status |
| --- | --- | --- | --- |
| Classic span opens from first/later/final volume and extracts bytes | `cargo test --locked --no-default-features --test zip_span_infozip infozip_physical_volumes_extract_from_first_later_and_final_disk -- --exact` | 1 passed, 0 failed, 0.08s | ✓ PASS |
| Android provider input/staging/cancellation | Physical final-source JaCoCo/provider probe | Passed; union 344/379 (90.77%), ArchiveJob 92.96%, MobileStreams 100%, DocumentStore 97.22%, Activity 85.16% | ✓ PASS (coverage deficit remains visible) |
| Actual PR quality/coverage matrix | GitHub run for `f558941` | Jobs QUEUED/IN_PROGRESS at report update | ? PENDING |

### Probe Execution

**SKIPPED:** no Phase-9 probe script is declared or present under `scripts/*/tests/probe-*.sh`.

### Requirements Coverage

| Requirement | Source Plan | Status | Evidence |
| --- | --- | --- | --- |
| QUAL-01 | 09-01, 09-02, 09-06 | ✓ SATISFIED | Versioned policy, frozen reference, direct inventories and evidence exist. |
| QUAL-02 | 09-03 through 09-06 | ✗ BLOCKED | Actual CodeScene PR health fails; two direct scored files below 9.50 and 28 new files below 10.00. |
| QUAL-03 | 09-03 through 09-06 | ✗ BLOCKED | Rust and other language profiles miss mean-complexity and/or MI objectives; `f558941` now correctly enforces the standing targets in CI. |
| QUAL-04 | 09-01 through 09-06 | ✗ BLOCKED | macOS and physical Android evidence improved, but Windows critical coverage and current CodeScene changed coverage have not met the contract. |
| QUAL-05 | 09-02 through 09-06 | ✗ BLOCKED | Duplication/architecture pass, but LOC and coupling grew. The corrected target gate will prevent mischaracterizing a non-regression pass as compliance. |
| QUAL-06 | 09-01, 09-02, 09-05, 09-06 | ✗ BLOCKED | Focused behavior succeeds, but current CI is unfinished and CodeScene health fails. |

### Anti-Patterns Found

| File / evidence | Pattern | Severity | Impact |
| --- | --- | --- | --- |
| CodeScene PR check `c5b1b0e` | 28 new files below native 10/10; 3 critical-rule violations | 🛑 Blocker | The required CodeScene gate is not passing. |
| `ddb50fa-static.json` | Stale for the final head (`ddb50fa` -> `f558941` includes policy/workflow/iOS/target-gate source) | ⚠️ Warning | Must not be used as final-head evidence. |

No unreferenced `TBD`, `FIXME`, or `XXX` marker was found in source files changed after the static receipt. This limited scan does not replace the failed external quality gate.

## Gaps Summary

Phase 9 has delivered useful remediation and test infrastructure, but its goal is not achieved. `f558941` corrects an important enforcement gap: CI now runs absolute Rust objectives and separate pinned language objectives as well as ratchets. It does not change the documented failing mean-complexity, MI, LOC, coupling, CodeScene, Windows critical-coverage, or final native/CodeScene-status facts. The decisive completed CodeScene Health Review on the earlier `c5b1b0e` head failed; the current replacement run is still pending.

There are no later milestone phases to which these gaps can be deferred. This is an **Escalation Gate**: retain the branch protections as pending and remediate/re-measure before re-verification.

_Verified: 2026-12-20T09:50:48Z_
_Verifier: the agent (gsd-verifier)_

## Final local source verification

At `624f11b6da4cef522678df1138df6af1e0ea69b2`, formatted workspace all-feature tests passed 156/156 executed with 13 intentional ignores. Pinned instrumented headless tests passed 152/152 executed with 13 intentional ignores. The exact report measured 94.48% macOS production coverage, 97.11% archive-core coverage, RAR 93.17% and WIM image 98.60%. All applicable macOS critical floors pass. The quality gate fails the stronger MI, physical/logical LOC and coupling ratchets plus the standing mean CC and MI targets. The inventory checked 190 source candidates, scored 172, mean 9.90 and minimum 9.38 in two files. Actual-base analysis failed with findings in 66 files; the staged comparison also failed with findings in three files. See the exact dated receipts in `evidence/`. Windows CI exposed a timestamp test handle permission failure; the fixture now opens with write-attribute access. The final native check remains required.
