# CrateZip engineering quality policy

This policy applies to every contributor and coding agent. Archive correctness, security, compatibility, accessibility and user data integrity come first. Preserve safe extraction and non-overwrite publication, password protection, streaming and format-specific behavior.

## Engineering requirements

- Seek and reuse existing equivalent validators, transformations, format policies and state transitions before adding logic. Consolidate genuinely shared behavior at its natural boundary. Prefer clear guard clauses, simple decision paths, standard libraries and data-driven tables where appropriate.
- Keep deliberate format, platform, security and legacy semantics. Preserve error handling, cancellation, authentication, path traversal protection and verified byte integrity. Add meaningful tests for changed behavior and failure cases.
- Reduce real decisions, redundant logic, unnecessary coupling and source size. Do not inflate the function/file count, compact formatting, hide branches, reduce assertions or weaken safety to improve a metric.
- Capture CodeHealth before and after source changes, require ≥9.50 for every scored production, test and fixture source file, target ≥9.75 average, and retain the Git comparison safeguard and actual-base change-set analysis. Existing deficits are measured debt. Keep default CodeScene scoring comparable and retain the native 10/10 new-code threshold.
- Use the checked-in policy and existing tests. Tighten measured limits after comparable verified improvements. Feature-driven growth beyond a limit needs an explicit rationale and owner-reviewed policy change. Existing platform test requirements remain active.

## Standing objectives and measured baseline

The initial source reference is commit `883b0817eed2153e0a5ef3ea0692ac32cd1ac9ce`. Targets apply separately to each supported production language. The executable independent regression gate measures first-party Rust in `src/`; comparable headless Rust line coverage is enforced on Windows x64 and macOS ARM64. The separately measured FAR Rust, Java, JavaScript, Python and Swift profiles are recorded in the Phase 9 evidence. CodeHealth reviews include supported production, test, fixture and vendored source languages.

| Measurement | Initial local measurement | Objective |
| --- | ---: | ---: |
| Scored file CodeHealth average | 9.29 (43/52 attempted) | ≥9.75 |
| Minimum file CodeHealth | 5.89 | ≥9.50 |
| Rust mean cyclomatic complexity | 4.09 (401 functions/closures, 1,240 decisions) | <2 |
| Rust max CC / functions above 15 | 48 / 22 | ≤15 / 0 |
| Mean Rust file MI | 15.13 | ≥20, then ≥25, then >30 |
| Rust physical / logical LOC | 6,148 / 1,883 | Genuine reduction, reviewed growth |
| Measured duplicate lines | 54 (0.83%, three clones) | 0 |
| Detected internal module edges | 26 | No unnecessary increase |
| Archive core → desktop/CLI import violations | 0 | 0 |
| Headless production line coverage | 82.31% (2,968/3,606) | ≥80% |

The pinned RustCodeAnalysis 0.0.25 measurements include the Rust `src/` tree, exclude out-of-line test modules and mask inline test items via the AST. The normalized Visual Studio MI remains size-sensitive. The jscpd detector is pinned to 5.4.4, weak mode, 70 tokens and 5 lines; semantic duplicates still require review. Coupling counts detected crate-root imports and the archive-core-to-UI/CLI boundary. These measurements cover the explicit detector scope. Existing high-complexity files are debt; the gate rejects increases in the exact decision ratio, total decisions, high-complexity count and per-file high-complexity limits. CodeHealth and local complexity measurements use different definitions and must be read on their own terms.

Critical headless coverage is recorded for the common archive library (89.40%), numbered split handling (91.58%), spanned ZIP (17.90%), post-quantum archive envelopes (100%), RAR (90.59%), DMG (91.64%) and encrypted DMG (88.39%). Each critical module targets ≥90%. The first coverage remediation priority is spanned ZIP: real multipart fixtures, missing/truncated volumes, data integrity and atomic publication. Existing Info-ZIP interoperability tests depend on tool availability. The headless coverage run passed all 52 tests. Desktop, iOS and platform integration code absent from the coverage report has no measured line-coverage percentage in this profile.

The initial direct CodeHealth review attempted 52 tracked Rust, Java, Swift, Python, PowerShell and shell source/test/script files. Shell scripts and the PowerShell package script had no numerical result (9 total); 43 were scored. Prioritized existing production findings include `src/desktop.rs` (5.89), `src/lib.rs` (7.72), `src/iso_image.rs` (8.02), `src/ar_cpio.rs` (8.15), and `src/rar.rs` (8.22). Characterize the existing behavior with focused tests before low-risk refactors. Cloud project 89507 reports 8.71 overall on its analyzed revision; the cloud weighting and local inventory mean are separate measurements.

The new executable analyzer was reviewed and simplified to CodeHealth 10.00. Fresh comparable local evidence records 44/53 numerical results (mean 9.307, minimum 5.89, 21 below 9.50). The Git comparison safeguard passed one of one eligible changed files with zero new findings. The reviewed `--coverage` policy passed all 52 headless tests and the measured line-coverage check. An isolated copy with tightened decision, exact-mean, max CC, MI, LOC, duplicate and coupling limits failed all seven expected checks. Local evidence is in the ignored `target/quality/` directory. No application production behavior or existing platform workflow requirements were changed.

