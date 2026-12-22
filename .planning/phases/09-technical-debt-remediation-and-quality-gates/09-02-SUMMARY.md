---
phase: technical-debt-remediation-and-quality-gates
plan: "02"
status: complete
completed: 2026-12-20
requirements: [QUAL-01, QUAL-04, QUAL-05, QUAL-06]
---

# Release reconciliation and real coverage integration

The owner approved an isolated release-derived quality branch and a measured reference for the 1.0 feature growth, preserving the frozen historical reference and standing objectives. PR #2 is published against the actual `origin/main` base. The pinned independent gate runs comparable Rust static and Windows headless coverage profiles, separate language checks, deliberate rejection fixtures and same-source native coverage jobs. JavaScript production coverage retains its 95% threshold. Real macOS/Linux/Windows native, vendor and iPad artifacts are normalized and merged by executable source line.

The real GitHub integration at 624f11b succeeded in submitting coverage to CodeScene. CodeScene emitted its native failure result, measuring 78.1% overall and 77.5% changed coverage against the standing 80% and 95% thresholds. The prior PR #1 measured 58% and 0%. The native check reports actual uncovered desktop browse/create, FAR, Android activity and JavaScript test source. [Native result](evidence/624f11b-codescene-coverage-pr-check.json). A separate actual Node run at 604ce5d covered 209/209 executable lines in the test source; the workflow now submits that report alongside the independently enforced production coverage report. Its cloud verification is pending.

Windows headless coverage at 3e5eeaf reached 93.70% (10,702/11,422), with archive core at 96.64% and only WIM capture at 88.41% below the 90% critical threshold. [Windows receipt](evidence/3e5eeaf-windows-headless.json). Matching macOS headless coverage reached 94.51%, with all applicable critical floors met. The four native test jobs and three native coverage jobs passed at 624f11b, and the hosted iPad simulator supplied an actual coverage artifact. The additional Windows symbolic-link round-trip test at 604ce5d targets the remaining native WIM capture branch and awaits real CI.

The gate integration has a verified real submission and specific measured deficits for the remaining remediation plans. All cloud thresholds and exclusions are preserved. Phase-wide acceptance, native health/coverage compliance and independent metric compliance remain open. Remote protection activation requires successful real checks.
