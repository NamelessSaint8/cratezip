# Android device storage

Use the tablet's microSD card for Android installs and on-device testing. Check the currently mounted volumes before installing. Use the adopted microSD volume for APKs and app-private files, and the portable microSD volume for game data, logs and test captures. Verify the package and data paths on the device. If either card volume is unavailable, ask before using internal storage.

## Ponytail full mode

Apply Ponytail in `full` mode by default in every agent session and delegated task in this repository.

Read the affected code and trace its callers, tests, fixtures, and configuration before editing. Fix shared root causes. Make the smallest change that fully solves the task. Reuse existing project code first, then the standard library or platform APIs, then dependencies already in use. Add code only where those options leave a gap. Follow the project's conventions and skip unrequested features, abstractions, and configuration.

Preserve validation, error handling, security, accessibility, data integrity, and required hardware calibration. Update affected callers and fixtures. Cover new nontrivial logic with a focused test or self-check. When a deliberate shortcut has a known limit, use `shortcut: <limit>, <when to revisit>` in a comment. Verify the affected behavior through its normal entry point and report any material checks still pending.

[Ponytail project rules](https://github.com/DietrichGebert/ponytail/blob/c01848810e995f356b91dfcf5d1d24fa8c5dda67/AGENTS.md)

## Local build and worktree retention

- At merge closeout, verify the changes are on the current `origin/main`. Keep the verification reports, checksums, and any signed packages still needed for release or store submission. Remove the task's generated builds and linked worktree once its local files are accounted for. Use `git worktree remove` without force. Keep the primary checkout.
- Before retiring a worktree, check for active jobs, local commits, tracked edits, untracked files, and ignored files. For a squash or rebase merge, verify the worktree's changes against the merged result. Move needed evidence to the project records. Preserve any worktree with unresolved local work and record why it is still needed and when to review it.
- Keep one reusable build cache per active checkout. Clear temporary test and packaging builds after recording verification. Clear inactive caches after 72 hours. If CrateZip's build caches exceed 100 GB, clear the oldest inactive caches until usage is under the cap or only active caches remain. Keep signed packages needed for release or store submission and one rollback copy of the installed app. Use GitHub Releases for older published packages.
- Review retained worktrees and build caches on the first CrateZip work session each week and after bulk release or test runs. Retire worktrees that have met their removal condition. Keep active jobs, local work, and required artifacts protected during cleanup.

The Mac's cleanup runs live at 3:15 a.m. local time. Run `python3 "$HOME/Library/Application Support/CrateZip/Maintenance/retire-local-builds.py" --repo "$PWD" --dry-run` from the primary checkout to preview it. Review `~/Library/Logs/CrateZip/cleanup.log` for decisions and the change in volume free space. The job protects caches used in the last 24 hours when enforcing the cap. It removes worktrees whose commits are ancestors of current `origin/main`. Review squash and rebase merges with equivalent changes during closeout.

## GSD

Use [`.planning/STATE.md`](.planning/STATE.md) for the current position and [`.planning/ROADMAP.md`](.planning/ROADMAP.md) for phase scope. Use `$gsd-progress` to check status and update planning artifacts through the applicable GSD workflow.

## Engineering quality

All contributors and coding agents follow [QUALITY.md](QUALITY.md). Functionality, approved product goals, archive correctness, security, accessibility and user data integrity come first. Preserve the measured references and use the same quality and native platform checks.

Run CodeScene Code Health reviews before and after supported source changes. Resolve new findings and run the Git safeguard before finishing, plus actual-base change-set analysis before a pull request. Record measured debt and unsupported surfaces. Quality policy, thresholds, suppressions and workflow changes require owner review.

<!-- openwolf:begin -->
# OpenWolf

This project uses OpenWolf for context management. Read and follow .wolf/OPENWOLF.md at session start. Check .wolf/cerebrum.md before generating code. Grep .wolf/anatomy.md for a file's path before reading it (never read the whole index).
<!-- openwolf:end -->