### Current release-derived source

The 2026-12-20 CodeScene inventory and pinned local analysis cover the code at local `main` HEAD `17b9bcc` plus its existing working-tree changes. [Phase 9](.planning/phases/09-technical-debt-remediation-and-quality-gates/09-01-PLAN.md) records the exact source refs, scopes, per-file hashes, metrics, hotspots and remediation sequence. The 85 scored files average 8.99 with a minimum of 3.90 and 46 below 9.50. The initial Rust measurement covers 41 files, 14,985 physical and 4,665 logical LOC, 936 functions, 3,125 decisions, mean CC 4.34, max CC 178, 44 functions above 15, mean MI 12.93 and 56 duplicate lines. The original frozen limits predate the verified 1.0 compatibility additions. Preserve them alongside the new measured reference and obtain owner review of any feature-driven limit increase. The owner approved a reconciled release-derived static ratchet on 2026-12-20. The original executable reference remains in [reference-883b081.json](scripts/quality/reference-883b081.json), and the active reference in [policy.json](scripts/quality/policy.json) records the verified 1.0-derived snapshot. Final quality objectives and existing Windows coverage floors remain in force. Measure Java, Swift, FAR, desktop and integration coverage on appropriate platforms before claiming those results.

The [vendor inventory](.planning/phases/09-technical-debt-remediation-and-quality-gates/09-VENDORED-CODESCENE.tsv) includes 28 scored files from the patched upstream dependency, of which 12 fall below 9.50. The first remediation [measurement](.planning/phases/09-technical-debt-remediation-and-quality-gates/09-LOCAL-MEASUREMENTS.json) records ZIP span Code Health 8.60 → 10.00, independent maximum CC 36 → 13, and macOS ARM64 headless coverage 95.20% → 96.25% for that module. The matching local production coverage profile increased from 86.88% to 86.91%. The full native platform and CodeScene coverage gates remain pending the Phase 9 work.

## Executable policy

Install the pinned development tools using the repository root. The CLI and library test matrix remains pinned to Rust 1.95. The independent Windows x64 coverage reference uses Rust 1.99.1 and its matching LLVM tools.

```sh
cargo install rust-code-analysis-cli --version 0.0.25 --locked
npm ci --prefix scripts/quality --no-audit --no-fund --ignore-scripts
node scripts/quality/check.mjs
```

For the comparable Windows x64 coverage gate, use Rust 1.99.1 with `llvm-tools-preview` and `cargo-llvm-cov` 0.9.4, then run:

```sh
cargo install cargo-llvm-cov --version 0.9.4 --locked
node scripts/quality/check.mjs --coverage
```

The `--coverage` command runs the real headless instrumented tests before measuring the production lines. Run the existing default-feature, native platform and interop tests for their affected scopes. The gate reads [`scripts/quality/policy.json`](scripts/quality/policy.json) and writes `target/quality/report.json`. It preserves the base reference, checks exact mean complexity and total decisions independently, enforces maximum and per-file high-complexity limits, MI, physical and logical LOC, clone lines, detected coupling and architecture. The coverage profile adds overall and critical line-coverage floors. MI and coverage comparisons use 0.1-point tolerance. A local `--measure` run produces evidence without asserting the current limits; use the normal check for readiness. Existing debt and new improvements must be reviewed against identical scopes and versions. On other hosts, `node scripts/quality/check.mjs --measure --coverage` records a separate coverage measurement using the same pinned toolchain and profile. Matching macOS ARM64 measurements now have their own recorded non-regression reference.

In GitHub Actions, `CrateZip tests` includes the **Code quality non-regression** job that invokes the same pinned Windows coverage policy and the quality tooling tests. The Node test runner measures JavaScript line coverage with a 95% minimum. Run the same test locally or in Codespaces after installing the pinned tools and creating `target/quality`: `node --test --experimental-test-coverage --test-coverage-include=scripts/quality/check.mjs --test-coverage-include=scripts/quality/normalize-coverage.mjs --test-coverage-lines=95 --test-reporter=spec --test-reporter-destination=stdout --test-reporter=lcov --test-reporter-destination=target/quality/quality-checker.info scripts/quality/check.test.mjs`. The existing native matrix remains required. In Codespaces/Linux, use the same `cargo install` and `npm ci` commands above and run `node scripts/quality/check.mjs` with appropriate platform tests. The Windows-specific coverage reference is enforced by matching CI. The existing global security hook stays active, and a repository quality hook can invoke the same command when the current reference is reconciled. Once CI has emitted a real passing check, the owner can require **Code quality non-regression**, **CodeScene Code Health Review (main)** and **CodeScene Code Coverage (main)** in the protected-branch ruleset. Policy and workflow changes require owner review.

## CodeScene as code

