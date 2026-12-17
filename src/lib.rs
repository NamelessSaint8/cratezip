#[cfg(all(target_os = "macos", not(target_arch = "aarch64")))]
compile_error!("macOS builds require Apple Silicon (aarch64-apple-darwin).");

mod android_sparse;
mod apple_sparse;
mod ar_cpio;
mod cabinet;
mod debian;
#[cfg(feature = "desktop")]
pub mod desktop;
mod dmg_encrypted;
mod dmg_image;
mod edit;
mod edit_time;
mod extract_overwrite;
mod initramfs;
#[cfg(target_os = "ios")]
mod ios_bridge;
mod iso_image;
mod manifest;
mod nsis_archive;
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
    ArchiveEdit, ArchiveMemberNotFound, UpdatePolicy, edit_archive, edit_wim_archive,
    edit_wim_with_capture, write_update_archive,
};
pub use extract_overwrite::{OverwriteMode, extract_overwriting, extract_overwriting_controlled};
pub use manifest::{ArchiveManifestEntry, MemberMetadata, MemberTime, manifest};
pub use pe_sfx::create_self_extractor;
pub use selection::Selection;

use anyhow::{Context, Result, bail, ensure};
use seven::SevenArchive;
use split::{ArchiveSource, archive_stem, parent_dir};
use std::collections::HashSet;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipReadOptions, ZipWriter};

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

impl fmt::Display for Format {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::SevenZip => "7z",
            Self::Zip => "ZIP",
            Self::Tar => "TAR",
            Self::Rar => "RAR",
            Self::Ar => "AR",
            Self::Cpio => "CPIO",
            Self::Cabinet => "CAB",
            Self::Iso => "ISO9660",
            Self::Dmg => "Apple DMG",
            Self::SparseImage => "Apple sparse image",
            Self::SparseBundle => "Apple sparse bundle",
            Self::AndroidSparse => "Android sparse image",
            Self::Nsis => "NSIS installer",
            Self::Wim => "Windows Imaging Format",
            Self::Rpm => "RPM",
            Self::Initramfs => "CPIO / initramfs",
            Self::Debian => "Debian package",
            Self::Squashfs => "SquashFS",
            Self::AppImage => "Type 2 AppImage",
            Self::Gzip => "GZIP",
            Self::TarGzip => "TAR.GZ",
            Self::Bzip2 => "BZIP2",
            Self::TarBzip2 => "TAR.BZ2",
            Self::Xz => "XZ",
            Self::TarXz => "TAR.XZ",
            Self::Lzip => "LZIP",
            Self::TarLzip => "TAR.LZ",
            Self::Zstd => "Zstandard",
            Self::TarZstd => "TAR.ZST",
            Self::Lzma => "LZMA",
        })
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

impl ArchiveReadOptions<'_> {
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

pub fn inspect(path: &Path) -> Result<ArchiveInfo> {
    inspect_with_password(path, None)
}

pub fn inspect_with_password(path: &Path, password: Option<&[u8]>) -> Result<ArchiveInfo> {
    inspect_with_options(
        path,
        ArchiveReadOptions {
            password,
            ..Default::default()
        },
    )
}

pub fn inspect_with_options(path: &Path, options: ArchiveReadOptions<'_>) -> Result<ArchiveInfo> {
    let (mut archive, volumes, packed_size) = Archive::open(path, options, false)?;
    if let Archive::Rar(archive) = archive {
        return archive.inspect(options.password);
    }
    let apple_volumes = if let Archive::Dmg(archive) = &archive {
        archive.volume_names()
    } else {
        Vec::new()
    };
    let (format, entries, password_protected) = match &mut archive {
        Archive::Seven(archive) => (
            Format::SevenZip,
            std::mem::take(&mut archive.entries),
            archive.protected,
        ),
        Archive::Basic(archive) => (archive.format, archive.inspect()?, false),
        Archive::Cabinet(archive) => (Format::Cabinet, std::mem::take(&mut archive.entries), false),
        Archive::Debian(archive) => (Format::Debian, archive.inspect()?, false),
        Archive::Squash(archive) => (archive.format, std::mem::take(&mut archive.entries), false),
        Archive::Rpm(archive) => (Format::Rpm, archive.inspect()?, false),
        Archive::Initramfs(archive) => (Format::Initramfs, archive.inspect()?, false),
        Archive::Iso(archive) => (Format::Iso, std::mem::take(&mut archive.entries), false),
        Archive::AndroidSparse(archive) => (
            Format::AndroidSparse,
            std::mem::take(&mut archive.entries),
            false,
        ),
        Archive::Nsis(archive) => (Format::Nsis, archive.inspect()?, false),
        Archive::Wim(archive) => (Format::Wim, std::mem::take(&mut archive.entries), false),
        Archive::Dmg(archive) => (
            archive.format,
            std::mem::take(&mut archive.entries),
            archive.encrypted,
        ),
        Archive::LockedDmg => (Format::Dmg, Vec::new(), true),
        Archive::Zip(_, entries, protected) => (Format::Zip, std::mem::take(entries), *protected),
        Archive::Stream(stream) => (stream.format, stream.inspect()?, false),
        Archive::Rar(_) => unreachable!(),
    };
    Ok(ArchiveInfo {
        format,
        volumes,
        packed_size,
        entries,
        password_protected,
        apple_volumes,
    })
}

pub fn inspect_selected(
    path: &Path,
    options: ArchiveReadOptions<'_>,
    selection: &Selection,
) -> Result<ArchiveInfo> {
    let mut info = inspect_with_options(path, options)?;
    if !selection.is_empty() {
        let names_locked = info.password_protected && info.entries.is_empty();
        let mut selected = Vec::new();
        for entry in info.entries {
            if selection.matches(&safe_path(&entry.name)?) {
                selected.push(entry);
            }
        }
        if selected.is_empty() {
            ensure!(
                !names_locked,
                "An archive password is required to select members"
            );
            return Err(ArchiveMemberNotFound("No archive members match".into()).into());
        }
        info.entries = selected;
    }
    Ok(info)
}

pub fn test(path: &Path) -> Result<usize> {
    test_with_password(path, None)
}

/// Verify all entries, optionally decrypting supported formats.
pub fn test_with_password(path: &Path, password: Option<&[u8]>) -> Result<usize> {
    test_with_options(
        path,
        ArchiveReadOptions {
            password,
            ..Default::default()
        },
    )
}

pub fn test_with_options(path: &Path, options: ArchiveReadOptions<'_>) -> Result<usize> {
    let (mut archive, _, _) = Archive::open(path, options, false)?;
    if let Archive::Rar(archive) = archive {
        return archive.test(options.password);
    }
    archive.process(options.password, |_, member| {
        io::copy(member, &mut io::sink())?;
        Ok(())
    })
}

pub fn suggested_destination(path: &Path) -> Result<PathBuf> {
    let parent = parent_dir(path);
    let stem = archive_stem(path);
    for index in 1.. {
        let name = if index == 1 {
            stem.clone()
        } else {
            format!("{stem} {index}")
        };
        let candidate = parent.join(name);
        match candidate.symlink_metadata() {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(candidate),
            Err(error) => {
                return Err(error).with_context(|| format!("Check {}", candidate.display()));
            }
        }
    }
    unreachable!()
}

