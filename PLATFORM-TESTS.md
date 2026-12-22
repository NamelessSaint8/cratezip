# Seven 0.3.2 platform verification

This table records the 0.3.2 preview only. Starting in 0.3.3, macOS supports Apple Silicon only; the 0.3.2 Intel result is historical. These are local developer builds, not signed public releases. A compiled file
does not prove it runs on the platform.

| Platform | Evidence | Still unverified |
| --- | --- | --- |
| macOS ARM64 | Desktop and CLI-only tests passed. Packaged app launched. Package CLI extracted a synthetic four-part 7z starting with part 002 into a new sibling folder; bytes matched. | Finder drag/drop and Services, clean installation and notarization. |
| macOS x64 | App, portable ZIP and PKG built; app signature checked. Intel CLI created, tested, and extracted a synthetic ZIP under Rosetta. | Native Intel hardware, GUI and installer. |
| Windows x64 and ARM64 | Both CLI and GUI executables cross-compiled. Portable ZIP integrity verified. Each installer was unpacked and its two executables matched its target binaries byte for byte. | Native Windows start, drag/drop, installer/uninstaller and Explorer context menu. |
| Linux | Ubuntu 24.04 ARM64 and x64 passed all nine desktop and headless tests, produced portable and installer archives, and launched under Xvfb. x64 ran under Docker emulation. | Interactive native file picking, drag/drop, and file-manager integration. |
| Android ARM64 | ARM64 APK signature verified; the exact APK launched on an API 36 ARM64 emulator and opened the system file picker. | Physical-device acceptance, archive round trip, encrypted workflows, and Play signing. |
| iOS Simulator ARM64 | SwiftUI previews with Files pickers built and linked against the Rust engine. Plist, executable platform and ad hoc signature checked. | Simulator startup blocked the runtime check. Real iPhone/iPad signing, install and device workflow are not verified. |

The phone prototypes don't yet have desktop feature parity. Desktop encrypted
ZIP reading and age protection are separate from native password-encrypted
7z, which is not implemented. Classic ZIP spans (`.z01`) are not covered.

## 0.3.3 macOS Apple Silicon release gate

- The desktop and CLI-only suites passed on Apple Silicon (nine tests each).
- The macOS packaging script and Rust library both rejected an explicit Intel Mac target.
- Unpacked the portable ZIP and installer; each bundled executable was arm64 only and each app bundle passed signature verification. The installer declares an arm64-only host requirement.
- The portable app launched on macOS 27.2.1 and its exact executable created and extracted a synthetic 7z with matching bytes. The installer was inspected, not installed.
- Both checksums are recorded with the local builds. This does not establish runtime behavior on a future macOS release or public notarization.

## 0.3.7 DMG preview

- 40 tests passed in each Apple Silicon build (desktop and CLI-only) and in a
  Linux ARM64 CLI-only container. The same Apple-generated UDIF GPT/zlib HFS+
  and APFS fixtures ran in all three builds.
- The HFS+ fixture lists, tests, and extracts even if the UDIF trailer crosses
  numbered parts. 7-Zip 26.06 extracted identical contents for both ordinary
  files. The Applications symlink was reported and not created. The APFS and
  oversized-plist controls failed without publishing an output folder.
- The exact packaged Apple Silicon executable listed, tested, and extracted the
  fixture. Bundle architecture and ad hoc signature verified; installer checked
  but not installed. Interactive GUI, notarization, Windows and mobile runtime
  were not verified for this release.

## 0.3.8 Apple disk-image preview

- All 49 tests passed in both Apple Silicon test builds and the native-architecture
  Linux ARM64 CLI container, including Apple
  UDZO/GPT/HFS+, single-volume APFS, AES-128/256 password DMGs, and both
  legacy sparse formats. APFS regular-file output matched 7-Zip 26.06.
- Apple-generated sparse and password-protected fixtures cover APFS as well
  as HFS+. Tests refuse symlinked sparse-bundle metadata/bands, skip filesystem
  links, and reject bad passwords and truncated input without publishing output.
- The exact portable Apple Silicon executable tested a plain APFS DMG,
  rejected a bad password, and extracted encrypted APFS and both sparse
  containers. Bundle signature and architecture checked; installer inspected,
  not installed. The new interactive folder picker, notarization, native
  Windows, and mobile runtime were not verified.

## 0.3.9 multi-volume APFS and Windows sparse bundles

- Both macOS builds and the Linux ARM64 CLI each passed 52 tests. A two-volume
  Apple APFS DMG exposes each
  volume by its display name and extracts into separate numbered folders. 7-Zip
  returned identical bytes for the same-named test file in each volume. The exact
  packaged Apple Silicon CLI selected one volume and left the other out.
- Windows x64 and ARM64 CLI and sparse integration test executables cross-built.
  Native Windows execution, junction and hard-link tests on NTFS, and the
  desktop volume/bundle pickers were not verified. The package was not installed.
- Wine 10 on emulated Linux amd64 ran the Windows x64 CLI and extracted both
  HFS+ and APFS sparse bundles byte-for-byte. Five Windows integration tests
  passed, including refusal of hard-linked members. Wine could not create the
  synthetic NTFS junction, so that check did not reach CrateZip. This is not
  native Windows proof. Wine 8 did not start the Rust binary due to a missing
  `bcryptprimitives.dll`.

## 0.3.9 follow-up verification

- A native Windows 11 ARM64 build in UTM read and extracted both sparse-bundle types. It refused reparse points and hard-linked members.
- Physical Android and iPhone passed browsing, multipart extraction through folder and file selections, ZIP creation, picker cancellation and missing-volume rejection. Both devices produced matching file hashes. Android also verified the input byte limit with a non-seekable provider and removed a staged result during an active cancellation.
- Hybrid age interoperability with Go age 1.3.1 passed on macOS, Windows and Linux ARM64. The macOS desktop generated an identity, restored an archive from a backup copy, and cancelled an active restore before publication.
- Desktop cutover still has native drag-and-drop and packaging checks open. The upstream matrix still has open format, shell and CLI cases.