[`.codescene/custom-quality-gates.json`](.codescene/custom-quality-gates.json) selects the `pay_down_tech_debt` quality profile for all content. The repository owner should publish the config, activate Configuration as code in CodeScene project 89507's PR Integration settings, verify the emitted GitHub check and require it for merges. Retain the native 10/10 new-code threshold, 80% overall coverage and 95% new/changed executable-line coverage where supported. The full-inventory 9.75 average and 9.50 per-scored-file floor remain independent MCP review requirements. Keep default CodeHealth smell scoring for comparable analysis. [CodeScene quality gate configuration](https://helpcenter.codescene.com/en/help/articles/5747235-setting-up-the-pull-request-integration-for-context-aware-quality).

The owner authorized the dedicated remediation branch and activation of required checks after real successful CI. The versioned policy is published in [draft PR #2](https://github.com/NamelessSaint8/cratezip/pull/2). Configuration as code and branch protection still require passing checks on the proposed merge.

Keep CodeScene checks, active remediation goals and findings enabled. Require owner review of proposed CodeScene rule, weight, threshold, gate or suppression changes.

Use the authenticated local CodeHealth MCP server for direct file review (`code_health_review`), score confirmation (`code_health_score`), `pre_commit_code_health_safeguard` and `analyze_change_set` against the actual base. The Phase 9 evidence uses version 1.5.28 of the installed CodeHealth MCP server. See the [CodeHealth MCP installation guide](https://github.com/codescene-oss/codescene-mcp-server) for other supported editors and compatible setup. Keep credentials in the user's local authenticated client or protected CI secrets.

## GitHub coverage integration

The Windows x64 **Code quality non-regression** job continues running the measured, pinned headless coverage policy. It checks the PR head and publishes its existing real LCOV report, normalized to repository-relative source paths, as a short-lived CI artifact. Production line-coverage calculations retain AST test masking and comparable host/compiler profiles. The archive-core coverage group preserves the previous library floor across relocated archive modules. Each verified critical and overall gain is ratcheted explicitly. This report covers the headless Rust archive layer. Additional native production coverage jobs measure default-feature and FAR code on macOS, Windows x64 and Linux, plus separately instrumented vendored sevenz-rust2 code. The JavaScript checker and normalizer contribute their own measured LCOV reports. The native platform test matrix remains in place. The iPad simulator job runs the picker and workflow tests and converts the real Xcode archive line data into LCOV for CodeScene. The converter verifies source copies against the checkout and retains all executable lines, including zero-hit lines. Android device coverage is independently measured with JaCoCo; a same-revision Android CI submission path remains open.

The separate **CodeScene coverage integration** job uses same-repository PR head checkout, full Git history, a SHA-256-verified vendor CLI archive and CodeScene cloud project ID 89507. The owner must set the repository's `CS_ACCESS_TOKEN` GitHub Actions secret to an authorized CodeScene token. Missing credentials explicitly fail this same-repository PR job; fork PRs generate the coverage report with credentials withheld and require a trusted maintainer PR run to obtain the native CodeScene status. The integration validates all expected artifacts and uses `normalize-coverage.mjs --merge` to retain the union of executable lines and actual hits across normalized headless, native, vendored and JavaScript coverage records. It invokes `cs-coverage check --project-id 89507 --coverage-files "$GITHUB_WORKSPACE/coverage/combined.info"` once on that merged report. Original artifacts remain available for independent measurement. The native CodeScene coverage gate is currently failing on PR #1 with 58% overall versus 80% required and 0% changed versus 95% required. Phase 9 adds measured reports for the currently uncovered production surfaces and the quality checker itself. Preserve those thresholds and verify the emitted native status on the actual PR before requiring it for merges. See the [official coverage gate instructions](https://helpcenter.codescene.com/help/articles/2802018-check-code-coverage-in-pull-requests-and-merge-requests) and [project-ID usage](https://docs.enterprise.codescene.io/versions/7.6.0/guides/code-coverage-gates/check-code-coverage-in-pull-and-merge-requests.html). A vendor archive digest change fails closed and requires review.

The existing Windows report was verified locally after normalization: 19 source files, 3,624 raw LCOV executable-line records, with the original report unchanged. The independent gate's masked production-line denominator remains 3,606, so these raw records are not a replacement coverage baseline.

## Phase 9 measured improvements

The owner approved the release-derived 1.0 reference while retaining `scripts/quality/reference-883b081.json`. The separate improvement reference tightens maximum Rust function complexity to 15, functions above 15 to zero, measured duplication to zero, and the exact mean decision ratio and achieved maintainability. The original release-derived absolute decisions, physical/logical LOC and coupling limits remain enforceable.

The [Phase 9 evidence](.planning/phases/09-technical-debt-remediation-and-quality-gates/evidence) records source revisions and file hashes, the actual-base CodeScene result, security audit and per-platform measurements. `node scripts/quality/check.mjs --coverage` measures and checks the active matching profile. For a diagnostic static report on FAR, run `node --input-type=module -e "import {measure} from './scripts/quality/check.mjs'; console.log(measure('packaging/far').rust)"`. The pinned AST grammar cannot parse an existing Rust conditional field pattern in the vendor encoder. Vendor direct CodeHealth reviews and targeted RustCodeAnalysis checks remain recorded separately. Swift complexity uses Lizard 1.26.2; the pinned RustCodeAnalysis CLI does not produce Swift metrics.
