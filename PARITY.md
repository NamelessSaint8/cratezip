# CrateZip compatibility and release gates

Reference: upstream 7-Zip 26.06, the installed `7zz` and the Windows 7-Zip desktop product. A fixture that opens in CrateZip is not alone evidence of parity. Tests should compare results and exit behavior against upstream, on each applicable platform. No production archives or passwords belong in the repository.

## 1.0 desktop scope

The desktop targets are macOS on Apple Silicon, Windows on x64 and ARM64, and Linux on x64 and ARM64. The table describes the verified capabilities and known gaps. See [platform test results](PLATFORM-TESTS.md) for platform-specific evidence.

- Create Archive accepts Finder and Explorer drops. Direct extraction by dropping onto the extraction strip has a Linux ARM64 receipt. Finder and Explorer have verified menu and picker extraction workflows.
- Short `a` and `u` can write one separate ZIP or 7z using `-u- -uACTION!OUTPUT` while preserving the base. Multiple output combinations and anti-items remain open.
- The Windows keyboard checks cover Explorer Open Archive and Extract Here and the CrateZip browser's Test and Extract actions.
- The full 7-Zip matrix and commercial store packages are later work.

| Capability | Current coverage | Next acceptance evidence |
| --- | --- | --- |
| ZIP listing, verification, extraction and creation | Stored/Deflate read; Deflate write | ZIP64 and external codec fixtures; compare metadata, bytes, and exit behavior. |
| ZIP passwords | Read/test/extract for WinZip AES and ZipCrypto; single ZIP and numbered stream regression fixtures | Verify desktop prompt and shell action on all three platforms. WinZip AES-256 creation interoperates with 7-Zip; verify remaining desktop password flows. |
| 7z archives | Native AES-256 read/write with optional filename protection. Deflate64 read verified on macOS and Windows ARM64. | More solid and multi-folder combinations, encoder and filter graphs, and GUI acceptance. |
| Multi-volume | Read and write numbered ZIP/7z; read classic non-ZIP64 spanned ZIP and native RAR | Classic spanned ZIP creation, ZIP64 spans, broad boundary coverage |
| Everyday container/stream formats | TAR, GZIP, BZIP2, XZ, LZIP, Zstandard and compressed TAR read/write; LZMA-Alone read only | Broader real fixtures, metadata, dictionary variants, memory benchmarks, and desktop acceptance. |
| RAR | Read-only. RAR5 solid, encrypted data/headers, and genuine encrypted multipart fixtures; legacy RAR3 compressed, solid, and old-style volumes compared against RARLab | Expand independent legacy tests, filename encodings, filter/dictionary coverage, and desktop/mobile acceptance. |
| Linux packages and filesystems | Read-only Debian, ordinary RPM, initramfs, SquashFS v4 and Type 2 AppImage | Expand codecs and variants; no package signature or boot/install validation |
| Other upstream formats | Single-image Copy WIM creation and editing, WIM Copy/XPRESS/LZX reads, solid LZMS ESD, split SWM, static NSIS files, Android sparse v1, AR, newc/CRC/odc/binary CPIO, Store/MSZIP/LZX/Quantum CAB, native CAB sets, Windows 7z self-extractors with supplied SFX modules, and primary ISO9660. | Multi-image WIM edits, WIM alternate streams and NT metadata restoration, broader NSIS and image variants. See the scoped cases in `.planning/COMPATIBILITY.tsv`. |
| Apple disk images | Read-only UDIF GPT/zlib with HFS+ or multi-volume APFS, v2 AES password DMGs, and legacy sparse images. Native Windows ARM64 CLI tests cover HFS+ and APFS sparse bundles. | ASIF, encrypted sparse, APFS filesystem encryption, and installed Windows picker coverage. |
| Archive management and metadata | Browse, test, extract, create, edit, Unicode listfiles, timestamp-based ZIP/7z/WIM updates, four explicit file overwrite modes, ten pinned hash algorithms, and an LZMA2 benchmark. | Remaining 7-Zip options, exact output and exit behavior, advanced update rules, links and metadata. |
| Desktop and file manager | Dioxus app, platform packaging, and read-only FAR plugin. FAR 3.0.6765 ARM64 and emulated x64 browsed and extracted a Unicode-named ZIP member in Windows 11. | Direct extraction drops in Finder and Explorer, FAR editing and protected archives, legacy Windows, and localization. |
| Distribution | Local macOS bundle; package workflow defined | Build and smoke-test macOS arm64 and Windows/Linux x64/arm64, confirm macOS signing/notarization and platform prerequisites, add project license and third-party notices before any public release. |

For extraction regressions, require identical payload bytes or hashes, all entries accounted for, no overwrite, and no published folder on failure. Check that a missing volume, wrong password, tampering, or corrupted metadata fails without success output. For crash triage, record the exact package/build and whether it was opened through the real desktop session; a runner invoking the executable directly is not the Finder entry point.

Post-quantum age envelopes are available in the CLI and desktop app. Both can generate an identity, seal an archive, and restore it. Integrated key storage and direct multi-volume envelopes remain open.
