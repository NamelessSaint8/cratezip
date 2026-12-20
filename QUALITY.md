# CrateZip engineering quality policy

This policy applies to every contributor and coding agent. Archive correctness, security, compatibility, accessibility and user data integrity come first. Preserve safe extraction and non-overwrite publication, password protection, streaming and format-specific behavior.

## Engineering requirements

- Seek and reuse existing equivalent validators, transformations, format policies and state transitions before adding logic. Consolidate genuinely shared behavior at its natural boundary. Prefer clear guard clauses, simple decision paths, standard libraries and data-driven tables where appropriate.
- Keep deliberate format, platform, security and legacy semantics. Preserve error handling, cancellation, authentication, path traversal protection and verified byte integrity. Add meaningful tests for changed behavior and failure cases.
- Reduce real decisions, redundant logic, unnecessary coupling and source size. Do not inflate the function/file count, compact formatting, hide branches, reduce assertions or weaken safety to improve a metric.
- Capture CodeHealth before and after source changes, require ≥9.50 for new/remediated scored files, target ≥9.75 average, and retain the Git comparison safeguard. Existing deficits are measured debt. Keep default CodeScene scoring comparable.
- Use the checked-in policy and existing tests. Tighten measured limits after comparable verified improvements. Feature-driven growth beyond a limit needs an explicit rationale and owner-reviewed policy change. Existing platform test requirements remain active.

## Standing objectives and measured baseline

The initial source reference is commit `883b0817eed2153e0a5ef3ea0692ac32cd1ac9ce`. Targets apply separately to each supported production language. The current executable independent static gate covers Rust, and the coverage gate covers Windows x64 headless Rust tests. Mobile Java/Swift and desktop-specific coverage remain separate measurement work. The CodeHealth score inventory includes the supported production, test and fixture languages.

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

The `--coverage` command runs the real headless instrumented tests before measuring the production lines. Run the existing default-feature, native platform and interop tests for their affected scopes. The gate reads [`scripts/quality/policy.json`](scripts/quality/policy.json) and writes `target/quality/report.json`. It preserves the base reference, checks exact mean complexity and total decisions independently, enforces maximum and per-file high-complexity limits, MI, LOC, clone lines, detected coupling and architecture. The coverage profile adds overall and critical line-coverage floors. MI and coverage comparisons use 0.1-point tolerance. A local `--measure` run produces evidence without asserting the current limits; use the normal check for readiness. Existing debt and new improvements must be reviewed against identical scopes and versions.

In GitHub Actions, `CrateZip tests` includes the **Code quality non-regression** job that invokes the same pinned Windows coverage policy. The existing native matrix remains required. In Codespaces/Linux, run the portable static command and appropriate platform tests; the Windows-specific coverage reference is enforced by matching CI. Once CI has emitted a real check, configure the owner's protected-branch ruleset to require it and review changes to policy or workflow files.

## CodeScene as code

[`.codescene/custom-quality-gates.json`](.codescene/custom-quality-gates.json) selects the `pay_down_tech_debt` quality profile for all content. The repository owner should publish the config, activate Configuration as code in CodeScene project 89507's PR Integration settings, verify the emitted GitHub check and require it for merges. Configure a new-code score floor of 9.50 where supported and CodeScene new/changed executable-line coverage at 90% when the coverage integration is set up. The full-inventory 9.75 average and 9.50 per-scored-file floor remain independent MCP review requirements. Keep default CodeHealth smell scoring for comparable analysis. [CodeScene quality gate configuration](https://helpcenter.codescene.com/en/help/articles/5747235-setting-up-the-pull-request-integration-for-context-aware-quality).

Cloud integration activation, remote rulesets and branch protection are owner actions after the verified local policy is published. The current policy and workflow changes are local working-tree changes.

Keep CodeScene checks, active remediation goals and findings enabled. Require owner review of proposed CodeScene rule, weight, threshold, gate or suppression changes.

## GitHub coverage integration

The Windows x64 **Code quality non-regression** job continues running the measured, pinned headless coverage policy. It checks the PR head and publishes its existing real LCOV report, normalized to repository-relative source paths, as a short-lived CI artifact. Production line-coverage calculations and thresholds in the independent quality checker are unchanged. This report covers the headless Rust archive layer, not all desktop or mobile code. The native platform matrix remains in place.

The separate **CodeScene coverage integration** job uses same-repository PR head checkout, full Git history, a SHA-256-verified vendor CLI archive and CodeScene cloud project ID 89507. The owner must set the repository's `CS_ACCESS_TOKEN` GitHub Actions secret to an authorized CodeScene token. Missing credentials explicitly fail this same-repository PR job; fork PRs generate the coverage report with credentials withheld and require a trusted maintainer PR run to obtain the native CodeScene status. The CLI invokes `cs-coverage check --project-id 89507` on the real headless LCOV artifact. An integration job submission alone does not establish that the native coverage gate passed. Activate the New and Changed Code coverage threshold at 90% in CodeScene, verify the emitted check on a PR and require it through the protected ruleset. See the [official coverage gate instructions](https://helpcenter.codescene.com/help/articles/2802018-check-code-coverage-in-pull-requests-and-merge-requests) and [project-ID usage](https://docs.enterprise.codescene.io/versions/7.6.0/guides/code-coverage-gates/check-code-coverage-in-pull-and-merge-requests.html). A vendor archive digest change fails closed and requires review.

The existing Windows report was verified locally after normalization: 19 source files, 3,624 raw LCOV executable-line records, with the original report unchanged. The independent gate's masked production-line denominator remains 3,606, so these raw records are not a replacement coverage baseline.
