#[cfg(all(target_os = "macos", not(target_arch = "aarch64")))]
compile_error!("macOS builds require Apple Silicon (aarch64-apple-darwin).");

mod android_sparse;
mod apple_sparse;
mod ar_cpio;
mod archive_extract;
mod archive_inputs;
mod archive_paths;
mod archive_publish;
mod archive_query;
mod archive_read;
mod archive_staging;
mod archive_write;
mod cabinet;
mod creation_progress;
mod debian;
#[cfg(feature = "desktop")]
pub mod desktop;
mod dmg_encrypted;
mod dmg_image;
mod edit;
mod edit_time;
mod extract_overwrite;
mod extraction_control;
mod initramfs;
#[cfg(any(target_os = "ios", test))]
mod ios_bridge;
mod iso_image;
mod manifest;
mod nsis_archive;
mod numbered_write;
mod pe_sfx;
pub mod pq;
mod rar;
mod rpm_archive;
mod selection;
mod seven;
mod split;
mod squash_image;
mod streams;
mod wim_image;
mod wim_integrity;
mod wim_links;
#[cfg(windows)]
mod wim_native;
mod wim_restore;
mod wim_write;
mod zip_span;

pub use edit::{
    ArchiveEdit, ArchiveMemberNotFound, UpdatePolicy, UpdateRequest, edit_archive,
    edit_wim_archive, edit_wim_with_capture, write_update_archive,
};
pub use extract_overwrite::{OverwriteMode, extract_overwriting, extract_overwriting_controlled};
pub use manifest::{ArchiveManifestEntry, MemberMetadata, MemberTime, manifest};
pub use pe_sfx::create_self_extractor;
#[cfg(feature = "desktop")]
pub(crate) use selection::MemberScope;
pub use selection::Selection;

pub use archive_extract::{
    ExtractionReport, ExtractionRequest, MOBILE_EXTRACTION_LIMIT, extract, extract_here,
    extract_here_with_options, extract_here_with_password, extract_here_with_report,
    extract_selected, extract_selected_controlled, extract_selected_to_writer,
    extract_with_options, extract_with_output_limit, extract_with_password, extract_with_report,
};
pub use archive_publish::{
    extract_into_directory, extract_into_directory_controlled, suggested_destination,
};
pub use archive_query::{
    inspect, inspect_selected, inspect_with_options, inspect_with_password, test,
    test_with_options, test_with_password,
};
pub use archive_write::{
    ArchiveWriteOptions, CreateEncryption, CreationOptions, WimCaptureOptions, create,
    create_empty_archive, create_from_reader, create_with_encryption, create_with_options,
    create_with_relative_paths,
};
pub use extraction_control::ExtractionControl;
pub use numbered_write::{
    NumberedDestination, create_numbered, create_numbered_beside, create_numbered_with_options,
};

#[cfg(any(target_os = "ios", test))]
pub(crate) use archive_extract::extract_controlled;
pub(crate) use archive_inputs::{InputEntry, InputPaths};
pub(crate) use archive_paths::{existing_metadata, safe_path, validate_path};
pub(crate) use archive_publish::{
    publish_directory, publish_new_entries, publish_staged_entry, require_new_path,
};
pub(crate) use archive_read::Archive;
pub(crate) use extraction_control::ExtractionWriter;

use anyhow::Context;
use split::{ArchiveSource, parent_dir};
use std::fmt;
use std::num::NonZeroUsize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    SevenZip,
    Zip,
    Tar,
    Rar,
    Ar,
    Cpio,
    Cabinet,
    Iso,
    Dmg,
    SparseImage,
    SparseBundle,
    AndroidSparse,
    Nsis,
    Wim,
    Rpm,
    Initramfs,
    Debian,
    Squashfs,
    AppImage,
    Gzip,
    TarGzip,
    Bzip2,
    TarBzip2,
    Xz,
    TarXz,
    Lzip,
    TarLzip,
    Zstd,
    TarZstd,
    Lzma,
}