#[derive(Debug, Clone, Copy)]
pub struct ExtractionReport {
    pub entries: usize,
    pub skipped_special: usize,
}

impl fmt::Display for ExtractionReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} entries", self.entries)?;
        if self.skipped_special > 0 {
            write!(
                f,
                " ({} links or special files skipped)",
                self.skipped_special
            )?;
        }
        Ok(())
    }
}

pub fn extract(path: &Path, destination: &Path) -> Result<usize> {
    extract_with_password(path, destination, None)
}

/// Extract into a new destination, optionally decrypting supported formats.
pub fn extract_with_password(
    path: &Path,
    destination: &Path,
    password: Option<&[u8]>,
) -> Result<usize> {
    Ok(extract_with_report(path, destination, password)?.entries)
}

pub fn extract_with_report(
    path: &Path,
    destination: &Path,
    password: Option<&[u8]>,
) -> Result<ExtractionReport> {
    extract_with_options(
        path,
        destination,
        ArchiveReadOptions {
            password,
            ..Default::default()
        },
    )
}

pub fn extract_with_options(
    path: &Path,
    destination: &Path,
    options: ArchiveReadOptions<'_>,
) -> Result<ExtractionReport> {
    extract_controlled(path, destination, options, &ExtractionControl::default())
}

/// Extract into a new destination with a cumulative limit on bytes written.
/// Exceeding the limit discards the staged result.
pub fn extract_with_output_limit(
    path: &Path,
    destination: &Path,
    options: ArchiveReadOptions<'_>,
    max_output_bytes: u64,
) -> Result<ExtractionReport> {
    let control = ExtractionControl::with_output_limit(max_output_bytes);
    extract_controlled(path, destination, options, &control)
}

/// Maximum decoded bytes staged by one mobile extraction.
pub const MOBILE_EXTRACTION_LIMIT: u64 = 512 * 1024 * 1024;

pub(crate) fn extract_controlled(
    path: &Path,
    destination: &Path,
    options: ArchiveReadOptions<'_>,
    control: &ExtractionControl,
) -> Result<ExtractionReport> {
    extract_selected_controlled(
        path,
        Some(destination),
        options,
        &Selection::default(),
        false,
        control,
    )
    .map(|(_, report)| report)
}
/// Extract to a new folder alongside the archive, choosing a numbered name on collision.
pub fn extract_here(path: &Path) -> Result<(PathBuf, usize)> {
    extract_here_with_password(path, None)
}

/// Extract beside the archive, optionally decrypting supported formats.
pub fn extract_here_with_password(
    path: &Path,
    password: Option<&[u8]>,
) -> Result<(PathBuf, usize)> {
    let (destination, report) = extract_here_with_report(path, password)?;
    Ok((destination, report.entries))
}

pub fn extract_here_with_report(
    path: &Path,
    password: Option<&[u8]>,
) -> Result<(PathBuf, ExtractionReport)> {
    extract_here_with_options(
        path,
        ArchiveReadOptions {
            password,
            ..Default::default()
        },
    )
}

pub fn extract_here_with_options(
    path: &Path,
    options: ArchiveReadOptions<'_>,
) -> Result<(PathBuf, ExtractionReport)> {
    extract_here_controlled(path, options, &ExtractionControl::default())
}

pub(crate) fn extract_here_controlled(
    path: &Path,
    options: ArchiveReadOptions<'_>,
    control: &ExtractionControl,
) -> Result<(PathBuf, ExtractionReport)> {
    extract_selected_controlled(path, None, options, &Selection::default(), false, control)
}

/// Extract selected members into a new directory, optionally flattening file names.
pub fn extract_selected(
    path: &Path,
    destination: Option<&Path>,
    options: ArchiveReadOptions<'_>,
    selection: &Selection,
    flat: bool,
) -> Result<(PathBuf, ExtractionReport)> {
    extract_selected_controlled(
        path,
        destination,
        options,
        selection,
        flat,
        &ExtractionControl::default(),
    )
}

/// Extract into an existing directory and publish only new top-level entries.
/// A member prefix lets archive panels copy the contents of a selected folder.
pub fn extract_into_directory(
    path: &Path,
    destination: &Path,
    options: ArchiveReadOptions<'_>,
    selection: &Selection,
    flat: bool,
    member_prefix: Option<&str>,
) -> Result<ExtractionReport> {
    extract_into_directory_controlled(
        path,
        destination,
        options,
        selection,
        flat,
        member_prefix,
        &ExtractionControl::default(),
    )
}

/// Extract into an existing directory, allowing cancellation before publication.
pub fn extract_into_directory_controlled(
    path: &Path,
    destination: &Path,
    options: ArchiveReadOptions<'_>,
    selection: &Selection,
    flat: bool,
    member_prefix: Option<&str>,
    control: &ExtractionControl,
) -> Result<ExtractionReport> {
    ensure!(
        !options.wim_links && !options.wim_security_enabled(),
        "WIM links and ACLs require a new extraction directory"
    );
    let destination = fs::canonicalize(destination)?;
    ensure!(
        destination.is_dir(),
        "Choose an existing extraction directory"
    );
    let (staging, report) =
        stage_extraction(path, &destination, None, options, control, selection, flat)?;
    let source = match member_prefix {
        Some(prefix) => staging.path().join(safe_path(prefix)?),
        None => staging.path().to_owned(),
    };
    control.begin_publication()?;
    publish_new_entries(&source, &destination)?;
    Ok(report)
}

