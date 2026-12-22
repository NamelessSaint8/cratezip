---
phase: technical-debt-remediation-and-quality-gates
plan: "05"
status: complete
completed: 2026-12-22
requirements: [QUAL-02, QUAL-03, QUAL-04, QUAL-05, QUAL-06]
---

# Desktop, mobile and native integration

CrateZip retains native picker, drop, selection, archive creation, extraction, cancellation, integrity and desktop shell behavior. Windows ARM64 installer and FAR ABI acceptance, Windows drag-and-drop owner confirmation and scoped native Linux drop replays are recorded. The physical Android acceptance used verified adopted and portable microSD paths. The current Android emulator production report covers 362/365 lines, with the existing provider signature exception retained. [Windows drag](evidence/windows-drag-owner-acceptance.json) · [Linux native drop](evidence/fd45fd5-linux-compact-replay.json) · [Android device](evidence/5373ddc-android-device.json).

On the owner-authorized physical 12.9-inch iPad Pro, the exact `b2e665c` Rust engine and SwiftUI preview ran all six file-picker tests on iPadOS 27.2.1. A separate Apple Development-signed app container held only generated fixtures. Browse after cancellation, input and destination cancellation, ZIP creation, folder-granted extraction, missing-volume rejection and out-of-order individual split-part selection passed in 260.574 seconds. Both extracted trees and the created ZIP match the expected hashes and contents. Input files remain byte-identical, with no unexpected output or staging residue. The temporary app and XCTest runner were removed after evidence recovery. [Physical iPad receipt](evidence/b2e665c-physical-ipad-receipt.json).

The real device smoke closes the outstanding physical Apple acceptance requirement. Exact hosted simulator and CodeScene coverage decisions are tracked in [09-06](09-06-PLAN.md).
