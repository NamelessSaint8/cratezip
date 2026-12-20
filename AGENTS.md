# Android device storage

Use the tablet's microSD card for Android installs and on-device testing. Check the currently mounted volumes before installing. Use the adopted microSD volume for APKs and app-private files, and the portable microSD volume for game data, logs and test captures. Verify the package and data paths on the device. If either card volume is unavailable, ask before using internal storage.

## Ponytail full mode

Apply Ponytail in `full` mode by default in every agent session and delegated task in this repository.

Read the affected code and trace its callers, tests, fixtures, and configuration before editing. Fix shared root causes. Make the smallest change that fully solves the task. Reuse existing project code first, then the standard library or platform APIs, then dependencies already in use. Add code only where those options leave a gap. Follow the project's conventions and skip unrequested features, abstractions, and configuration.

Preserve validation, error handling, security, accessibility, data integrity, and required hardware calibration. Update affected callers and fixtures. Cover new nontrivial logic with a focused test or self-check. When a deliberate shortcut has a known limit, use `shortcut: <limit>, <when to revisit>` in a comment. Verify the affected behavior through its normal entry point and report any material checks still pending.

[Ponytail project rules](https://github.com/DietrichGebert/ponytail/blob/c01848810e995f356b91dfcf5d1d24fa8c5dda67/AGENTS.md)

## GSD

Use [`.planning/STATE.md`](.planning/STATE.md) for the current position and [`.planning/ROADMAP.md`](.planning/ROADMAP.md) for phase scope. Use `$gsd-progress` to check status and update planning artifacts through the applicable GSD workflow.

## Engineering quality

All contributors and coding agents follow [QUALITY.md](QUALITY.md). Functionality, approved product goals, archive correctness, security, accessibility and user data integrity come first. Preserve the measured references and use the same quality and native platform checks.

Run CodeScene Code Health reviews before and after supported source changes. Resolve new findings and run the Git safeguard before finishing, plus actual-base change-set analysis before a pull request. Record measured debt and unsupported surfaces. Quality policy, thresholds, suppressions and workflow changes require owner review.

<!-- openwolf:begin -->
# OpenWolf

This project uses OpenWolf for context management. Read and follow .wolf/OPENWOLF.md at session start. Check .wolf/cerebrum.md before generating code. Grep .wolf/anatomy.md for a file's path before reading it (never read the whole index).
<!-- openwolf:end -->