fn publish_new_entries(source: &Path, destination: &Path) -> Result<()> {
    let mut moves = Vec::new();
    for child in fs::read_dir(source)? {
        let child = child?;
        let target = destination.join(child.file_name());
        require_new_path(&target)?;
        moves.push((child.path(), target));
    }
    for (index, (from, to)) in moves.iter().enumerate() {
        if let Err(error) = publish_staged_entry(from, to) {
            for (from, to) in moves[..index].iter().rev() {
                publish_staged_entry(to, from).context("Roll back the published entries")?;
            }
            return Err(error).with_context(|| format!("Save {}", to.display()));
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn publish_staged_entry(from: &Path, to: &Path) -> io::Result<()> {
    publish_directory(from, to)
}

#[cfg(windows)]
fn publish_staged_entry(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileW;

    let encode = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>()
    };
    let from = encode(from);
    let to = encode(to);
    // MoveFileW publishes a file or directory without replacing an existing name.
    if unsafe { MoveFileW(from.as_ptr(), to.as_ptr()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Extract to a new directory, allowing cancellation before publication.
pub fn extract_selected_controlled(
    path: &Path,
    destination: Option<&Path>,
    options: ArchiveReadOptions<'_>,
    selection: &Selection,
    flat: bool,
    control: &ExtractionControl,
) -> Result<(PathBuf, ExtractionReport)> {
    if let Some(destination) = destination {
        require_new_path(destination)?;
    }
    let parent = parent_dir(destination.unwrap_or(path));
    let (staging, count) =
        stage_extraction(path, parent, destination, options, control, selection, flat)?;
    loop {
        let exclusive = destination.is_some();
        let destination = match destination {
            Some(destination) => destination.to_owned(),
            None => suggested_destination(path)?,
        };
        match control.publish(staging.path(), &destination) {
            Ok(()) => {
                staging.published();
                return Ok((destination, count));
            }
            Err(error) if !exclusive && error.kind() == io::ErrorKind::AlreadyExists => {
                control.retry_publication();
            }
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("Save extraction to {}", destination.display()));
            }
        }
    }
}

#[derive(Default, PartialEq, Eq)]
enum ExtractionState {
    #[default]
    Running,
    Cancelled,
    Publishing,
}

/// Shared cancellation and publication state for a staged extraction.
#[derive(Clone, Default)]
pub struct ExtractionControl {
    state: Arc<Mutex<ExtractionState>>,
    progress: Option<Arc<Mutex<ExtractionProgress>>>,
    remaining_bytes: Option<Arc<Mutex<u64>>>,
    interrupt: Option<Arc<AtomicBool>>,
}

struct ExtractionProgress {
    bytes: u64,
    last_report: Option<Instant>,
    report: Box<dyn FnMut(u64) + Send>,
}

impl ExtractionControl {
    /// Observe a flag that a signal or console handler can set without locking.
    pub fn with_interrupt(interrupt: Arc<AtomicBool>) -> Self {
        Self {
            interrupt: Some(interrupt),
            ..Self::default()
        }
    }

    pub fn interrupted(&self) -> bool {
        self.interrupt_requested() && *self.state.lock().unwrap() != ExtractionState::Publishing
    }

    fn interrupt_requested(&self) -> bool {
        self.interrupt
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Relaxed))
    }

    fn with_output_limit(bytes: u64) -> Self {
        Self {
            remaining_bytes: Some(Arc::new(Mutex::new(bytes))),
            ..Self::default()
        }
    }

    #[cfg(any(feature = "desktop", test))]
    pub(crate) fn with_progress(report: impl FnMut(u64) + Send + 'static) -> Self {
        Self {
            progress: Some(Arc::new(Mutex::new(ExtractionProgress {
                bytes: 0,
                last_report: None,
                report: Box::new(report),
            }))),
            ..Self::default()
        }
    }

    fn advance(&self, count: usize) {
        let Some(progress) = &self.progress else {
            return;
        };
        let mut progress = progress.lock().unwrap();
        progress.bytes += count as u64;
        let now = Instant::now();
        if progress
            .last_report
            .is_none_or(|last| now.duration_since(last) >= Duration::from_millis(150))
        {
            let bytes = progress.bytes;
            (progress.report)(bytes);
            progress.last_report = Some(now);
        }
    }

    #[cfg(any(feature = "desktop", target_os = "ios", test))]
    pub(crate) fn cancel(&self) -> bool {
        let mut state = self.state.lock().unwrap();
        if *state != ExtractionState::Running {
            return false;
        }
        *state = ExtractionState::Cancelled;
        true
    }

    fn check_cancelled(&self) -> Result<()> {
        ensure!(
            *self.state.lock().unwrap() != ExtractionState::Cancelled
                && !self.interrupt_requested(),
            "Extraction cancelled before publication"
        );
        Ok(())
    }

    fn publish(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.begin_publication()
            .map_err(|_| io::Error::other("Extraction cancelled before publication"))?;
        publish_directory(from, to)
    }

    fn begin_publication(&self) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        ensure!(
            *state != ExtractionState::Cancelled && !self.interrupt_requested(),
            "Cancelled before publication"
        );
        *state = ExtractionState::Publishing;
        Ok(())
    }

    fn retry_publication(&self) {
        *self.state.lock().unwrap() = ExtractionState::Running;
    }
}

struct ExtractionWriter {
    file: BufWriter<File>,
    control: ExtractionControl,
}

impl Write for ExtractionWriter {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.control.check_cancelled().map_err(io::Error::other)?;
        let count = if let Some(remaining) = &self.control.remaining_bytes {
            let mut remaining = remaining.lock().unwrap();
            if buffer.len() as u64 > *remaining {
                return Err(io::Error::other(
                    "Extraction would exceed the output size limit",
                ));
            }
            let count = self.file.write(buffer)?;
            *remaining -= count as u64;
            count
        } else {
            self.file.write(buffer)?
        };
        self.control.advance(count);
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

struct StagedExtraction {
    // Restore the original permissions before TempDir attempts cleanup.
    #[cfg(windows)]
    acls: wim_native::RestoreAcls,
    directory: tempfile::TempDir,
}

impl StagedExtraction {
    fn path(&self) -> &Path {
        self.directory.path()
    }

