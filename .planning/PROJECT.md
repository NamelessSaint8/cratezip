# Seven: 7-Zip replacement

## What This Is

A brownfield, Rust-first archive utility with a Dioxus desktop app, CLI, and native mobile previews. “Seven” is the current code name; CrateZip is David’s preferred public name.

## Core Value

Open or create the same archives people rely on 7-Zip for, with matching contents and predictable failure behavior, without requiring upstream 7-Zip on the end user's path.

## Requirements

### Validated

Existing evidence lives in [PARITY.md](../PARITY.md) and [PLATFORM-TESTS.md](../PLATFORM-TESTS.md). Version 0.3.2 has ZIP/basic 7z, numbered-input joining, encrypted ZIP reads, and a separate hybrid age envelope. Mac round trips and Linux tests/startup are verified; Windows packages are not Windows runtime proof; Android picker and iOS build have narrower receipts. No feature earns full parity credit merely because it compiled.

### Active

See [REQUIREMENTS.md](REQUIREMENTS.md). Keep all baseline upstream entries visible, including long-tail formats and Windows-only functionality. A desktop daily-driver milestone is not a narrowing of the original parity goal.

### Out of Scope

- Hosting or releasing anything as part of this planning task.
- Running extracted or archived programs automatically. Explicitly invoked upstream SFX behavior is separate from ordinary archive extraction.
- Using a proprietary or sensitive archive, password, or private signing key in public tests.
- App Store/Play submission unless explicitly included in a distribution decision.

The everyday replacement bar is 7z, ZIP, RAR/RAR5, TAR, and GZIP. RAR is read-only to match 7-Zip. Keep BZIP2, XZ, and the other upstream formats in scope rather than treating them as dropped.

## Key Decisions

| ID | Decision | Why | Status |
|---|---|---|---|
| D-01 | Pin upstream 7-Zip 26.06 now; capture reference CLI and Windows desktop separately. | Native platform and module footprints differ. | Proposed baseline, locally confirmed Mac version |
| D-02 | Keep a Rust runtime. Use upstream as a fixture generator and comparison oracle in development, not a shipped fallback. | A hidden backend would not deliver a Rust replacement. | Recommended |
| D-03 | Count operation × format/variant × platform × surface; track deviations separately. | Supports claims a user can actually verify. | Adopted for this plan |
| D-04 | Never sacrifice no-clobber extraction, safe credential handling or failure cleanup to mimic defaults. | Safety defaults may differ from legacy CLI choices. | Recommended; document exact deviations |
| D-05 | Release source preview, desktop cutover and full parity are distinct; mobile/store acceptance is separate. | Prevent compile-only or early GitHub publication from implying completion. | Adopted for this plan |
| D-06 | Choose a maintained native container/codec backend only after encrypted 7z interoperability, license and resource behavior are proven. | Avoid bespoke cryptography or an unnecessary rewrite. | Decision gate in Phase 2 |
| D-07 | Use the selected MIT license. CrateZip is preferred; public creation remains a separate release gate. | Keep the local baseline and public brand distinct. | MIT selected; public launch held |

Apple Silicon is the only supported macOS target for new builds. Windows and Linux retain their x64 and ARM64 plans. Historical Intel Mac artifacts are not part of the replacement claim.

## References

- [Official 7-Zip formats and features](https://www.7-zip.org/)
- [Official 7z container overview](https://www.7-zip.org/7z.html)
- [Official source and module scope](https://github.com/ip7z/7zip/blob/26.06/DOC/readme.txt)
- [Android Storage Access Framework](https://developer.android.com/training/data-storage/shared/documents-files/)
- [Apple directory picker](https://developer.apple.com/documentation/uikit/providing-access-to-directories)
- [age hybrid key implementation and compatibility](https://github.com/FiloSottile/age)
