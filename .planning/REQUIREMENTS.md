# Requirements: Seven

**Defined:** 2026-12-14 (Eastern)
**Core Value:** Replace upstream workflows without wrong output, silent gaps, or hidden runtime dependence.

## v1 Requirements

CrateZip 1.0 requires the everyday workflows, the next compatibility batch, and verification of the exact release packages. LONG-01 through LONG-03 remain on the later upstream parity roadmap. REL-03 applies to a future full-parity claim.

### Compatibility Baseline

- [x] **BASE-01**: Every pinned upstream format, codec/filter, command/switch and desktop workflow has a row with operation, platform, current status and evidence.
- [x] **BASE-02**: A synthetic upstream comparison suite records paths, hashes, exit status, peak memory, and the exact versions without using personal files.

### Protected Archives and Split Volumes

- [x] **ENC-01**: Read, test, extract and create native 7z AES-256 archives, with optional filename encryption; handle encrypted WinZip AES creation and existing ZipCrypto reads.
- [x] **VOL-01**: Read and create numbered 7z/ZIP volumes and support classic spanned ZIP separately; start with any available numbered part.
- [x] **ENC-02**: Verify credentials, failure handling and GUI/CLI equivalence without exposing secrets.

### Everyday Formats and Archive Editing

- [x] **FMT-01**: Gate everyday replacement on tested create/read for 7z, ZIP, TAR and GZIP (including tar.gz), and tested list/test/extract for RAR and RAR5 including solid, encrypted and multi-volume examples. Also verify ZIP64, BZIP2 and XZ; track additional variants and codec/filter coverage.
- [x] **MGR-01**: Browse, select, extract here/to/flat, add/update/delete/rename, test, hash, and compare portable metadata through the appropriate UI or CLI.
- [x] **MGR-02**: Verify compression levels, solid settings, patterns, overwrite choices, long paths, Unicode, metadata and cross-platform file conflicts.

### Native Desktop Cutover

- [x] **DESK-01**: Verify native pickers, Browse and Create Archive drop targets, password and volume prompts, progress, and cancellation on macOS, Windows and Linux.
- [x] **DESK-02**: Verify native shell actions, installers and portable builds on Apple Silicon macOS and supported Windows/Linux x64/ARM64 targets; portable mode does not silently register integration.
- [x] **DESK-03**: Run a focused side-by-side cutover test of the covered workflows and record any task that still requires 7-Zip.
- [x] **V1-01**: Verify alternate ZIP and 7z update outputs, keyboard operation of the installed Windows archive workflows, and the scoped CLI cases in plan 05-14.

### Full Upstream Format and UI Coverage

- [ ] **LONG-01**: Cover all pinned upstream read/write modes, codec/filter chains, and platform-specific variants not in the everyday release.
- [ ] **LONG-02**: Cover Windows File Manager capabilities, supported shell modes, SFX, benchmark, CLI switches/scripts and recorded extensions/localizations as applicable.
- [ ] **LONG-03**: Every mismatch is closed or explicitly accepted as a named exception; any accepted exception remains excluded from the 100% claim.

### Usable Mobile Archive Workflows

- [x] **MOB-01**: Open, inspect, extract and create supported archives on a physical Android device and on iPhone/iPad wherever supported.
- [x] **MOB-02**: Automatically link same-folder volumes when granted; otherwise accept all parts out of order and export to an explicitly chosen location.
- [x] **MOB-03**: Bound temporary storage and verify cancel/failure cleanup for local and streamed provider input.

### Post-Quantum Archive UX

- [x] **PQ-01**: Generate, seal and restore using hybrid ML-KEM-768 + X25519, with explicit key custody and no classical-only fallback.
- [x] **PQ-02**: Verify desktop key flows, large restore, key backup recovery, and a mobile-capability decision; keep native AES and age envelope labels separate.

### Release and Parity Audit

- [x] **REL-01**: Document approved brand, project license, dependency/fixture notices, check reproducibility, and publish approved source/artifacts without private fixtures or keys.
- [x] **REL-02**: Gate stable packages on platform-specific install/portable validation, checksums, provenance, signing, accessible error recovery, and a rollback path.
- [ ] **REL-03**: Audit all required rows against pinned upstream versions and retain independent verification receipts for any full-parity claim.

### Technical Debt Remediation and Quality Gates

- [x] **QUAL-01**: Maintain a versioned, agent-neutral quality policy and a reproducible CodeScene and pinned local measurement inventory.
- [ ] **QUAL-02**: Achieve Code Health ≥9.75 mean and ≥9.50 per scored production, test and fixture source file. Retain the native CodeScene 10/10 new-code gate.
- [ ] **QUAL-03**: Achieve production mean cyclomatic complexity <3 per measured scope, with <2 as a stretch objective, maximum function or closure complexity ≤15, normalized MI ≥20 with subsequent ≥25 and >30 objectives, and preserve independent exact ratio and total decision measurements.
- [ ] **QUAL-04**: Achieve ≥80% overall production line coverage, ≥90% critical module coverage and ≥95% CodeScene new/changed coverage. Preserve stronger existing gates and measure every claimed profile.
- [ ] **QUAL-05**: Achieve zero measured duplication, full architecture-rule compliance, controlled LOC and no unnecessary coupling growth using equivalent pinned local and CI tooling.
- [ ] **QUAL-06**: Verify normal and deliberately failing quality gates, full affected regression and platform acceptance. Retain before/after evidence and obtain owner review for quality limit changes and remote integration activation.

## Traceability

| Requirement | Phase | Status |
|---|---|---|
| BASE-01 | Phase 1 | Complete |
| BASE-02 | Phase 1 | Complete |
| ENC-01 | Phase 2 | Complete |
| VOL-01 | Phase 2 | Complete |
| ENC-02 | Phase 2 | Complete |
| FMT-01 | Phase 3 | Complete |
| MGR-01 | Phase 3 | Complete |
| MGR-02 | Phase 3 | Complete |
| DESK-01 | Phase 4 | Complete for 1.0 |
| DESK-02 | Phase 4 | Complete |
| DESK-03 | Phase 4 | Complete |
| V1-01 | Phase 5, plan 05-14 | Complete |
| LONG-01 | Phase 5 | Later release |
| LONG-02 | Phase 5 | Later release |
| LONG-03 | Phase 5 | Later release |
| MOB-01 | Phase 6 | Complete |
| MOB-02 | Phase 6 | Complete |
| MOB-03 | Phase 6 | Complete |
| PQ-01 | Phase 7 | Complete |
| PQ-02 | Phase 7 | Complete |
| REL-01 | Phase 8 | Complete for 1.0 |
| REL-02 | Phase 8 | Complete for 1.0 |
| REL-03 | Later parity audit | Later release |
| QUAL-01 | Phase 9 | Complete locally |
| QUAL-02 | Phase 9 | In progress |
| QUAL-03 | Phase 9 | In progress |
| QUAL-04 | Phase 9 | In progress |
| QUAL-05 | Phase 9 | In progress |
| QUAL-06 | Phase 9 | In progress |

**Coverage:** 29 scoped requirements, all mapped to a phase or a later release.