    fn published(self) {
        #[cfg(windows)]
        {
            let mut acls = self.acls;
            acls.commit();
        }
        let _ = self.directory.keep();
    }
}

fn stage_extraction(
    path: &Path,
    parent: &Path,
    destination: Option<&Path>,
    options: ArchiveReadOptions<'_>,
    control: &ExtractionControl,
    selection: &Selection,
    flat: bool,
) -> Result<(StagedExtraction, ExtractionReport)> {
    ensure!(
        !flat || (!options.wim_links && !options.wim_security_enabled()),
        "WIM links and ACLs require extraction with archive paths"
    );
    let password = options.password;
    let (mut archive, _, _) = Archive::open(path, options, true)?;
    // Nothing is written to the final destination until all entries have passed validation.
    let directory = tempfile::Builder::new()
        .prefix(".seven-extract-")
        .tempdir_in(parent)
        .with_context(|| format!("Prepare extraction in {}", parent.display()))?;
    let mut staging = StagedExtraction {
        #[cfg(windows)]
        acls: wim_native::RestoreAcls::default(),
        directory,
    };
    control.check_cancelled()?;
    if let Archive::Wim(archive) = &mut archive {
        archive.verify_integrity(|| control.check_cancelled())?;
    }
    let skip_special = matches!(
        archive,
        Archive::Debian(_)
            | Archive::Rpm(_)
            | Archive::Initramfs(_)
            | Archive::Squash(_)
            | Archive::Dmg(_)
    );
    let mut skipped_special = 0;
    let mut entries = 0;
    let mut seen = HashSet::new();
    let mut flat_names = HashSet::new();
    let mut bounded_paths = control.remaining_bytes.as_ref().map(|_| HashSet::new());
    let mut open = |entry: &Entry| -> Result<Option<ExtractionWriter>> {
        control.check_cancelled()?;
        let relative = safe_path(&entry.name)?;
        if !selection.matches(&relative) {
            return Ok(None);
        }
        if skip_special && entry.kind == EntryKind::Special {
            skipped_special += 1;
            return Ok(None);
        }
        let relative = if flat && entry.kind == EntryKind::Directory {
            return Ok(None);
        } else if flat {
            let name = relative
                .file_name()
                .context("Missing archive member filename")?;
            ensure!(
                flat_names.insert(name.to_string_lossy().to_ascii_lowercase()),
                "Flat extraction filename collision: {}",
                entry.name
            );
            PathBuf::from(name)
        } else {
            relative
        };
        if let Some(paths) = &mut bounded_paths {
            ensure!(
                relative.components().count() <= 64,
                "Extraction would exceed the output directory depth limit"
            );
            for ancestor in relative
                .ancestors()
                .filter(|path| !path.as_os_str().is_empty())
            {
                paths.insert(ancestor.to_owned());
                ensure!(
                    paths.len() <= 4096,
                    "Extraction would exceed the output item limit"
                );
            }
        }
        let output = if options.wim_links && entry.kind == EntryKind::Special {
            ensure!(
                seen.insert(relative.clone()),
                "Duplicate archive entry: {}",
                entry.name
            );
            fs::create_dir_all(parent_dir(&staging.path().join(relative)))?;
            None
        } else {
            open_staged_entry(staging.path(), &mut seen, entry, relative)?
        };
        entries += 1;
        Ok(output.map(|file| ExtractionWriter {
            file,
            control: control.clone(),
        }))
    };
    let processed = if let Archive::Rar(archive) = &mut archive {
        archive.extract(password, |entry| {
            Ok(match open(entry)? {
                Some(file) => Box::new(file),
                None => Box::new(io::sink()),
            })
        })
    } else {
        archive.process(password, |entry, member| {
            if let Some(mut output) = open(entry)? {
                let bytes = io::copy(member, &mut output)
                    .with_context(|| format!("Extract {}", entry.name))?;
                ensure!(
                    entry.size == streams::STREAM_LENGTH || bytes == entry.size,
                    "Wrong extracted size for {}",
                    entry.name
                );
                output
                    .flush()
                    .with_context(|| format!("Finish writing {}", entry.name))?;
            } else {
                io::copy(member, &mut io::sink())?;
            }
            Ok(())
        })
    };
    control.check_cancelled()?;
    processed?;
    if let Archive::Wim(archive) = &mut archive {
        wim_restore::restore(
            archive,
            &mut staging,
            destination,
            selection,
            flat,
            options,
            control,
        )?;
    }
    if entries == 0 && (flat || !selection.is_empty()) {
        ensure!(skipped_special == 0, "No extractable archive members match");
        return Err(ArchiveMemberNotFound("No extractable archive members match".into()).into());
    }
    Ok((
        staging,
        ExtractionReport {
            entries,
            skipped_special,
        },
    ))
}

fn open_staged_entry(
    staging: &Path,
    seen: &mut HashSet<PathBuf>,
    entry: &Entry,
    relative: PathBuf,
) -> Result<Option<BufWriter<File>>> {
    ensure!(
        !relative.as_os_str().is_empty() || entry.kind == EntryKind::Directory,
        "Unsafe archive path: {:?}",
        entry.name
    );
    ensure!(
        seen.insert(relative.clone()),
        "Duplicate archive entry: {}",
        entry.name
    );
    let target = staging.join(relative);
    match entry.kind {
        EntryKind::Directory => {
            fs::create_dir_all(target)?;
            Ok(None)
        }
        EntryKind::File => {
            fs::create_dir_all(parent_dir(&target))?;
            let output = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&target)
                .with_context(|| format!("Create {}", entry.name))?;
            Ok(Some(BufWriter::with_capacity(128 * 1024, output)))
        }
        EntryKind::Special => bail!("Cannot extract links or special files: {}", entry.name),
    }
}

#[cfg(any(target_vendor = "apple", target_os = "linux", target_os = "android"))]
fn publish_directory(from: &Path, to: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE).map_err(Into::into)
}

#[cfg(windows)]
fn publish_directory(from: &Path, to: &Path) -> io::Result<()> {
    // Windows cannot replace a directory here and can report a collision as access denied.
    match fs::rename(from, to) {
        Err(error)
            if error.kind() == io::ErrorKind::PermissionDenied && to.symlink_metadata().is_ok() =>
        {
            Err(io::ErrorKind::AlreadyExists.into())
        }
        result => result,
    }
}

#[cfg(not(any(
    windows,
    target_vendor = "apple",
    target_os = "linux",
    target_os = "android"
)))]
fn publish_directory(_from: &Path, _to: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Exclusive directory moves are unavailable on this platform",
    ))
}

fn require_new_path(path: &Path) -> Result<()> {
    match path.symlink_metadata() {
        Ok(_) => bail!("Destination already exists: {}", path.display()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("Check {}", path.display())),
    }
}

fn safe_path(name: &str) -> Result<PathBuf> {
    let normalized = name.replace('\\', "/");
    ensure!(
        !normalized.is_empty() && !normalized.starts_with('/'),
        "Unsafe archive path: {name:?}"
    );
    let mut path = PathBuf::new();
    for component in normalized
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
    {
        ensure!(
            component != ".." && !component.contains([':', '\0']),
            "Unsafe archive path: {name:?}"
        );
        #[cfg(windows)]
        {
            let device = component
                .split('.')
                .next()
                .unwrap_or_default()
                .to_ascii_uppercase();
            ensure!(
                !component.ends_with(['.', ' '])
                    && !component.contains(['<', '>', '"', '|', '?', '*'])
                    && !component.chars().any(|character| character.is_control())
                    && !matches!(
                        device.as_str(),
                        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
                    )
                    && !["COM", "LPT"].iter().any(|prefix| {
                        device.strip_prefix(prefix).is_some_and(|suffix| {
                            matches!(
                                suffix,
                                "1" | "2"
                                    | "3"
                                    | "4"
                                    | "5"
                                    | "6"
                                    | "7"
                                    | "8"
                                    | "9"
                                    | "¹"
                                    | "²"
                                    | "³"
                            )
                        })
                    }),
                "Unsafe archive path: {name:?}"
            );
        }
        path.push(component);
    }
    Ok(path)
}

trait ReadSeek: Read + Seek {}
impl<T: Read + Seek> ReadSeek for T {}

enum Archive {
    Seven(SevenArchive<ArchiveSource>),
    Zip(ZipArchive<Box<dyn ReadSeek>>, Vec<Entry>, bool),
    Basic(ar_cpio::Archive),
    Cabinet(cabinet::CabinetArchive),
    Iso(iso_image::IsoArchive),
    AndroidSparse(android_sparse::AndroidSparseArchive),
    Nsis(nsis_archive::NsisArchive),
    Wim(wim_image::WimArchive),
    Dmg(dmg_image::DmgArchive),
    LockedDmg,
    Rpm(rpm_archive::RpmArchive),
    Initramfs(initramfs::Initramfs),
    Debian(debian::DebianArchive),
    Squash(squash_image::SquashArchive),
    Stream(streams::StreamArchive),
    Rar(rar::RarArchive),
}

impl Archive {
    fn select_apple_volume(&mut self, volume: Option<usize>) -> Result<()> {
        let Some(volume) = volume else { return Ok(()) };
        match self {
            Self::Dmg(archive) => archive.select_volume(volume),
            Self::LockedDmg => {
                bail!("Enter the DMG password before selecting an Apple image volume")
            }
            _ => bail!("Volume selection is only available for Apple disk images"),
        }
    }

