# Roadmap: Seven / 7-Zip replacement

## Overview

Earn “I can uninstall 7-Zip” for the declared desktop workflows first, then close the long tail and audit full upstream parity. Scope is [7-Zip 26.06](https://www.7-zip.org/) and its captured platform surfaces, not every archive format ever made. A decision to defer a legacy integration doesn't make it verified; record exceptions by name.

**Milestones:** Finish the next compatibility batch and Phase 4 archive creation drag checks, verify the exact packages, and release CrateZip 1.0. Release free downloads on GitHub before store submission. Continue full pinned upstream parity in a later version.

## Phases

- [x] **Phase 1: Compatibility Baseline** - Record upstream capabilities and make parity reproducible. (completed 2026-12-15)
- [x] **Phase 2: Protected Archives and Split Volumes** - Make password-protected ZIP and 7z safe to exchange with upstream. (completed 2026-12-15)
- [x] **Phase 3: Everyday Formats and Archive Editing** - Replace the common desktop and CLI workflows people use each day. (completed 2026-12-15)
- [x] **Phase 4: Native Desktop Cutover** - Prove the installed desktop app can replace the daily 7-Zip workflow. (completed 2026-12-17)
- [ ] **Phase 5: Full Upstream Format and UI Coverage** - Close the long tail without calling partial support full parity.
- [x] **Phase 6: Usable Mobile Archive Workflows** - Use device-native document providers instead of assuming desktop file access. (completed 2026-12-16)
- [x] **Phase 7: Post-Quantum Archive UX** - Verify the separate hybrid age workflow on supported platforms. (completed 2026-12-16)
- [x] **Phase 8: Release and Parity Audit** - Ship with reproducible evidence and an honest support contract. (1.0 released 2026-12-17)
- [ ] **Phase 9: Technical Debt Remediation and Quality Gates** - Meet the shared engineering quality policy using CodeScene, measured regression gates and behavior-preserving remediation.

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

- [x] 01-01: Build and verify the pinned compatibility baseline.

### Phase 2: Protected Archives and Split Volumes

**Goal**: Make password-protected ZIP and 7z safe to exchange with upstream.
**Depends on**: Phase 1
**Requirements**: ENC-01, VOL-01, ENC-02
**Success Criteria** (what must be TRUE):

  1. Use both Seven→7-Zip and 7-Zip→Seven for encrypted single and multipart archives, non-ASCII passwords and intact payloads.
  2. No-password upstream listing must not expose internal names in filename-private mode, including directory-only fixtures. Contents-only mode must behave distinctly.
  3. Wrong or absent password, missing piece, cancel, truncation or corruption produces an actionable error and no finished output. Report format-specific integrity limits without claiming native AES-256 7z is authenticated encryption.

**Plans**: 0/3 plans executed

Plans:

**Wave 1**

- [x] 02-01: Verify reciprocal encrypted ZIP and 7z interoperability.
- [x] 02-02: Verify numbered ZIP and 7z and the classic split ZIP reader.

**Wave 2** *(blocked on Wave 1 completion)*

- [x] 02-03: Verify cancellation, failure safety, and CLI and desktop behavior.

### Phase 3: Everyday Formats and Archive Editing

**Goal**: Replace the common desktop and CLI workflows people use each day.
**Depends on**: Phase 1
**Requirements**: FMT-01, MGR-01, MGR-02
**Success Criteria** (what must be TRUE):

  1. The five-format cutover gate is 7z, ZIP, TAR and GZIP create/read plus RAR/RAR5 list/test/extract. Cover solid, protected and split RAR inputs; do not promise RAR creation. Golden fixtures compare file hashes and supported metadata against independent tools.
  2. An interrupted update leaves the original archive intact; flat extraction and name collisions use an explicit policy.
  3. Tests also cover ZIP64, BZIP2 and XZ, nested tarballs, mixed solid archives and long-path/case collision scenarios; remaining upstream formats stay required in Phase 5.

**Plans**: 4/4 plans executed

**Wave 1**

- [x] 03-01-PLAN.md — Verify everyday formats and export independent fixtures.

**Wave 2**

- [x] 03-02-PLAN.md — Add member selection, hashes, metadata reports and flat extraction.

**Wave 3**

- [x] 03-03-PLAN.md — Add transactional ZIP and 7z editing.

**Wave 4**

- [x] 03-04-PLAN.md — Verify compression settings and run Windows ARM64 acceptance.

### Phase 4: Native Desktop Cutover

**Goal**: Prove the installed desktop app can replace the daily 7-Zip workflow.
**Depends on**: Phases 2 and 3
**Requirements**: DESK-01, DESK-02, DESK-03
**Success Criteria** (what must be TRUE):

  1. Clean install and cold launch per OS, real Finder/Explorer/Linux file-manager actions, no-overwrite extraction, and uninstall/upgrade checks produce receipts.
  2. The five everyday formats must pass the installed workflow gate. A large generated protected archive opens from a non-first part, matches payload hashes, preserves its volumes and shows progress. Use synthetic data for repeatable cutover testing.
  3. A focused side-by-side run completes the covered workflows. Any blocking issue or required 7-Zip fallback keeps replacement status open.

**Plans**: Four completed for the 1.0 desktop scope.

- [x] 04-01-PLAN.md — Stage desktop extraction with measurable progress and cancellation.
- [x] 04-02-PLAN.md — Verify installed packages, portability and file-manager actions.
- [x] 04-03-PLAN.md — Compare covered workflows and verify cutover.
- [x] 04-04-PLAN.md — Verify native Finder and Explorer archive creation drops.

[Phase 4 verification](phases/04-native-desktop-cutover/04-VERIFICATION.md)

### Phase 5: Full Upstream Format and UI Coverage

**Goal**: Close the long tail without calling partial support full parity.
**Depends on**: Phases 1 and 3
**Requirements**: LONG-01, LONG-02, LONG-03
**Success Criteria** (what must be TRUE):

  1. Track disk images, installer formats, WIM/ESD variants, archives such as CAB and CPIO, and format behaviors from exact captures rather than extension counts.
  2. Validate normal format artifacts and upstream compatibility without running generated self-extractors as part of ordinary extraction. Document FAR/legacy OS and localization decisions instead of assuming exclusions.
  3. Run the pinned complete matrix, including exit behavior and upgrade regression; no blanket 100% claim while a scoped row is open.

**Plans:** Fourteen completed. Plan 05-14 closed the Phase 5 batch for 1.0. The remaining upstream cases are planned for a later version.

- [x] 05-01 Pin the exact inventories and produce independent replay fixtures.
- [x] 05-02 Implement legacy CPIO and static Windows 7z SFX reading.
- [x] 05-03 Run platform acceptance, upgrade replay and security verification.
- [x] 05-04 Implement the pending readers and capture scoped parity evidence.
- [x] 05-05 Add and verify ordinary WIM writes, CAB variants, the FAR panel, and short CLI commands.
- [x] 05-06 Verify timestamp-based updates, Unicode listfiles, explicit overwrite modes, and binary stdin.
- [x] 05-07 Verify numbered edits and metadata preservation in ordinary multi-image WIM archives.
- [x] 05-08 Verify WIM image-selection switches for reads and ordinary edits.
- [x] 05-09 Verify WIM image creation and removal, XML members and extended metadata preservation.
- [x] 05-10 Verify WIM metadata capture, relative symbolic links and Windows discretionary ACL restoration.
- [x] 05-11 Verify moves across WIM images, rebased junctions and absolute links, and Windows ownership and audit ACL restoration.
- [x] 05-12 Add installed Windows Explorer workflows, selected extraction, CLI message routing and scoped exit behavior.
- [x] 05-13 Verify update policies, extraction interruption and multi-item Explorer workflows.
- [x] 05-14 Verify alternate ZIP and 7z update outputs, Windows keyboard workflows and scoped CLI edge cases for 1.0.

[Verification](phases/05-full-upstream-format-and-ui-coverage/05-VERIFICATION.md) · [Remaining work](phases/05-full-upstream-format-and-ui-coverage/05-GAPS.md)

**Disk image sequence:** The read-only Apple image slice lists, tests and
extracts HFS+ and APFS (including multiple volumes in one container) without mounting.
Synthetic Apple fixtures cover UDZO/GPT, v2 AES password-protected DMG, legacy
`.sparseimage` and `.sparsebundle`. The native Windows ARM64 sparse-bundle CLI
tests passed. Scope ASIF, encrypted sparse, filesystem-level APFS encryption
separately. The Android sparse v1 fixture now passes its reader replay.

### Phase 6: Usable Mobile Archive Workflows

**Goal**: Use device-native document providers instead of assuming desktop file access.
**Depends on**: Phases 2 and 3
**Requirements**: MOB-01, MOB-02, MOB-03
**Success Criteria** (what must be TRUE):

  1. One tiny three-volume fixture with a neighboring different-stem set verifies folder-granted auto-linking from .002 and individual multi-select with a separate destination.
  2. A missing middle part or cancel never publishes an output. Use a bounded cache and test a non-seekable provider; no assumption of access to Android Downloads as a folder tree.
  3. Real device acceptance is separate from a signed APK, emulator or Simulator build; test device/stores only within authorized distribution scope.

**Plans:** 4/4 plans complete

- [x] 06-01 Pin the multipart fixtures and bound staged extraction.
- [x] 06-02 Implement the Android document-provider workflows.
- [x] 06-03 Implement the Apple Files workflows.
- [x] 06-04 Complete physical device acceptance and security verification.

[Verification](phases/06-usable-mobile-archive-workflows/06-VERIFICATION.md) · [Security review](phases/06-usable-mobile-archive-workflows/06-SECURITY.md)

### Phase 7: Post-Quantum Archive UX

**Goal**: Verify the separate hybrid age workflow on supported platforms.
**Depends on**: Phase 1
**Requirements**: PQ-01, PQ-02
**Success Criteria** (what must be TRUE):

  1. Bidirectional interoperability with pinned upstream Go age (current reference 1.3.1) and explicit recorded hybrid recipient type.
  2. A wrong key, truncated envelope, cancelled operation or existing output never publishes plaintext. Verify real restore from a backed-up key.
  3. Status and UI clearly distinguish .age wrapping from native .7z/ZIP. Do not claim FIPS validation or blanket quantum-proof behavior.

**Plans:** 2/2 plans complete

- [x] 07-01 Reuse the publication guard for active desktop transfer cancellation.
- [x] 07-02 Verify pinned Go age interoperability, backup recovery, and desktop flows.

[Verification](phases/07-post-quantum-archive-ux/07-VERIFICATION.md) · [Security review](phases/07-post-quantum-archive-ux/07-SECURITY.md)

### Phase 8: Release and Parity Audit

**Goal**: Ship with reproducible evidence and an honest support contract.
**Depends on**: Phase 4 drag acceptance, plan 05-14, and completed Phases 6 and 7
**Requirements**: REL-01, REL-02
**Success Criteria** (what must be TRUE):

  1. Release CrateZip 1.0 with a versioned matrix of verified support. Audit the remaining upstream cases for a later version.
  2. Release artifacts carry SHA-256 checksums and signing and verification status. After the public release, apply the [store pricing plan](phases/08-release-and-parity-audit/08-CONTEXT.md#distribution-and-planned-pricing) during store-specific packaging and submission.
  3. Prove no production files, archive passwords or private signing material are tracked; use receipts keyed to exact source and package hashes.

**Plans:** Two completed. Both Apache 2.0 Mac packages passed notarization and Gatekeeper. GitHub serves the verified 1.0.0 packages and source.

- [x] 08-01 Run the source-preview preflight and credential scan.
- [x] 08-02 Validate and publish the approved release candidate.

[Verification](phases/08-release-and-parity-audit/08-VERIFICATION.md) · [Security review](phases/08-release-and-parity-audit/08-SECURITY.md)

### Phase 9: Technical Debt Remediation and Quality Gates

**Goal:** Bring CrateZip's production, test and fixture code to the standing engineering quality objectives while preserving archive and platform contracts.

**Requirements:** QUAL-01 through QUAL-06

**Depends on:** Phase 8 (1.0 release baseline)

**Success criteria:**

1. CodeScene project 89507 and the local inventory are reconciled with the actual release-derived source. Scored-file mean is at least 9.75 and each score at least 9.50, subject to owner-approved contract exceptions. New code passes the native CodeScene 10/10 gate.
2. Comparable production metrics meet the versioned targets in [QUALITY.md](../QUALITY.md), including mandatory mean complexity below 3 with a stretch objective below 2, maximum complexity at most 15, the owner-reviewed first-party MI reference with standing improvement milestones, zero measured duplication and full architecture-rule compliance.
3. Overall production line coverage is at least 80%, critical modules at least 90%, and native CodeScene new/changed coverage at least 95%. Platform-specific and unsupported measurement scopes are explicit.
4. All affected normal entry points, failure and cancellation paths, upstream interoperability, device storage and native platform checks pass. The actual CI and CodeScene checks pass without weakened scoring or coverage scope.

**Plans:** Six first-party remediation batches and the isolated pinned WIM dependency follow-up. Review and tighten the measured non-regression reference after each verified improvement.

- [x] 09-01 Establish the CodeScene and pinned quality baseline, integrate existing policy, and add portable spanned ZIP regression coverage.
- [x] 09-02 Reconcile the release and quality PR source, verify real coverage submission and measured deficits, and validate normal and failing CI checks.
- [x] 09-03 Remediate the CLI, archive core, and transactional archive edit hotspots.
- [x] 09-04 Remediate format readers/writers, WIM metadata, split volumes and security-sensitive paths.
- [x] 09-05 Remediate desktop, Android, iOS and native integration workflows with platform coverage.
- [x] 09-06 Close first-party scored-file, duplication, complexity and coverage gaps against the owner-reviewed references and verify the protected merge.
- [ ] 09-07 Finish acceptance of the isolated pinned WIM dependency before integration.

[Baseline and execution plan](phases/09-technical-debt-remediation-and-quality-gates/09-01-PLAN.md) · [CodeScene inventory](phases/09-technical-debt-remediation-and-quality-gates/09-CODESCENE-BASELINE.tsv)

## Progress

CrateZip 1.0.0 is live on GitHub. Store packaging and the remaining parity audit follow the desktop release.

| Phase | Plans Complete | Status | Completed |
|---|---|---|---|
| 1. Compatibility Baseline | 1/1 | Complete    | 2026-12-15 |
| 2. Protected Archives and Split Volumes | 3/3 | Complete    | 2026-12-15 |
| 3. Everyday Formats and Archive Editing | 4/4 | Complete    | 2026-12-15 |
| 4. Native Desktop Cutover | 4/4 | Complete for 1.0 | 2026-12-17 |
| 5. Full Upstream Format and UI Coverage | 14/14 | 1.0 batch complete | 2026-12-17 |
| 6. Usable Mobile Archive Workflows | 4/4 | Complete    | 2026-12-16 |
| 7. Post-Quantum Archive UX | 2/2 | Complete    | 2026-12-16 |
| 8. Release and Parity Audit | 2/2 | Complete for 1.0 | 2026-12-17 |
| 9. Technical Debt Remediation and Quality Gates | 6/7 | First-party merged, isolated WIM pending | — |