// Display names and canonical filename suffixes, in Format discriminant order.
const FORMAT_METADATA: &[(Format, &str, &str)] = &[
    (Format::SevenZip, "7z", ".7z"),
    (Format::Zip, "ZIP", ".zip"),
    (Format::Tar, "TAR", ".tar"),
    (Format::Rar, "RAR", ".rar"),
    (Format::Ar, "AR", ".ar"),
    (Format::Cpio, "CPIO", ".cpio"),
    (Format::Cabinet, "CAB", ".cab"),
    (Format::Iso, "ISO9660", ".iso"),
    (Format::Dmg, "Apple DMG", ".dmg"),
    (Format::SparseImage, "Apple sparse image", ".sparseimage"),
    (Format::SparseBundle, "Apple sparse bundle", ".sparsebundle"),
    (Format::AndroidSparse, "Android sparse image", ".simg"),
    (Format::Nsis, "NSIS installer", ".exe"),
    (Format::Wim, "Windows Imaging Format", ".wim"),
    (Format::Rpm, "RPM", ".rpm"),
    (Format::Initramfs, "CPIO / initramfs", ".img"),
    (Format::Debian, "Debian package", ".deb"),
    (Format::Squashfs, "SquashFS", ".squashfs"),
    (Format::AppImage, "Type 2 AppImage", ".AppImage"),
    (Format::Gzip, "GZIP", ".gz"),
    (Format::TarGzip, "TAR.GZ", ".tar.gz"),
    (Format::Bzip2, "BZIP2", ".bz2"),
    (Format::TarBzip2, "TAR.BZ2", ".tar.bz2"),
    (Format::Xz, "XZ", ".xz"),
    (Format::TarXz, "TAR.XZ", ".tar.xz"),
    (Format::Lzip, "LZIP", ".lz"),
    (Format::TarLzip, "TAR.LZ", ".tar.lz"),
    (Format::Zstd, "Zstandard", ".zst"),
    (Format::TarZstd, "TAR.ZST", ".tar.zst"),
    (Format::Lzma, "LZMA", ".lzma"),
];

impl Format {
    fn metadata(self) -> (Format, &'static str, &'static str) {
        FORMAT_METADATA[self as usize]
    }

    pub fn extension(self) -> &'static str {
        &self.metadata().2[1..]
    }
}

impl fmt::Display for Format {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.metadata().1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Directory,
    Special,
}

fn archive_member_kind(mode: u32, directory: bool, size: u64) -> EntryKind {
    match (mode & 0o170000, directory) {
        (0 | 0o040000, true) => EntryKind::Directory,
        (0 | 0o100000, false) => EntryKind::File,
        // 7-Zip can copy the stdin pipe's mode onto a stored byte stream.
        (0o010000, false) if size != 0 => EntryKind::File,
        _ => EntryKind::Special,
    }
}

#[derive(Debug)]
pub struct Entry {
    pub name: String,
    pub kind: EntryKind,
    pub size: u64,
    has_stream: bool,
    pub metadata: MemberMetadata,
}

impl Entry {
    /// Catalogue member without stored metadata; only files carry a data stream.
    fn new(name: String, kind: EntryKind, size: u64) -> Self {
        Self {
            name,
            kind,
            size,
            has_stream: kind == EntryKind::File,
            metadata: Default::default(),
        }
    }
}

/// The common member visitor for read-only, unencrypted archive formats.
type MemberVisitor<'a> = dyn FnMut(&Entry, &mut dyn std::io::Read) -> anyhow::Result<()> + 'a;

trait PlainReader {
    fn process(&mut self, visit: &mut MemberVisitor<'_>) -> anyhow::Result<usize>;

    /// Streamed readers list by traversing validated members. Indexed readers
    /// can consume their existing catalogue without decoding data again.
    fn into_entries(mut self: Box<Self>) -> anyhow::Result<Vec<Entry>> {
        let mut entries = Vec::new();
        self.process(&mut |entry, payload| {
            entries.push(Entry {
                name: entry.name.clone(),
                kind: entry.kind,
                size: if entry.size == Entry::UNKNOWN_SIZE {
                    std::io::copy(payload, &mut std::io::sink())?
                } else {
                    entry.size
                },
                has_stream: entry.has_stream,
                metadata: entry.metadata,
            });
            Ok(())
        })?;
        Ok(entries)
    }
}

const ARCHIVE_ENTRY_LIMIT: usize = 200_000;
const ARCHIVE_NAME_BYTES: usize = 64 * 1024 * 1024;
type ArchiveBudget = EntryBudget<ARCHIVE_ENTRY_LIMIT, ARCHIVE_NAME_BYTES>;

/// A catalogue's member count and cumulative name-byte admission limits.
#[derive(Default)]
struct EntryBudget<const ENTRIES: usize, const NAMES: usize> {
    entries: usize,
    names: usize,
}

impl<const ENTRIES: usize, const NAMES: usize> EntryBudget<ENTRIES, NAMES> {
    fn record(&mut self, name_bytes: usize) -> bool {
        self.record_count() && self.record_name(name_bytes)
    }