    fn open(
        path: &Path,
        options: ArchiveReadOptions<'_>,
        extraction: bool,
    ) -> Result<(Self, usize, u64)> {
        ensure!(
            (!options.wim_streams && !options.wim_security_enabled()) || cfg!(windows),
            "NTFS stream and ACL extraction requires Windows"
        );
        let (mut archive, volumes, packed_size) = Self::open_inner(path, options, extraction)?;
        ensure!(
            (options.wim.is_none()
                && !options.wim_streams
                && !options.wim_links
                && !options.wim_security_enabled())
                || matches!(archive, Self::Wim(_)),
            "These metadata and image options require a WIM archive"
        );
        archive.select_apple_volume(options.apple_volume)?;
        Ok((archive, volumes, packed_size))
    }

    fn open_inner(
        path: &Path,
        options: ArchiveReadOptions<'_>,
        extraction: bool,
    ) -> Result<(Self, usize, u64)> {
        let password = options.password;
        if let Some((disk, banded, packed_size)) = apple_sparse::open(path)? {
            let format = if banded {
                Format::SparseBundle
            } else {
                Format::SparseImage
            };
            return Ok((
                Self::Dmg(dmg_image::DmgArchive::from_disk(disk, format)?),
                1,
                packed_size,
            ));
        }
        if let Some((span, count, length)) = zip_span::Span::open(path)? {
            return Ok((Self::open_zip(Box::new(span))?, count, length));
        }
        let mut source = ArchiveSource::open(path)?;
        let count = source.volume_count();
        let length = source.length();
        if dmg_encrypted::detects(&mut source)? {
            let archive = match password {
                None => Self::LockedDmg,
                Some(password) => {
                    let decrypted = dmg_encrypted::open(source, password)?;
                    Self::Dmg(dmg_image::DmgArchive::from_decrypted(decrypted)?)
                }
            };
            return Ok((archive, count, length));
        }
        let mut magic = [0; 6];
        source
            .read_exact(&mut magic)
            .context("Archive is empty or incomplete")?;
        source.seek(SeekFrom::Start(0))?;
        if magic.starts_with(b"MZ") {
            if let Some(overlay) = pe_sfx::overlay_start(&mut source)? {
                if pe_sfx::has_7z_payload(&mut source, overlay)? {
                    return Ok((
                        Self::Seven(SevenArchive::open(source.skip_prefix(overlay)?, password)?),
                        count,
                        length,
                    ));
                }
                if let Some(archive) = nsis_archive::NsisArchive::probe(&mut source, overlay)? {
                    return Ok((Self::Nsis(archive), count, length));
                }
            }
            source.seek(SeekFrom::Start(0))?;
        }
        if initramfs::Initramfs::detects(&mut source, &magic, path)? {
            return Ok((
                Self::Initramfs(initramfs::Initramfs::open(source)),
                count,
                length,
            ));
        }
        if magic.starts_with(b"hsqs") || magic.starts_with(b"\x7fELF") {
            if let Some((format, offset)) = squash_image::SquashArchive::probe(&mut source)? {
                return Ok((
                    Self::Squash(squash_image::SquashArchive::open(source, format, offset)?),
                    count,
                    length,
                ));
            }
        }
        let archive = match &magic {
            seven::MAGIC => Self::Seven(SevenArchive::open(source, password)?),
            b"MSWIM\0" => {
                let (archive, count, length) =
                    wim_image::WimArchive::open(source, path, options, extraction)?;
                return Ok((Self::Wim(archive), count, length));
            }
            [b'P', b'K', 3, 4, ..] | [b'P', b'K', 5, 6, ..] => Self::open_zip(Box::new(source))?,
            [0xed, 0xab, 0xee, 0xdb, ..] => Self::Rpm(rpm_archive::RpmArchive::open(source)?),
            b"!<arch" if debian::is_debian(&mut source)? => {
                Self::Debian(debian::DebianArchive::open(source))
            }
            b"!<arch" => Self::Basic(ar_cpio::Archive::open(source, Format::Ar)),
            _ if ar_cpio::is_cpio(&magic) => {
                Self::Basic(ar_cpio::Archive::open(source, Format::Cpio))
            }
            [b'M', b'S', b'C', b'F', ..] => {
                let (archive, count, length) = cabinet::CabinetArchive::open(source, path)?;
                return Ok((Self::Cabinet(archive), count, length));
            }
            b"Rar!\x1a\x07" => Self::Rar(rar::RarArchive::new(path, count)),
            _ if magic.starts_with(&android_sparse::MAGIC) => {
                Self::AndroidSparse(android_sparse::AndroidSparseArchive::open(source, path)?)
            }
            _ if dmg_image::detects(&mut source)? => {
                Self::Dmg(dmg_image::DmgArchive::open(source)?)
            }
            _ if iso_image::is_iso(&mut source)? => Self::Iso(iso_image::IsoArchive::open(source)?),
            _ => Self::Stream(streams::StreamArchive::open(source, path, &magic)?),
        };
        Ok((archive, count, length))
    }

    fn open_zip(source: Box<dyn ReadSeek>) -> Result<Self> {
        let mut zip = ZipArchive::new(source).context(
            "Read ZIP metadata. For numbered archives, check that all volumes are present",
        )?;
        let mut entries = Vec::with_capacity(zip.len());
        let mut protected = false;
        for index in 0..zip.len() {
            let member = zip.by_index_raw(index)?;
            protected |= member.encrypted();
            let kind = archive_member_kind(
                member.unix_mode().unwrap_or(0),
                member.is_dir(),
                member.size(),
            );
            entries.push(Entry {
                name: member.name().context("Read ZIP member name")?.into_owned(),
                size: member.size(),
                kind,
                has_stream: true,
                metadata: MemberMetadata {
                    mtime: member.last_modified().map(MemberTime::Zip),
                    mode: member.unix_mode().map(|mode| mode & 0o777),
                },
            });
        }
        Ok(Self::Zip(zip, entries, protected))
    }

