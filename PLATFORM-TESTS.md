# Seven 0.3.2 platform verification

These are local developer builds, not signed public releases. A compiled file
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