    fn record_count(&mut self) -> bool {
        self.entries += 1;
        self.entries <= ENTRIES
    }

    fn record_name(&mut self, name_bytes: usize) -> bool {
        self.names += name_bytes;
        self.names <= NAMES
    }
}

/// Account for decoded bytes, preserving distinct overflow and limit diagnostics.
fn record_output<const LIMIT: u64>(
    total: &mut u64,
    size: u64,
    overflow: &'static str,
    exceeded: &'static str,
) -> anyhow::Result<()> {
    *total = total.checked_add(size).context(overflow)?;
    anyhow::ensure!(*total <= LIMIT, "{exceeded}");
    Ok(())
}

pub struct ArchiveInfo {
    pub format: Format,
    pub volumes: usize,
    pub packed_size: u64,
    pub entries: Vec<Entry>,
    pub password_protected: bool,
    /// Display names of APFS volumes when an image has more than one.
    pub apple_volumes: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ArchiveReadOptions<'a> {
    pub password: Option<&'a [u8]>,
    /// One-based Apple filesystem volume; None reads all.
    pub apple_volume: Option<usize>,
    /// Restrict WIM reads to one image or expose its numbered root.
    pub wim: Option<WimImageOptions>,
    /// Include the stored WIM XML as a member in a numbered view.
    pub wim_xml: bool,
    /// Restore named NTFS data streams in WIM extractions on Windows.
    pub wim_streams: bool,
    /// Restore supported links that resolve within a selected WIM image.
    pub wim_links: bool,
    /// Restore discretionary Windows permissions on extracted WIM entries.
    pub wim_security: bool,
    /// Also restore Windows owner, group and audit ACLs with an authorized token.
    pub wim_full_security: bool,
}

impl<'a> ArchiveReadOptions<'a> {
    fn for_password(password: Option<&'a [u8]>) -> Self {
        Self {
            password,
            ..Default::default()
        }
    }

    fn wim_links_or_security(self) -> bool {
        self.wim_links || self.wim_security_enabled()
    }

