# Phase 9 structural target assessment

Date: 2026-12-22

The owner requested an evaluation of the three remaining first-party Rust merge-gate failures. The assessment compares the exact 1.0-derived `1e282696` reference with the protected `0ecb729` source, including the qualified source `2848484`. The isolated WIM assessment compares pristine `93c59ed` with qualified `46d79e4` and evidence `7b49b6e`. All measurements use the pinned analyzer and production AST scope. [Measured evidence](evidence/0ecb729-structural-target-assessment.json).

## First-party Rust evidence

| Measurement | Release-derived reference | Current | Change |
| --- | ---: | ---: | ---: |
| Physical production lines | 15,007 | 17,214 | +14.71% |
| Logical production lines | 4,666 | 4,482 | −3.94% |
| Actual decisions | 3,121 | 2,828 | −9.39% |
| Functions and closures | 940 | 1,417 | +50.74% |
| Exact mean complexity | 4.32021 | 2.99577 | −30.66% |
| Maximum complexity | 178 | 15 | −163 |
| Functions above 15 | 43 | 0 | −43 |
| Physical lines per function | 15.96 | 12.15 | −23.91% |
| Logical lines per function | 4.96 | 3.16 | −36.28% |
| Detected top-level module edges | 65 | 91 | +26 |
| Explicit architecture violations | 0 | 0 | 0 |
| Masked whole-file MI | 12.91 | 14.02 | +1.11 |
| Corrected production-only whole-file MI | 13.01 | 14.71 | +1.70 |

The raw physical increase is real and should remain visible. Its composition supports a measured reference reconciliation. The shared archive core adds 565 physical lines and removes four logical lines. `lib.rs` moves from 1,811 physical lines, 363 logical lines and maximum CC64 to 292 physical lines, 12 logical lines and maximum CC6. The extracted archive modules now own the individual responsibilities. The CLI adds 439 physical lines while removing 25 logical lines, and editing adds 288 physical lines while removing 21 logical lines. WIM and desktop increase physical lines by 463 and 400 respectively, with one logical line added in each. In total these five groups account for 2,155 of the 2,207 added physical lines and remove 48 logical lines. Additional security, compatibility and platform behavior must stay intact.

The detected graph changes from 40 to 54 top-level modules. Nineteen of the 26 net additional edges are within existing natural subsystems. Cross-subsystem edges are 45→52 and the distinct directed subsystem-pair count stays at 15. The actual pair membership changes, including WIM moving from an editing dependency to shared archive path validation. The `lib` module's outgoing edge count falls 27→15 as the archive reader and writer own the format dispatch. The archive opening module has 19 detected dependencies, consistent with the explicit supported-format catalogue. These count differences require review when they change, and the existing explicit architecture rule reports zero violations. The proposed raw cap retains every detected edge, with no allowance for unexplained growth.

## Maintainability Index measurement defect

