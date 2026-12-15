# Requirements: Seven

**Defined:** 2026-12-14 (Eastern)
**Core Value:** Replace upstream workflows without wrong output, silent gaps, or hidden runtime dependence.

## v1 Requirements

These are requirements across the full replacement roadmap, not claims about the preview.

### Compatibility Baseline

- [ ] **BASE-01**: Every pinned upstream format, codec/filter, command/switch and desktop workflow has a row with operation, platform, current status and evidence.
- [ ] **BASE-02**: A synthetic upstream comparison suite records paths, hashes, exit status, peak memory, and the exact versions without using personal files.

### Protected Archives and Split Volumes

- [ ] **ENC-01**: Read, test, extract and create native 7z AES-256 archives, with optional filename encryption; handle encrypted WinZip AES creation and existing ZipCrypto reads.
- [ ] **VOL-01**: Read and create numbered 7z/ZIP volumes and support classic spanned ZIP separately; start with any available numbered part.
- [ ] **ENC-02**: Verify credentials, failure handling and GUI/CLI equivalence without exposing secrets.

### Everyday Formats and Archive Editing

- [ ] **FMT-01**: Gate everyday replacement on tested create/read for 7z, ZIP, TAR and GZIP (including tar.gz), and tested list/test/extract for RAR and RAR5 including solid, encrypted and multi-volume examples. Also verify ZIP64, BZIP2 and XZ; track additional variants and codec/filter coverage.
- [ ] **MGR-01**: Browse, select, extract here/to/flat, add/update/delete/rename, test, hash, and compare portable metadata through the appropriate UI or CLI.
- [ ] **MGR-02**: Verify compression levels, solid settings, patterns, overwrite choices, long paths, Unicode, metadata and cross-platform file conflicts.

### Native Desktop Cutover

- [ ] **DESK-01**: Use native picker, separate drag targets, password/volume prompts, progress and cancel on macOS, Windows and Linux.
- [ ] **DESK-02**: Verify native shell actions, installers and portable builds on Apple Silicon macOS and supported Windows/Linux x64/ARM64 targets; portable mode does not silently register integration.
- [ ] **DESK-03**: Run a seven-day side-by-side daily-use trial, with no need to invoke 7-Zip for the covered workflows.

### Full Upstream Format and UI Coverage

- [ ] **LONG-01**: Cover all pinned upstream read/write modes, codec/filter chains, and platform-specific variants not in the everyday release.
- [ ] **LONG-02**: Cover Windows File Manager capabilities, supported shell modes, SFX, benchmark, CLI switches/scripts and recorded extensions/localizations as applicable.
- [ ] **LONG-03**: Every mismatch is closed or explicitly accepted as a named exception; any accepted exception remains excluded from the 100% claim.

### Usable Mobile Archive Workflows

- [ ] **MOB-01**: Open, inspect, extract and create supported archives on a physical Android device and on iPhone/iPad wherever supported.
- [ ] **MOB-02**: Automatically link same-folder volumes when granted; otherwise accept all parts out of order and export to an explicitly chosen location.
- [ ] **MOB-03**: Bound temporary storage and verify cancel/failure cleanup for local and streamed provider input.

### Post-Quantum Archive UX

- [ ] **PQ-01**: Generate, seal and restore using hybrid ML-KEM-768 + X25519, with explicit key custody and no classical-only fallback.
- [ ] **PQ-02**: Verify desktop key flows, large restore, key backup recovery, and a mobile-capability decision; keep native AES and age envelope labels separate.

### Release and Parity Audit

- [ ] **REL-01**: Document approved brand, project license, dependency/fixture notices, check reproducibility, and publish approved source/artifacts without private fixtures or keys.
- [ ] **REL-02**: Gate stable packages on platform-specific install/portable validation, checksums, provenance, signing, accessible error recovery, and a rollback path.
- [ ] **REL-03**: Audit all required rows against pinned upstream versions and retain independent verification receipts for any full-parity claim.

## Traceability

| Requirement | Phase | Status |
|---|---|---|
| BASE-01 | Phase 1 | Pending |
| BASE-02 | Phase 1 | Pending |
| ENC-01 | Phase 2 | Pending |
| VOL-01 | Phase 2 | Pending |
| ENC-02 | Phase 2 | Pending |
| FMT-01 | Phase 3 | Pending |
| MGR-01 | Phase 3 | Pending |
| MGR-02 | Phase 3 | Pending |
| DESK-01 | Phase 4 | Pending |
| DESK-02 | Phase 4 | Pending |
| DESK-03 | Phase 4 | Pending |
| LONG-01 | Phase 5 | Pending |
| LONG-02 | Phase 5 | Pending |
| LONG-03 | Phase 5 | Pending |
| MOB-01 | Phase 6 | Pending |
| MOB-02 | Phase 6 | Pending |
| MOB-03 | Phase 6 | Pending |
| PQ-01 | Phase 7 | Pending |
| PQ-02 | Phase 7 | Pending |
| REL-01 | Phase 8 | Pending |
| REL-02 | Phase 8 | Pending |
| REL-03 | Phase 8 | Pending |

**Coverage:** 22 scoped requirements; 22 mapped; 0 unmapped. This measures planning traceability, not implementation.
