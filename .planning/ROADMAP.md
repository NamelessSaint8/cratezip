# Roadmap: Seven / 7-Zip replacement

## Overview

Earn “I can uninstall 7-Zip” for the declared desktop workflows first, then close the long tail and audit full upstream parity. Scope is [7-Zip 26.06](https://www.7-zip.org/) and its captured platform surfaces, not every archive format ever made. A decision to defer a legacy integration doesn't make it verified; record exceptions by name.

**Milestones:** Replacement candidate after Phase 4; mobile and post-quantum tracked separately; audited parity/release claim at Phase 8.

## Phases

- [ ] **Phase 1: Compatibility Baseline** - Record upstream capabilities and make parity reproducible.
- [ ] **Phase 2: Protected Archives and Split Volumes** - Make password-protected ZIP and 7z safe to exchange with upstream.
- [ ] **Phase 3: Everyday Formats and Archive Editing** - Replace the common desktop and CLI workflows people use each day.
- [ ] **Phase 4: Native Desktop Cutover** - Prove the installed desktop app can replace the daily 7-Zip workflow.
- [ ] **Phase 5: Full Upstream Format and UI Coverage** - Close the long tail without calling partial support full parity.
- [ ] **Phase 6: Usable Mobile Archive Workflows** - Use device-native document providers instead of assuming desktop file access.
- [ ] **Phase 7: Post-Quantum Archive UX** - Verify the separate hybrid age workflow on supported platforms.
- [ ] **Phase 8: Release and Parity Audit** - Ship with reproducible evidence and an honest support contract.

## Phase Details

### Phase 1: Compatibility Baseline
**Goal**: Record upstream capabilities and make parity reproducible.
**Depends on**: None
**Requirements**: BASE-01, BASE-02
**Success Criteria** (what must be TRUE):
  1. Capture 7-Zip 26.06 CLI and Windows File Manager surfaces; record where the Mac upstream inventory cannot establish Windows capabilities.
  2. Generate a tiny known-good fixture using upstream and verify it independently in Seven; record the first unsupported case without hiding it.
  3. Publish readiness numbers only as scoped counts, not percentages that combine compiled and verified rows.
**Plans**: 1 plan

Plans:
- [ ] 01-01: Build and verify the pinned compatibility baseline

### Phase 2: Protected Archives and Split Volumes
**Goal**: Make password-protected ZIP and 7z safe to exchange with upstream.
**Depends on**: Phase 1
**Requirements**: ENC-01, VOL-01, ENC-02
**Success Criteria** (what must be TRUE):
  1. Use both Seven→7-Zip and 7-Zip→Seven for encrypted single and multipart archives, non-ASCII passwords and intact payloads.
  2. No-password upstream listing must not expose internal names in filename-private mode, including directory-only fixtures. Contents-only mode must behave distinctly.
  3. Wrong or absent password, missing piece, cancel, truncation or corruption produces an actionable error and no finished output. Report format-specific integrity limits without claiming native AES-256 7z is authenticated encryption.
**Plans**: TBD

### Phase 3: Everyday Formats and Archive Editing
**Goal**: Replace the common desktop and CLI workflows people use each day.
**Depends on**: Phase 1
**Requirements**: FMT-01, MGR-01, MGR-02
**Success Criteria** (what must be TRUE):
  1. The five-format cutover gate is 7z, ZIP, TAR and GZIP create/read plus RAR/RAR5 list/test/extract. Cover solid, protected and split RAR inputs; do not promise RAR creation. Golden fixtures compare file hashes and supported metadata against independent tools.
  2. An interrupted update leaves the original archive intact; flat extraction and name collisions use an explicit policy.
  3. Tests also cover ZIP64, BZIP2 and XZ, nested tarballs, mixed solid archives and long-path/case collision scenarios; remaining upstream formats stay required in Phase 5.
**Plans**: TBD

### Phase 4: Native Desktop Cutover
**Goal**: Prove the installed desktop app can replace the daily 7-Zip workflow.
**Depends on**: Phases 2 and 3
**Requirements**: DESK-01, DESK-02, DESK-03
**Success Criteria** (what must be TRUE):
  1. Clean install and cold launch per OS, real Finder/Explorer/Linux file-manager actions, no-overwrite extraction, and uninstall/upgrade checks produce receipts.
  2. The five everyday formats must pass the installed workflow gate. A private large numbered archive opens from a non-first part, matches bytes/hashes, keeps originals untouched, and has useful progress. Public CI uses a generated scale fixture, never private files.
  3. No unresolved blocker/high severity issue in the cutover set. If any still need 7-Zip, log the reason and keep replacement status open.
**Plans**: TBD

### Phase 5: Full Upstream Format and UI Coverage
**Goal**: Close the long tail without calling partial support full parity.
**Depends on**: Phases 1 and 3
**Requirements**: LONG-01, LONG-02, LONG-03
**Success Criteria** (what must be TRUE):
  1. Track disk images, installer formats, WIM/ESD variants, archives such as CAB and CPIO, and format behaviors from exact captures rather than extension counts.
  2. Validate normal format artifacts and upstream compatibility without running generated self-extractors as part of ordinary extraction. Document FAR/legacy OS and localization decisions instead of assuming exclusions.
  3. Run the pinned complete matrix, including exit behavior and upgrade regression; no blanket 100% claim while a scoped row is open.
**Plans**: TBD

**Disk image sequence:** Implement read-only DMG inspection and file extraction
without mounting. Start with ordinary, unencrypted UDIF/HFS+ fixtures generated
by macOS; qualify codecs and APFS volumes separately. Do not advertise DMG when
only raw partition payload export works. Treat the legacy Apple `.sparseimage`,
banded `.sparsebundle`, Apple ASIF, and Android sparse images as separate
formats. Start sparse-image work only with a concrete restore or inspection
case and a synthetic fixture.

### Phase 6: Usable Mobile Archive Workflows
**Goal**: Use device-native document providers instead of assuming desktop file access.
**Depends on**: Phases 2 and 3
**Requirements**: MOB-01, MOB-02, MOB-03
**Success Criteria** (what must be TRUE):
  1. One tiny three-volume fixture with a neighboring different-stem set verifies folder-granted auto-linking from .002 and individual multi-select with a separate destination.
  2. A missing middle part or cancel never publishes an output. Use a bounded cache and test a non-seekable provider; no assumption of access to Android Downloads as a folder tree.
  3. Real device acceptance is separate from a signed APK, emulator or Simulator build; test device/stores only within authorized distribution scope.
**Plans**: TBD

### Phase 7: Post-Quantum Archive UX
**Goal**: Verify the separate hybrid age workflow on supported platforms.
**Depends on**: Phase 1
**Requirements**: PQ-01, PQ-02
**Success Criteria** (what must be TRUE):
  1. Bidirectional interoperability with pinned upstream Go age (current reference 1.3.1) and explicit recorded hybrid recipient type.
  2. A wrong key, truncated envelope, cancelled operation or existing output never publishes plaintext. Verify real restore from a backed-up key.
  3. Status and UI clearly distinguish .age wrapping from native .7z/ZIP. Do not claim FIPS validation or blanket quantum-proof behavior.
**Plans**: TBD

### Phase 8: Release and Parity Audit
**Goal**: Ship with reproducible evidence and an honest support contract.
**Depends on**: Phases 4, 5, 6 and 7
**Requirements**: REL-01, REL-02, REL-03
**Success Criteria** (what must be TRUE):
  1. Keep three labels separate: public source preview, daily desktop replacement, and audited upstream parity. A preview publication is not proof of either later label.
  2. Release artifacts carry versioned support matrix, SHA-256 checksums and signing/verification status. Store-specific packaging/export compliance starts only if stores enter scope.
  3. Prove no production files, archive passwords or private signing material are tracked; use receipts keyed to exact source and package hashes.
**Plans**: TBD

## Progress

Phase 1 first. After that, archive encryption/volumes, everyday formats, and age validation can be planned in parallel where they don't modify the same archive APIs. Phase 4 is the desktop cutover, not final parity. Phase 8 waits for the required verification tracks.

| Phase | Plans Complete | Status | Completed |
|---|---|---|---|
| 1. Compatibility Baseline | 0/1 | Ready to execute | - |
| 2. Protected Archives and Split Volumes | 0/TBD | Not started | - |
| 3. Everyday Formats and Archive Editing | 0/TBD | Not started | - |
| 4. Native Desktop Cutover | 0/TBD | Not started | - |
| 5. Full Upstream Format and UI Coverage | 0/TBD | Not started | - |
| 6. Usable Mobile Archive Workflows | 0/TBD | Not started | - |
| 7. Post-Quantum Archive UX | 0/TBD | Not started | - |
| 8. Release and Parity Audit | 0/TBD | Not started | - |