    fn process(
        &mut self,
        password: Option<&[u8]>,
        mut visit: impl FnMut(&Entry, &mut dyn Read) -> Result<()>,
    ) -> Result<usize> {
        match self {
            Self::Rar(_) => unreachable!(),
            Self::Stream(stream) => {
                ensure!(
                    password.is_none(),
                    "This archive format does not use passwords"
                );
                stream.process(visit)
            }
            Self::Seven(archive) => archive.process(visit),
            Self::Basic(archive) => {
                ensure!(
                    password.is_none(),
                    "This archive format does not use passwords"
                );
                archive.process(visit)
            }
            Self::Cabinet(archive) => {
                ensure!(password.is_none(), "CAB does not use passwords");
                archive.process(visit)
            }
            Self::LockedDmg => bail!("This DMG requires a password"),
            Self::Dmg(archive) => {
                ensure!(
                    archive.encrypted || password.is_none(),
                    "This Apple disk image does not use a password"
                );
                archive.process(visit)
            }
            Self::Iso(archive) => {
                ensure!(password.is_none(), "ISO9660 does not use passwords");
                archive.process(visit)
            }
            Self::AndroidSparse(archive) => {
                ensure!(
                    password.is_none(),
                    "Android sparse images do not use passwords"
                );
                archive.process(visit)
            }
            Self::Rpm(archive) => {
                ensure!(password.is_none(), "RPM does not use passwords");
                archive.process(visit)
            }
            Self::Nsis(archive) => {
                ensure!(password.is_none(), "NSIS installers do not use passwords");
                archive.process(visit)
            }
            Self::Wim(archive) => {
                ensure!(password.is_none(), "WIM images do not use passwords");
                archive.process(visit)
            }
            Self::Initramfs(archive) => {
                ensure!(password.is_none(), "Initramfs does not use passwords");
                archive.process(visit)
            }
            Self::Debian(archive) => {
                ensure!(password.is_none(), "Debian packages do not use passwords");
                archive.process(visit)
            }
            Self::Squash(archive) => {
                ensure!(
                    password.is_none(),
                    "SquashFS and AppImage do not use passwords"
                );
                archive.process(visit)
            }
            Self::Zip(archive, entries, _) => {
                for (index, entry) in entries.iter().enumerate() {
                    let mut member = archive
                        .by_index_with_options(index, ZipReadOptions::new().password(password))
                        .with_context(|| format!("Read {}", entry.name))?;
                    let mut limited = (&mut member).take(entry.size);
                    visit(entry, &mut limited)?;
                    ensure!(limited.limit() == 0, "Truncated ZIP entry: {}", entry.name);
                    ensure!(
                        member.read(&mut [0; 1])? == 0,
                        "ZIP entry exceeds its declared size: {}",
                        entry.name
                    );
                }
                Ok(entries.len())
            }
        }
    }
}

struct InputEntry {
    path: PathBuf,
    name: String,
    directory: bool,
    symlink: bool,
    size: u64,
    modified: Option<std::time::SystemTime>,
}