    fn wim_security_enabled(self) -> bool {
        self.wim_security || self.wim_full_security
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct WimImageOptions {
    /// One-based image number. None selects all images.
    pub number: Option<NonZeroUsize>,
    /// Include the image number in member paths even when only one image is selected.
    pub show_number: bool,
}

#[cfg(test)]
mod format_tests {
    use super::{FORMAT_METADATA, Format};

    #[test]
    fn metadata_covers_every_format_discriminant() {
        assert_eq!(FORMAT_METADATA.len(), 30);
        assert_eq!(FORMAT_METADATA.len(), Format::Lzma as usize + 1);
        for (index, &(format, name, suffix)) in FORMAT_METADATA.iter().enumerate() {
            assert_eq!(format as usize, index);
            assert_eq!(format.to_string(), name);
            assert_eq!(format.extension(), suffix.strip_prefix('.').unwrap());
            assert!(!name.is_empty());
            assert!(!format.extension().is_empty());
        }
    }

    #[test]
    fn writable_order_and_canonical_suffixes() {
        use std::path::Path;
        assert_eq!(
            Format::WRITABLE,
            &[
                Format::SevenZip,
                Format::Zip,
                Format::Wim,
                Format::Tar,
                Format::TarGzip,
                Format::Gzip,
                Format::TarBzip2,
                Format::Bzip2,
                Format::TarXz,
                Format::Xz,
                Format::TarLzip,
                Format::Lzip,
                Format::TarZstd,
                Format::Zstd,
            ]
        );
        for &(format, _, suffix) in FORMAT_METADATA {
            let name = format!("archive{}", suffix.to_ascii_uppercase());
            assert_eq!(
                Format::from_output_path(Path::new(&name)),
                Format::WRITABLE.contains(&format).then_some(format)
            );
        }
        assert_eq!(Format::from_output_path(Path::new("gzip")), None);
    }
}

#[cfg(test)]
mod edit_transaction_tests {
    use super::*;
    use anyhow::bail;
    use std::fs;
    use std::io::BufRead;
    use std::io::{self, Write};
    use std::path::PathBuf;
    use std::process::{Command, Stdio};

    #[test]
    #[ignore = "child process for the interruption test"]
    fn phase3_edit_worker() {
        let Some(root) = std::env::var_os("CRATEZIP_EDIT_TEST_DIR") else {
            return;
        };
        let root = PathBuf::from(root);
        edit::edit_with_test_barrier(&root.join("source.zip"), "item", &root.join("new"), || {
            println!("staged-before-publish");
            io::stdout().flush()?;
            loop {
                std::thread::park();
            }
        })
        .unwrap();
    }

    #[test]
    fn phase3_precommit_worker_interruption() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let source = root.join("item");
        let archive = root.join("source.zip");
        let new = root.join("new");
        fs::write(&source, b"previous payload").unwrap();
        fs::write(&new, b"updated payload").unwrap();
        create(&[source], &archive).unwrap();
        let before = fs::read(&archive).unwrap();

        let error = edit::edit_with_test_barrier(&archive, "item", &new, || {
            bail!("Controlled validation failure before publication")
        })
        .unwrap_err();
        assert!(error.to_string().contains("Controlled validation"));
        assert_eq!(fs::read(&archive).unwrap(), before);
        assert!(!fs::read_dir(root).unwrap().any(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".seven-edit-")
        }));

        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "--nocapture",
                "edit_transaction_tests::phase3_edit_worker",
            ])
            .env("CRATEZIP_EDIT_TEST_DIR", root)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let reader = io::BufReader::new(child.stdout.take().unwrap());
        let ready = reader
            .lines()
            .any(|line| line.unwrap() == "staged-before-publish");
        let competing = ready.then(|| {
            edit_archive(
                &archive,
                ArchiveEdit::Update {
                    member: "item",
                    input: &new,
                },
            )
        });
        if ready {
            let _ = child.kill();
        }
        assert!(!child.wait().unwrap().success());
        assert!(ready, "worker did not reach the pre-publication barrier");
        let rejected = competing.unwrap().unwrap_err();
        assert!(rejected.to_string().contains("already being edited"));
        assert_eq!(fs::read(&archive).unwrap(), before);
        assert_eq!(test(&archive).unwrap(), 1);
        edit_archive(
            &archive,
            ArchiveEdit::Update {
                member: "item",
                input: &new,
            },
        )
        .unwrap();
        let out = root.join("retry");
        extract(&archive, &out).unwrap();
        assert_eq!(fs::read(out.join("item")).unwrap(), b"updated payload");
        println!("case_id=EDIT-P3-ABORT status=pass");
        println!("case_id=EDIT-P3-CONTENTION status=pass");
    }
}

#[cfg(test)]
mod catalogue_budget_tests {
    use super::{Entry, EntryBudget, EntryKind, record_output};

    #[test]
    fn catalogue_limits_are_inclusive_and_keep_the_caller_diagnostic() {
        let mut entries = EntryBudget::<2, 5>::default();
        assert!(entries.record(2));
        assert!(entries.record(3));
        assert!(!entries.record_count());

        let mut names = EntryBudget::<3, 5>::default();
        assert!(names.record_name(5));
        assert!(!names.record_name(1));

        let mut output = 0;
        record_output::<5>(&mut output, 5, "overflow", "output limit").unwrap();
        assert_eq!(
            record_output::<5>(&mut output, 1, "overflow", "output limit")
                .unwrap_err()
                .to_string(),
            "output limit"
        );
        let mut overflowing = 1;
        assert_eq!(
            record_output::<5>(&mut overflowing, u64::MAX, "overflow", "output limit")
                .unwrap_err()
                .to_string(),
            "overflow"
        );
    }

    #[test]
    fn ordinary_catalogue_entries_only_mark_files_as_streams() {
        for kind in [EntryKind::File, EntryKind::Directory, EntryKind::Special] {
            let entry = Entry::new("example".into(), kind, 3);
            assert_eq!(entry.has_stream, kind == EntryKind::File);
            assert_eq!(entry.size, 3);
            assert!(entry.metadata.mtime.is_none());
            assert!(entry.metadata.mode.is_none());
        }
    }
}
