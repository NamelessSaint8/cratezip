# CrateZip

<img src="assets/branding/CrateZip-logo.svg" alt="CrateZip" width="460">

CrateZip is a Rust archive manager with a desktop app and a command-line interface for macOS, Windows, and Linux. It runs independently of 7-Zip. Use 7-Zip as a comparator if you're testing archive compatibility.

**[Download CrateZip](https://github.com/NamelessSaint8/cratezip/releases/latest)** for Apple Silicon Macs, Windows (x64 or ARM64), and Linux (x64 or ARM64). Choose an installer for file-manager integration or a portable package to run directly.

The Android and iOS projects are device-tested previews. See the [format matrix](PARITY.md), [test results](PLATFORM-TESTS.md), and [license](LICENSE).

CrateZip is licensed under the [Apache License 2.0](LICENSE). See [NOTICE](NOTICE) for attribution. Earlier releases retain their [MIT license](LICENSE-MIT). Third-party components carry their own licenses.

All contributors follow the [engineering quality policy](QUALITY.md) and [technical debt remediation plan](.planning/phases/09-technical-debt-remediation-and-quality-gates/09-01-PLAN.md).

## Development toolchain

Run `rustup update stable` from the repository root. Development, CI and release packaging follow the repository's Rust stable channel. The root crate and FAR plugin require Rust 1.101.0 or later. [Toolchain configuration](rust-toolchain.toml) · [Coverage verification](QUALITY.md)

See the [migration report](.planning/quick/261224-ta3-rust-1-101-migration/261224-ta3-SUMMARY.md) for the Rust 1.101.0 platform checks and measurements.

## Open the app

On macOS, builds require Apple Silicon (arm64). Intel Macs and Rosetta are not supported by new Mac packages. Windows and Linux targets are unchanged. Build and open the app with these commands.

```sh
./scripts/bundle-macos.sh
open dist/CrateZip.app
```

The script ad hoc signs the app for local use. During development, `cargo run --locked` launches the desktop interface directly. Build with `--no-default-features` for a CLI-only executable.

## Packages and file-manager actions

The installer adds CrateZip file-manager actions for opening and extracting archives. Right-click one archive or any one of its numbered parts. Extract Here reads the entire set and creates a new folder in the same directory. Portable packages run after unpacking and omit file-manager setup.

| Platform | Portable | Installer and context menu |
| --- | --- | --- |
| macOS | Unzip and open `CrateZip.app` | Install the `.pkg` for your user in `~/Applications` or for all users in `/Applications`. Right-click in Finder and look under **Services**. If the services are missing after installation, run `/System/Library/CoreServices/pbs` to refresh the list, then check **Keyboard → Keyboard Shortcuts → Services** in System Settings. |
| Windows | Unzip and open `cratezip-gui.exe` | Run the setup executable. On Windows 11, Explorer may show **Open Archive in CrateZip**, **Extract Here**, **Extract To**, and **Compress with CrateZip** under **Show more options**. **Open Archive** and **Extract Here** can act on multiple selected archives, with a window for each. The installer and uninstaller operate for the current user. |
| Linux | Unpack and run `bin/cratezip-gui` | Unpack the installer and run `./install.py` with Python 3. Look for **CrateZip** in Dolphin and **Scripts** in Nautilus. The native picker uses the desktop’s XDG portal backend. The installer prints the uninstall command. |

Build packages on each target OS. The [test workflow](.github/workflows/tests.yml) is separate from local package builds. The package workflow is manual while public binary-distribution notices and native acceptance are being finished.

| Platform | Build command | Requirements |
| --- | --- | --- |
| macOS | `./scripts/package-macos.sh` | Xcode command-line tools. The installer is unsigned. |
| Windows | `./scripts/package-windows.ps1` | MSVC build tools and NSIS. Running the app requires WebView2. Pass `-Target aarch64-pc-windows-msvc` for ARM64. |
| Linux | `./scripts/package-linux.sh` | GTK 3, WebKitGTK 4.1, libxdo, and the Dioxus desktop build dependencies. The portable app uses the system webview. |

The macOS package workflow sanitizes embedded Rust build paths. To reproduce that build locally on stable, run `CARGO_PROFILE_RELEASE_TRIM_PATHS=object ./scripts/package-macos.sh`.

## Archives

| Format | Browse and test | Extract | Create |
| --- | --- | --- | --- |
| ZIP | Stored and Deflate, WinZip AES and legacy ZipCrypto reads | Yes | Deflate, optional WinZip AES-256 |
| 7z | Copy, LZMA/LZMA2, Deflate64, native AES-256, and additional library-provided coders | Yes, including verified encrypted splits | LZMA2, optional AES-256 with encrypted names |
| Windows 7z self-extractors | Standard console and GUI stubs with a 7z payload immediately after the PE sections | Yes, as archive data | With a supplied 7-Zip SFX module |
| NSIS installers | Static embedded files in supported Deflate, BZIP2 and LZMA installers | Regular files | No |
| Windows WIM, ESD and SWM | Copy, XPRESS, LZX and solid LZMS reads, including split WIM sets | Files, directories, timestamps, hard links, and opt-in symlinks, Windows junctions, security descriptors and NTFS streams | Single- and multi-image WIM creation and edits with Copy |
| Android sparse images | Version 1 data, fill, zero and CRC chunks | One expanded raw image | No |
| TAR and compressed TAR | Plain TAR and TAR wrapped in GZIP, BZIP2, XZ, LZIP, or Zstandard | Regular files and directories | Yes |
| GZIP, BZIP2, XZ, LZIP, Zstandard | Single decoded payload | Yes | One regular input file |
| Legacy LZMA-Alone (`.lzma`) | Yes | Yes | No |
| RAR / RAR5 | Yes, including password protection and recognized volume sets | Regular files and directories | No |
| AR and CPIO | Common/BSD/GNU AR; standalone newc, CRC, portable ASCII (odc) and binary CPIO in both byte orders | Regular files and directories | No |
| Debian `.deb` | Inner metadata and payload, under `control/` and `data/` | Regular files and directories | No |
| RPM | Ordinary newc/CRC payload, including GZIP, XZ, Zstandard and BZIP2 | Regular files and directories | No |
| Initramfs / compressed CPIO | newc/CRC with trailers, raw/GZIP/Zstandard segments, including mixed members | Regular files and directories | No |
| SquashFS / Type 2 AppImage | Little-endian SquashFS 4.0 (up to 256 directories in preview); AppImage filesystem only | Regular files and directories | No |
| CAB | Stored, MSZIP, LZX and Quantum, including native cabinet sets | Regular files | No |
| Apple DMG | UDIF with HFS+ or APFS (including multi-volume APFS containers); GPT/zlib verified, including v2 AES-128/256 password wrappers | Regular files and directories | No |
| Apple legacy sparse images | Unencrypted `.sparseimage` or `.sparsebundle`, HFS+ or APFS | Regular files and directories | No |
| ISO9660 | Primary ISO9660 directory tree | Regular files and directories | No |
| Classic spanned ZIP | Non-ZIP64 `.z01` / `.zip` sets | Yes | No |
| Numbered byte splits | Any supported inner format where the parts form one stream | Yes, in one operation | ZIP and 7z in a new parts folder |

Keep numbered parts together in one directory and open any part. CrateZip reads the volumes directly as one seekable stream and uses the inner archive format. **Extract here** creates a folder beside the archive, using its name without the archive extension or part number. If the name already exists, CrateZip adds a number. **Extract to…** lets you choose the destination. The new folder appears after extraction succeeds.

Keep split WIM files together under their original names. Multi-image WIM and ESD files use numbered directories for each image. WIM edits retain existing security descriptors, hard-link groups, named streams, reparse data and tagged metadata. Rebuilt archives use Copy and regenerate any existing integrity table.

WIM extraction restores regular-file hard links and timestamps. With `-snl`, it also restores relative symbolic links whose targets exist in the extracted image. It rebases absolute symlinks and Windows junctions marked with WIM reparse fixups to that image's explicit output path. Link and ACL restoration require a new destination directory and archive paths.

On Windows, `-sns` restores named NTFS streams and `-sni` restores discretionary ACLs. Use `--wim-full-security` to also restore archived ownership, primary group and audit ACLs. This requires a Windows token authorized to apply the requested metadata. CrateZip checks that it can recover access to staged files before publishing. Other security and reparse types remain archive-only.

NSIS extraction reads stored files without running the installer. NSIS input is limited to 128 MiB, with a 64 MiB decoded limit per compressed file or solid stream.

Keep a native CAB set together under its original filenames. Open any cabinet in the set to browse or extract its combined contents.

CrateZip supports WinZip AES-256 and native 7z AES-256 creation. ZIP member names
remain visible. For filename privacy, choose 7z and enable **Encrypt file names**.
This uses the native 7z format, not the separate age envelope. Use a strong unique
password. The desktop app masks passwords. The CLI accepts passwords through stdin,
not in its arguments.

Keep native RAR volumes together and open any recognized `.partN.rar` or legacy
`.r00` piece. The first volume must be present. A classic ZIP set uses `.z01`,
`.z02`, ... and the final `.zip`. Numbered byte splits use suffixes such as
`.7z.001`, and the app can open any part. Creating a new numbered set puts all
parts in a new folder; it never reports a partial set as published. Splitting
temporarily requires space for the original archive and its parts.

Linux package and image readers never mount filesystems, install packages, or
run maintainer scripts, AppImage launchers, or other payloads. Extraction reports
links and special files it skipped. RPM/DEB structural and payload checks do not
authenticate signatures. Initramfs extracts file contents, not boot semantics;
it does not replay duplicate file overlays. Multi-disk VM images and Linux
filesystems such as ext4/QCOW2 remain separate work.

Apple disk images open without attaching an OS device or mounting a volume.
Extraction skips symbolic links, Finder aliases and special files, and does not
restore resource forks, extended attributes, permissions or installer metadata.
File tests read data forks; they do not validate the whole disk or its signature.
For encrypted DMG, use the archive password field or the CLI's
`--password-stdin`. Apple's existing CBC image encryption is not authenticated;
a correct password does not establish that the image is trustworthy. The reader
does not guarantee zeroization of all decrypted data and keys in process memory.
To pick a `.sparsebundle` directory on desktop, use **Open sparse bundle…**.
The legacy single-file reader accepts up to 1008 physical bands. ASIF, encrypted
sparse images and filesystem-level APFS encryption are unsupported.
The supported password wrapper is distinct from filesystem-level encryption.
For a multi-volume APFS container, the desktop picker and CLI
`list/test/extract --volume N` can select a one-based volume. Output keeps
separate numbered folders so matching names cannot overwrite each other.
Single-volume images still extract directly into the destination. A container
with a locked or unreadable volume is rejected rather than partially extracted.
Windows sparse bundles use handle-relative reads that refuse reparse points and
hard-linked members. Native Windows ARM64 CLI tests cover HFS+ and APFS bundles.

Open format gaps include ZIP64 spans, classic ZIP span creation, thin AR, PWB
CPIO, Joliet, and UDF. See the [format matrix](PARITY.md) for remaining WIM,
ESD, and NSIS coverage. ISO uses the primary filesystem names and rejects Rock
Ridge features that would change the output. Most formats skip links and special
files during extraction. WIM has the opt-in restoration modes described above.
The 7z decoder limits header and codec memory.

## Command line

Use `cratezip` on macOS and Linux or `cratezip.exe` on Windows. Update scripts that call the earlier preview executable to use the new name.

The short commands are `a`, `b`, `d`, `e`, `h`, `i`, `l`, `rn`, `t`, `u` and `x`. For example, run `cratezip l -slt archive.zip` for a technical listing or `cratezip e archive.zip -oExtracted "*.txt"` to extract matching files without their folders. Without `-o`, `e` and `x` publish into the current directory.

- Extraction requires unused destination names by default. Use `-aos` to skip collisions, `-aou` to rename incoming items, `-aot` to rename existing items, or `-aoa` to replace existing regular files.
- In ZIP, 7z and WIM, `u` adds new items and updates a file when the source is newer or has a different size at the same timestamp. `a` can replace an existing member regardless of its time.
- For single-file ZIP or 7z archives, `cratezip u backup.7z -ur0 "*.txt"` refreshes existing text files. `cratezip u backup.7z -uq0 "*.txt"` also removes selected members whose source files are gone. Short `a` and `u` accept in-place `-u` actions `0` (omit), `1` (keep the archived member), and `2` (compress the disk file) for the applicable states. Use relative sources when changing whether missing and unselected members are kept.
- To save a separate archive with the base unchanged, run `cratezip u backup.7z -u- '-u!updated.7z' '*.txt'`. Provide one unused output name. Optional action pairs before `!` apply to that output.
- For WIM archives, `-mim=N` selects a one-based image for listing, testing, extraction, or editing. Paths are relative to the selected image. Add `-mis` to use numbered paths like `2/notes.txt`. The numbered CLI view includes the WIM XML as `[1].xml`.
- To create a WIM from numbered source directories, run `cratezip a archive.wim -mis 1 2`. To append a third image to an existing two-image WIM, run `cratezip a archive.wim -mim=3 folder`. To remove image 2 and renumber the remaining images, run `cratezip wim-delete-image archive.wim 2`. Short-form deletion of a numbered image root keeps its slot empty when a later image survives.
- Move a file or directory between WIM images with `cratezip rn archive.wim -mis 2/notes.txt 1/notes.txt`. The destination number can also create a new image.
- For WIM creation and edits, use `-snh` to capture hard links, `-snl` to capture relative symbolic links, and `--wim-unix-data` on Unix to capture owner, group and mode. On Windows, use `-sni` for readable security descriptors and `-sns` for named NTFS streams.
- Read paths or patterns from `@paths.txt`. Listfiles use UTF-8 by default and accept `-scsUTF-16LE` and `-scsUTF-16BE`. Use `-i@include.txt` and `-x@exclude.txt` to filter archive members, or `--` before a literal name starting with `@` or `-`.
- On Windows, listfiles can use `-scsWIN`, `-scsDOS`, or an installed code page number such as `-scs1252`. Use `-bso`, `-bse`, and `-bsp` followed by `0`, `1`, or `2` to send status, diagnostics, and operation progress to silence, stdout, or stderr. `-bd` suppresses progress. Use `-bb1` to log member names when testing or extracting.
- The short commands return `0` on success, `1` when creation or update encounters missing source paths, `2` on operation errors, `7` on command syntax errors, and `8` when an operation reports a recoverable memory allocation failure. An unmatched member selection is a no-op. For `e` or `x` to disk, Ctrl+C before publication removes staging and returns `255`.
- Use `-so` to write verified file contents to stdout and `-siname.txt` to create an archive from stdin. Use `-v10m` to create numbered ZIP or 7z volumes and `--password-stdin` to keep passwords out of process arguments.
- With `-so`, route any status or diagnostic messages to stderr or disable them to keep stdout suitable for a binary pipe.

To create a Windows self-extractor, run `cratezip a bundle.exe -sfx/path/to/7zCon.sfx folder` with a 7-Zip module for the intended Windows architecture. CrateZip verifies the embedded archive before saving the executable.

`extract-here` and `extract` run inside the terminal and work without a desktop session. Use `open` to browse an archive in CrateZip’s desktop window.

```sh
cargo run --locked -- list "example.zip.001"
cargo run --locked -- open "example.zip.001"
cargo run --locked -- test "example.7z"
cargo run --locked -- extract "example.zip.001"
cargo run --locked -- extract-here "example.zip.001"
cargo run --locked -- extract "example.zip.001" "./Extracted"
cargo run --locked -- create "new.tar.gz" "./folder" "./notes.txt"
cargo run --locked -- create "notes.txt.zst" "./notes.txt"
cargo run --locked -- create-split "./bundle.parts" "bundle.7z" 104857600 "./folder"
# Add --password-stdin --encrypt-names after create or create-split when
# supplying a 7z password privately on stdin.
cargo test --locked
```

The 7z engine uses [sevenz-rust2](https://docs.rs/sevenz-rust2/0.28.0/sevenz_rust2/); ZIP uses the Rust `zip` crate. Neither requires an external archive utility at runtime.

For an independent synthetic comparison on macOS/Linux with the reference codec tools installed, run `./scripts/test-codec-interoperability.sh`. See [7-Zip parity and release gates](PARITY.md) for what remains unimplemented or unverified.

### FAR Manager on Windows

Unzip the FAR package for your Windows architecture into a folder named `CrateZip` inside FAR's `Plugins` directory, then restart FAR. Run `cratezip:"C:\Archives\sample.zip"` at the FAR command line to open a read-only archive panel. Use Enter to browse its directories and F5 to copy selected items to a destination. CrateZip requires free destination names and supports unencrypted archives in the FAR panel.

### Test an installed or portable release

Generate a synthetic corpus in a new directory with Python 3 and the 7-Zip CLI. The replay checks the release executable against expected file listings and SHA-256 hashes. It also checks missing and wrong passwords, extraction from part `.002`, and preservation of an occupied destination.

```sh
python3 scripts/generate-cutover-fixture.py /tmp/cratezip-corpus --seven-zip 7zz
CRATEZIP_CUTOVER_FIXTURES=/tmp/cratezip-corpus \
CRATEZIP_CUTOVER_CLI=/absolute/path/to/cratezip \
cargo test --locked --test desktop_cutover installed_archive_replay -- --ignored --exact --nocapture
```

You can copy the corpus to another machine and rerun the test against its release executable. On Windows, set the two environment variables in PowerShell with `$env:` and point `CRATEZIP_CUTOVER_CLI` at `cratezip.exe`. Use `--mib` to size the protected split fixture, which defaults to 256 MiB. The replay needs no reference tools on the test machine.

## Post-quantum encryption

CrateZip wraps an existing archive in a standard [age](https://age-encryption.org/v1) file using age's hybrid ML-KEM-768 + X25519 recipient. The encrypted payload includes the inner archive's member names and metadata. The outer file name is visible. This is not an extension to ZIP or 7z: unwrap it first with CrateZip or compatible age tooling, then open the resulting archive. Neither operation deletes or overwrites the original file.

In the desktop app, select **Post-quantum** in the sidebar:

- **Generate identity** saves the private identity file and displays its public recipient. Select the recipient field to copy it or choose **Use recipient to seal an archive**.
- **Seal archive** takes an existing archive and a public recipient. **Seal and save…** creates an `.age` file.
- **Open sealed archive** takes an `.age` file and its matching private identity. **Restore and save…** restores the original archive, which you can then browse or extract.
- **Cancel transfer** discards the staged result while a seal or restore is running. Once publication starts, the app finishes saving the result.

The same operations are available in the CLI:

```sh
recipient=$(cratezip pq-keygen "/private/path/cratezip-identity.txt")
cratezip pq-seal "archive.7z" "$recipient" "archive.7z.age"
cratezip pq-open "archive.7z.age" "/private/path/cratezip-identity.txt" "restored.7z"
```

Keep the identity in a private directory and back it up separately. It is an unencrypted private key file, not a password, and CrateZip does not display its contents. Share only the public recipient. Seal and open stream data and publish a new destination only on success. Key storage integration and direct multi-volume envelopes are not implemented. A set of numbered parts can be encrypted as separate age files or packaged into one archive before sealing. Use ordinary ZIP/7z when recipients require direct 7-Zip compatibility. This feature does not assert FIPS validation.

Hybrid age is available in the desktop app and CLI. Use either to restore the archive before opening it in an Android or iOS preview.


### File picker and drag and drop

On macOS, Windows and Linux, **Browse files** opens the native picker. Select a supported archive, any one numbered piece, or selected parts of the same
set. CrateZip discovers the rest and refuses gaps. This covers continuous byte
splits, native RAR volume sets, and classic non-ZIP64 ZIP spanning.

Drop one archive or its numbered pieces on the extraction area to extract into
a fresh sibling folder. If CrateZip detects archive password protection, it opens the
archive and prompts instead of extracting without a password. Drop ordinary
files or folders on the compression area to queue them; review the list,
choose an output format, and save. Accessible browse buttons provide the same inputs.

The [Android preview](mobile/android/README.md) and
[iOS preview](mobile/ios/README.md) use the system document picker. Choose a
source folder to open a split archive from any numbered part. With individual
file access, select every part. Extraction and ZIP creation use a separately
chosen destination.