#[derive(Clone, Copy)]
pub enum CreateEncryption<'a> {
    None,
    Password {
        password: &'a [u8],
        hide_names: bool,
    },
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ArchiveWriteOptions {
    pub level: Option<u32>,
    pub solid: Option<bool>,
    pub wim: Option<WimImageOptions>,
    pub wim_capture: WimCaptureOptions,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct WimCaptureOptions {
    pub hard_links: bool,
    pub symlinks: bool,
    pub streams: bool,
    pub security: bool,
    pub unix_data: bool,
}

impl WimCaptureOptions {
    pub fn enabled(self) -> bool {
        self.hard_links || self.symlinks || self.streams || self.security || self.unix_data
    }

    fn validate(self, wim: bool) -> Result<()> {
        ensure!(
            !self.enabled() || wim,
            "These metadata switches require a WIM archive"
        );
        ensure!(
            cfg!(windows) || (!self.streams && !self.security),
            "NTFS stream and ACL capture requires Windows"
        );
        ensure!(
            cfg!(unix) || !self.unix_data,
            "Unix metadata capture is available on Unix"
        );
        Ok(())
    }
}

impl ArchiveWriteOptions {
    fn validate(self, format: Format, encryption: CreateEncryption<'_>) -> Result<()> {
        self.wim_capture.validate(format == Format::Wim)?;
        ensure!(
            self.wim.is_none() || format == Format::Wim,
            "Image selection requires a WIM archive"
        );
        if let Some(level) = self.level {
            let supported = match format {
                Format::Bzip2 | Format::TarBzip2 => (1..=9).contains(&level),
                Format::Zip
                | Format::SevenZip
                | Format::Gzip
                | Format::TarGzip
                | Format::Xz
                | Format::TarXz => level <= 9,
                Format::Wim => level == 0,
                _ => false,
            };
            ensure!(
                supported,
                "Compression level {level} is unsupported for {format}"
            );
        }
        ensure!(
            self.solid.is_none() || format == Format::SevenZip,
            "Solid mode is available only for 7z"
        );
        ensure!(
            self.solid != Some(true) || matches!(encryption, CreateEncryption::None),
            "Solid creation with password protection is unsupported"
        );
        Ok(())
    }
}

pub fn create(paths: &[PathBuf], destination: &Path) -> Result<usize> {
    create_with_encryption(paths, destination, CreateEncryption::None)
}

pub fn create_with_encryption(
    paths: &[PathBuf],
    destination: &Path,
    encryption: CreateEncryption<'_>,
) -> Result<usize> {
    create_with_options(
        paths,
        destination,
        encryption,
        ArchiveWriteOptions::default(),
    )
}

pub fn create_with_options(
    paths: &[PathBuf],
    destination: &Path,
    encryption: CreateEncryption<'_>,
    settings: ArchiveWriteOptions,
) -> Result<usize> {
    create_archive(
        InputPaths::Basenames(paths),
        destination,
        encryption,
        settings,
    )
}

/// Create an archive preserving relative paths such as `folder/file.txt`.
pub fn create_with_relative_paths(
    paths: &[PathBuf],
    destination: &Path,
    encryption: CreateEncryption<'_>,
    settings: ArchiveWriteOptions,
) -> Result<usize> {
    create_archive(
        InputPaths::Relative(paths),
        destination,
        encryption,
        settings,
    )
}

/// Publish an empty archive after a source selection matches no inputs.
pub fn create_empty_archive(
    destination: &Path,
    encryption: CreateEncryption<'_>,
    settings: ArchiveWriteOptions,
) -> Result<()> {
    require_new_path(destination)?;
    write_archive_entries(&[], destination, encryption, settings)?;
    Ok(())
}

#[derive(Clone, Copy)]
enum InputPaths<'a> {
    Basenames(&'a [PathBuf]),
    Relative(&'a [PathBuf]),
}

impl InputPaths<'_> {
    fn entries(self, symlinks: bool) -> Result<Vec<InputEntry>> {
        let (paths, relative) = match self {
            Self::Basenames(paths) => (paths, false),
            Self::Relative(paths) => (paths, true),
        };
        ensure!(!paths.is_empty(), "Choose at least one file or folder");
        let mut entries = Vec::new();
        let mut roots = HashSet::new();
        for path in paths {
            let root;
            let path = if path.file_name().is_none() {
                root = path.canonicalize().context("Resolve source folder")?;
                root.as_path()
            } else {
                path.as_path()
            };
            let name = if relative
                && path
                    .components()
                    .all(|part| matches!(part, std::path::Component::Normal(_)))
            {
                ensure!(
                    path.to_str().is_some(),
                    "Archive names must be valid Unicode"
                );
                selection::slash_path(path)
            } else {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .context("Archive names must be valid Unicode")?
                    .to_owned()
            };
            ensure!(
                roots.insert(name.clone()),
                "Multiple sources have the same name: {name}"
            );
            collect_input(path, name, &mut entries, symlinks)?;
        }
        if relative {
            edit::validate_layout(
                entries
                    .iter()
                    .map(|item| (item.name.as_str(), item.directory)),
            )?;
        }
        Ok(entries)
    }
}

fn create_archive(
    paths: InputPaths<'_>,
    destination: &Path,
    encryption: CreateEncryption<'_>,
    settings: ArchiveWriteOptions,
) -> Result<usize> {
    require_new_path(destination)?;
    write_archive_entries(
        &paths.entries(settings.wim_capture.symlinks)?,
        destination,
        encryption,
        settings,
    )
}

/// Write one named file from a stream through the normal archive creation path.
pub fn create_from_reader(
    name: &str,
    mut input: impl Read,
    destination: &Path,
    encryption: CreateEncryption<'_>,
    settings: ArchiveWriteOptions,
) -> Result<usize> {
    require_new_path(destination)?;
    let name = selection::slash_path(&safe_path(name)?);
    ensure!(!name.is_empty(), "Provide an archive member name for stdin");
    let mut source = tempfile::NamedTempFile::new_in(parent_dir(destination))?;
    let size = io::copy(&mut input, &mut source).context("Read archive data from stdin")?;
    source.flush()?;
    let entry = InputEntry {
        path: source.path().to_owned(),
        name,
        directory: false,
        symlink: false,
        size,
        modified: None,
    };
    write_archive_entries(&[entry], destination, encryption, settings)
}

fn write_archive_entries(
    entries: &[InputEntry],
    destination: &Path,
    encryption: CreateEncryption<'_>,
    settings: ArchiveWriteOptions,
) -> Result<usize> {
    let format = Format::from_output_path(destination)
        .context("Choose a supported output extension: .7z, .zip, .wim, .tar, .gz, .tar.gz, .bz2, .tar.bz2, .xz, .tar.xz, .lz, .tar.lz, .zst, or .tar.zst")?;
    let staged = stage_archive_entries(entries, destination, format, encryption, settings)?;
    staged.as_file().sync_all()?;
    staged
        .persist_noclobber(destination)
        .with_context(|| format!("Save archive to {}", destination.display()))?;
    Ok(entries.len())
}

fn stage_archive_entries(
    entries: &[InputEntry],
    destination: &Path,
    format: Format,
    encryption: CreateEncryption<'_>,
    settings: ArchiveWriteOptions,
) -> Result<tempfile::NamedTempFile> {
    settings.validate(format, encryption)?;

    let password = match encryption {
        CreateEncryption::None => None,
        CreateEncryption::Password {
            password,
            hide_names,
        } => {
            ensure!(
                !password.is_empty() && password.len() <= 4096,
                "Enter a nonempty password of at most 4096 bytes"
            );
            ensure!(
                matches!(format, Format::Zip | Format::SevenZip),
                "Native password encryption is available only for ZIP and 7z"
            );
            ensure!(
                !hide_names || format == Format::SevenZip,
                "ZIP cannot encrypt file names; select 7z"
            );
            ensure!(
                hide_names
                    || entries
                        .iter()
                        .any(|item| !item.directory && (format == Format::Zip || item.size != 0)),
                "There is no file data to encrypt; enable encrypted 7z names or add a nonempty file"
            );
            Some((password, hide_names))
        }
    };
    let mut staged = tempfile::Builder::new()
        .prefix(".seven-create-")
        .tempfile_in(parent_dir(destination))?;
    match format {
        Format::SevenZip => seven::create(entries, staged.as_file_mut(), password, settings)?,
        Format::Zip => create_zip(
            entries,
            staged.as_file_mut(),
            password.map(|(password, _)| password),
            settings.level,
        )?,
        Format::Wim => {
            wim_write::create(
                entries,
                staged.as_file_mut(),
                settings.wim.unwrap_or_default(),
                settings.wim_capture,
            )?;
            test(staged.path()).context("Verify the WIM before publication")?;
        }
        other => streams::create(other, entries, staged.as_file_mut(), settings.level)?,
    }
    Ok(staged)
}

/// Create a new folder holding a complete sequence of byte-split archive volumes.
pub fn create_numbered(
    paths: &[PathBuf],
    volume_folder: &Path,
    archive_name: &str,
    bytes_per_volume: u64,
    encryption: CreateEncryption<'_>,
) -> Result<(usize, usize)> {
    create_numbered_with_options(
        paths,
        volume_folder,
        archive_name,
        bytes_per_volume,
        encryption,
        ArchiveWriteOptions::default(),
    )
}

pub fn create_numbered_with_options(
    paths: &[PathBuf],
    volume_folder: &Path,
    archive_name: &str,
    bytes_per_volume: u64,
    encryption: CreateEncryption<'_>,
    settings: ArchiveWriteOptions,
) -> Result<(usize, usize)> {
    create_numbered_archive(
        InputPaths::Basenames(paths),
        volume_folder,
        archive_name,
        bytes_per_volume,
        encryption,
        settings,
    )
}

fn create_numbered_archive(
    paths: InputPaths<'_>,
    volume_folder: &Path,
    archive_name: &str,
    bytes_per_volume: u64,
    encryption: CreateEncryption<'_>,
    settings: ArchiveWriteOptions,
) -> Result<(usize, usize)> {
    ensure!(
        bytes_per_volume >= 1024,
        "Each volume must be at least 1024 bytes"
    );
    require_new_path(volume_folder)?;
    ensure!(
        !archive_name.contains(['/', '\\']),
        "Use only a file name for the split archive"
    );
    let filename = safe_path(archive_name)?;
    ensure!(
        filename.components().count() == 1,
        "Use only a file name for the split archive"
    );
    ensure!(
        matches!(
            Format::from_output_path(&filename),
            Some(Format::SevenZip | Format::Zip)
        ),
        "Numbered split creation supports .7z and .zip"
    );
    let staging = tempfile::Builder::new()
        .prefix(".seven-volumes-")
        .tempdir_in(parent_dir(volume_folder))?;
    let archive = staging.path().join(filename);
    let items = create_archive(paths, &archive, encryption, settings)?;
    let mut input = io::BufReader::with_capacity(128 * 1024, File::open(&archive)?);
    let length = input.get_ref().metadata()?.len();
    let count = length.div_ceil(bytes_per_volume);
    ensure!(
        count > 0 && count <= 4096,
        "Choose a larger volume size; at most 4096 volumes are supported"
    );
    for index in 1..=count {
        let path = staging.path().join(format!("{archive_name}.{index:03}"));
        let mut output = BufWriter::with_capacity(
            128 * 1024,
            OpenOptions::new().write(true).create_new(true).open(path)?,
        );
        let written = io::copy(&mut (&mut input).take(bytes_per_volume), &mut output)?;
        ensure!(
            written == bytes_per_volume.min(length - (index - 1) * bytes_per_volume),
            "Archive changed during splitting"
        );
        output.flush()?;
        output.get_ref().sync_all()?;
    }
    drop(input);
    fs::remove_file(archive)?;
    publish_directory(staging.path(), volume_folder)
        .with_context(|| format!("Save volumes to {}", volume_folder.display()))?;
    let _ = staging.keep();
    Ok((items, count as usize))
}

/// Create numbered volumes beside a requested archive path.
pub fn create_numbered_beside(
    paths: &[PathBuf],
    archive: &Path,
    bytes_per_volume: u64,
    encryption: CreateEncryption<'_>,
    options: ArchiveWriteOptions,
) -> Result<(usize, usize)> {
    require_new_path(archive)?;
    let name = archive
        .file_name()
        .and_then(|name| name.to_str())
        .context("Choose a Unicode archive name")?;
    let parent = fs::canonicalize(parent_dir(archive))?;
    for sibling in fs::read_dir(&parent)? {
        let sibling = sibling?;
        ensure!(
            !sibling
                .file_name()
                .to_str()
                .and_then(split::numbered_name)
                .is_some_and(|(base, _)| base.eq_ignore_ascii_case(name)),
            "A numbered volume already exists for {name:?}"
        );
    }
    let staging = tempfile::tempdir_in(&parent)?;
    let volumes = staging.path().join("volumes");
    let result = create_numbered_archive(
        InputPaths::Relative(paths),
        &volumes,
        name,
        bytes_per_volume,
        encryption,
        options,
    )?;
    publish_new_entries(&volumes, &parent)?;
    Ok(result)
}

/// Verify selected regular files, then copy their data to a stream in listing order.
pub fn extract_selected_to_writer(
    archive: &Path,
    options: ArchiveReadOptions<'_>,
    selection: &Selection,
    output: &mut impl Write,
) -> Result<()> {
    ensure!(
        !options.wim_links && !options.wim_security_enabled(),
        "WIM links and ACLs require a new extraction directory"
    );
    let entries = inspect_selected(archive, options, selection)?.entries;
    let staging = tempfile::tempdir()?;
    let (extracted, _) = stage_extraction(
        archive,
        staging.path(),
        None,
        options,
        &ExtractionControl::default(),
        selection,
        false,
    )?;
    for entry in entries.iter().filter(|entry| entry.kind == EntryKind::File) {
        let path = extracted.path().join(safe_path(&entry.name)?);
        io::copy(&mut File::open(path)?, output)?;
    }
    output.flush()?;
    Ok(())
}

fn collect_input(
    path: &Path,
    name: String,
    entries: &mut Vec<InputEntry>,
    allow_symlinks: bool,
) -> Result<()> {
    ensure!(
        !name.contains('\\'),
        "Source name contains a backslash: {name:?}"
    );
    safe_path(&name)?;
    let metadata = path
        .symlink_metadata()
        .with_context(|| format!("Read {}", path.display()))?;
    let symlink = metadata.is_symlink();
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        ensure!(
            metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0 || symlink,
            "Cannot traverse a reparse point while archiving: {}",
            path.display()
        );
    }
    ensure!(
        if symlink {
            allow_symlinks
        } else {
            metadata.is_dir() || metadata.is_file()
        },
        "Cannot archive links or special files: {}",
        path.display()
    );
    let directory = metadata.is_dir() && !symlink;
    entries.push(InputEntry {
        path: path.to_owned(),
        name: name.clone(),
        directory,
        symlink,
        size: metadata.len(),
        modified: metadata.modified().ok(),
    });
    if directory {
        let mut children = fs::read_dir(path)?.collect::<io::Result<Vec<_>>>()?;
        children.sort_unstable_by_key(|child| child.file_name());
        for child in children {
            let child_name = child.file_name();
            let child_name = child_name
                .to_str()
                .context("Archive names must be valid Unicode")?;
            collect_input(
                &child.path(),
                format!("{name}/{child_name}"),
                entries,
                allow_symlinks,
            )?;
        }
    }
    Ok(())
}