The pinned Rust analyzer computes normalized Visual Studio MI using Halstead volume, the aggregate cyclomatic sum and SLOC. Its SLOC includes blank lines, so the test mask preserves a penalty for excluded inline tests. The read-only diagnostic removes only entirely blank lines inside excluded test AST ranges. All nonblank production text, per-file PLOC/LLOC, Halstead volume, cyclomatic sums, function identities, decision counts and maximum function complexity agree with the existing measurement. The current source hashes agree with the exact qualified report. The corrected diagnostic removes 340 blank lines that the original mask retained in the 1.0 source and 1,843 from the current source. This explains why test expansion can lower the reported production MI. [Formula and scale in Microsoft Learn](https://learn.microsoft.com/en-us/visualstudio/code-quality/code-metrics-maintainability-index-range-and-meaning).

| Exact scope | Existing masked MI | Corrected MI |
| --- | ---: | ---: |
| Original historical `883b081` | 15.13 | 15.17 |
| Release-derived `1e282696` | 12.91 | 13.01 |
| Achieved reference `b79a0e6` | 14.06 | 14.71 |
| First-party protected `0ecb729` | 14.02 | 14.71 |
| FAR Rust | 23.82 | 23.86 |
| Pristine WIM decoder `93c59ed` | 12.89 | 15.37 |
| WIM retained reference `3e6b8a3` | 17.49 | 21.05 |
| Isolated qualified WIM `46d79e4` | 17.70 | 21.84 |

Whole-file MI also remains sensitive to module size. Current `desktop/browse.rs` has corrected file MI0, CodeScene10, 577 physical lines, maximum function CC7 and median function MI69.73. `archive_read.rs` has corrected file MI0, CodeScene10, maximum function CC11 and median function MI58.50. All 1,417 measured functions and closures have a calculated diagnostic MI of at least 20 in their own function scopes. This supplementary scope demonstrates the size effect and does not replace the file-level metric or its historical values. Current corrected full-file MI14.71 equals the best achieved corrected reference. It still has headroom for genuine maintainability improvements. A mandatory whole-file average of 20 now could encourage splitting cohesive files or compressing readable declarations, contrary to the engineering policy.

## Recommended owner-reviewed references

| Main Rust measure | Existing | Recommended |
| --- | ---: | ---: |
| Physical production LOC | ≤15,007 | ≤17,214, measured current maximum |
| Logical production LOC | ≤4,482 | ≤4,482 |
| Raw module edges | ≤65 | ≤91, measured current maximum |
| Exact decisions and ratio | ≤2,828 and ≤2,828/1,417 | Retain |
| Maximum CC and above-limit functions | ≤15 and 0 | Retain |
| MI non-regression reference | masked 14.06 with 0.1 tolerance | corrected 14.71 with existing 0.1 tolerance |
| First-party standing MI target | ≥20 required for merge | ≥15 next improvement milestone, ≥20 continued improvement objective, corrected reference enforced for merge |
| Duplication and explicit architecture violations | 0 and 0 | Retain |

All original historical and release-derived measurements remain recorded. The physical and raw coupling ceilings are reconciled to the exact qualified source with zero numerical headroom. A future increase requires documented justification and owner review. The corrected MI measurement must preserve original file positions for coverage and hotspot reports. It requires a regression fixture showing that appended or enlarged inline tests leave measured production MI and every other production number unchanged. Retain both masked and corrected historic observations and remeasure affected references with the same correction. Existing mandatory targets for other measured languages and their coverage remain in force. Scope any first-party interim MI objective specifically to first-party Rust.

The separate WIM scope presents the same size/graph concern. Pristine→current physical LOC is 2,867→3,041, logical LOC 1,222→972, decisions 442→387, and corrected MI 15.37→21.84. The checked resource/index and bounded metadata responsibilities account for the necessary source growth. Shared codec logic eliminates duplicated implementation and the net raw edge change is 15→17. The proposed isolated reference is PLOC3,041, LLOC972, edges17, D387/F341, corrected MI21.84 with the existing tolerance, max15, duplicates0. Mandatory vendor MI20 already passes under the corrected production scope. Any vendor integration still requires the complete independent platform, interoperability, data integrity, coverage and performance acceptance workflow.

## Verification and decision

The exact latest [protected run](https://github.com/NamelessSaint8/cratezip/actions/runs/50978987080) passes 13/14 checks. All native platform tests, three native coverage jobs, Android and iPad testing, Python and both CodeScene checks pass. CodeScene overall and changed executable-line coverage measure 96.8% and 97.2%. The only failed check reports the three existing first-party structural gates. CodeScene's exact [analysis](https://codescene.io/projects/89507/delta/results/9000977) passes all six health gates with 26 improving files and the 15 previously owner-approved suppressions. The direct inventory has 206 scored files of 231 attempted, mean9.96670, zero yellow/red, and the approved Android framework exception. The independent local coverage profile is 97.99%.

An in-memory rehearsal using the actual corrected report and proposed references passes the first-party checker. Independent intentional increases to physical LOC, logical LOC, decisions, raw coupling, max CC, duplicates, explicit architecture violations and a decrease below the MI or coverage reference are each rejected. The corrected vendor report with the old physical and coupling limits fails exactly those two gates. The separately reconciled vendor simulation passes while retaining the original MI20 target. These are simulations using the existing checker and measured source, pending any owner-reviewed implementation and real CI verification.

The owner accepted the first-party Rust assessment on 2026-12-22 and reaffirmed that correct application behavior takes priority over source metrics. The first-party recalibration and MI correction are qualified through the existing protected checks. The isolated WIM references remain a separate decision.
