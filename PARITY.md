# Seven compatibility and release gates

Reference: upstream 7-Zip 26.06, the installed `7zz` and the Windows 7-Zip desktop product. A fixture that opens in Seven is not alone evidence of parity. Tests should compare results and exit behavior against upstream, on each applicable platform. No production archives or passwords belong in the repository.

| Capability | Current coverage | Next acceptance evidence |
| --- | --- | --- |
| ZIP listing, verification, extraction and creation | Stored/Deflate read; Deflate write | ZIP64 and external codec fixtures; compare metadata, bytes, and exit behavior. |
| ZIP passwords | Read/test/extract for WinZip AES and ZipCrypto; single ZIP and numbered stream regression fixtures | Verify desktop prompt and shell action on all three platforms. Add AES creation and confirm upstream can decode it. |
| 7z archives | Copy, LZMA/LZMA2 read; basic LZMA2 write | Encrypted file data and encrypted headers, solid/multi-folder combinations, more codec and filter graphs; include wrong, absent, and non-ASCII credentials on split and single fixtures. |
| Multi-volume | Read numbered pieces of a continuous ZIP or 7z byte stream | Add volume creation, classic spanned ZIP, volume-boundary/ZIP64 combinations, and upstream byte-for-byte comparisons. |
| Other formats | Not implemented | Create a manifest against upstream `7zz i`; separate read-only formats from read/write ones and test named variants. |
| Archive management and metadata | Basic browse/test/extract/create only | Add/update/delete, selective operations, recursion/patterns, overwrite choices, links/metadata semantics, SFX and benchmarks; document intentional safety differences. |
| Desktop and file manager | Dioxus app and platform package scripts exist | Clean macOS Finder Services, Windows Explorer, Linux Dolphin/Nautilus; exercise cold/warm launch, non-first volume, correct and wrong passwords, uninstall, and portable launch without registering menus. |
| Distribution | Local macOS bundle; package workflow defined | Build and smoke-test macOS arm64 and Windows/Linux x64/arm64, confirm macOS signing/notarization and platform prerequisites, add project license and third-party notices before any public release. |

For extraction regressions, require identical payload bytes or hashes, all entries accounted for, no overwrite, and no published folder on failure. Check that a missing volume, wrong password, tampering, or corrupted metadata fails without success output. For crash triage, record the exact package/build and whether it was opened through the real desktop session; a runner invoking the executable directly is not the Finder entry point.

Post-quantum age envelopes are available in the CLI and desktop app. Both can generate an identity, seal an archive, and restore it. Integrated key storage and direct multi-volume envelopes remain open.