fn create_zip(
    items: &[InputEntry],
    file: &mut File,
    password: Option<&[u8]>,
    level: Option<u32>,
) -> Result<()> {
    let mut zip = ZipWriter::new(io::BufWriter::new(file));
    let options = SimpleFileOptions::default().large_file(true);
    let options = if level == Some(0) {
        options.compression_method(CompressionMethod::Stored)
    } else {
        options
            .compression_method(CompressionMethod::Deflated)
            .compression_level(level.map(i64::from))
    };
    for item in items {
        let options = edit_time::zip_write_options(options, item.modified)?;
        if item.directory {
            zip.add_directory(&item.name, options)?;
        } else {
            if let Some(password) = password {
                zip.start_file(
                    &item.name,
                    options.with_aes_encryption_bytes(zip::AesMode::Aes256, password),
                )?;
            } else {
                zip.start_file(&item.name, options)?;
            }
            let mut source = File::open(&item.path)?;
            let bytes = io::copy(&mut source, &mut zip)?;
            ensure!(
                bytes == item.size,
                "Source file changed during compression: {}",
                item.path.display()
            );
        }
    }
    zip.finish()?
        .into_inner()
        .map_err(|error| error.into_error())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    #[test]
    fn staged_extraction_cancellation_after_staging_starts() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let source = root.join("synthetic.txt");
        fs::write(&source, b"staged cancellation fixture").unwrap();
        let archive = root.join("protected.7z");
        let password = b"cancellation fixture credential";
        create_with_encryption(
            &[source],
            &archive,
            CreateEncryption::Password {
                password,
                hide_names: true,
            },
        )
        .unwrap();
        let options = ArchiveReadOptions {
            password: Some(password),
            ..Default::default()
        };
        let sentinel = root.join("sentinel");
        fs::write(&sentinel, b"keep existing data").unwrap();
        let archive_hash = Sha256::digest(fs::read(&archive).unwrap());
        let sentinel_hash = Sha256::digest(fs::read(&sentinel).unwrap());

        let progress = Arc::new(Mutex::new(Vec::new()));
        let updates = progress.clone();
        let control =
            ExtractionControl::with_progress(move |bytes| updates.lock().unwrap().push(bytes));
        let (staging, _) = stage_extraction(
            &archive,
            root,
            None,
            options,
            &control,
            &Selection::default(),
            false,
        )
        .unwrap();
        assert!(staging.path().join("synthetic.txt").is_file());
        assert_eq!(*progress.lock().unwrap(), [27]);
        let staging_path = staging.path().to_owned();
        assert!(control.cancel());
        let destination = root.join("destination");
        let error = control.publish(staging.path(), &destination).unwrap_err();
        assert_eq!(error.to_string(), "Extraction cancelled before publication");
        drop(staging);
        assert!(!staging_path.exists());
        assert!(!destination.exists());
        assert_eq!(Sha256::digest(fs::read(&archive).unwrap()), archive_hash);
        assert_eq!(Sha256::digest(fs::read(&sentinel).unwrap()), sentinel_hash);

        let control = ExtractionControl::default();
        let (staging, _) = stage_extraction(
            &archive,
            root,
            None,
            options,
            &control,
            &Selection::default(),
            false,
        )
        .unwrap();
        control.publish(staging.path(), &destination).unwrap();
        assert!(!control.cancel());
        assert!(destination.join("synthetic.txt").is_file());
    }
}

#[cfg(test)]
mod edit_transaction_tests {
    use super::*;
    use std::io::BufRead;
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
