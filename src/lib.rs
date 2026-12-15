#[cfg(all(target_os = "macos", not(target_arch = "aarch64")))]
compile_error!("macOS builds require Apple Silicon (aarch64-apple-darwin).");

mod apple_sparse;
mod ar_cpio;
mod cabinet;
mod debian;
#[cfg(feature = "desktop")]
pub mod desktop;
mod dmg_encrypted;
mod dmg_image;
mod initramfs;
#[cfg(target_os = "ios")]
mod ios_bridge;
mod iso_image;
pub mod pq;
mod rar;
mod rpm_archive;
mod seven;
mod split;
mod squash_image;
mod streams;
mod zip_span;

use anyhow::{Context, Result, bail, ensure};
use seven::SevenArchive;
use split::{ArchiveSource, archive_stem, parent_dir};
use std::collections::HashSet;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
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

#[derive(Debug)]
pub struct Entry {
    pub name: String,
    pub kind: EntryKind,
    pub size: u64,
    has_stream: bool,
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
    let (mut archive, volumes, packed_size) = Archive::open(path, options.password)?;
    archive.select_apple_volume(options.apple_volume)?;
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
    let (mut archive, _, _) = Archive::open(path, options.password)?;
    archive.select_apple_volume(options.apple_volume)?;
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

pub(crate) fn extract_controlled(
    path: &Path,
    destination: &Path,
    options: ArchiveReadOptions<'_>,
    control: &ExtractionControl,
) -> Result<ExtractionReport> {
    require_new_path(destination)?;
    let (staging, count) = stage_extraction(path, parent_dir(destination), options, control)?;
    control
        .publish(staging.path(), destination)
        .with_context(|| format!("Save extraction to {}", destination.display()))?;
    let _ = staging.keep();
    Ok(count)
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
    let (staging, count) = stage_extraction(path, parent_dir(path), options, control)?;
    loop {
        let destination = suggested_destination(path)?;
        match control.publish(staging.path(), &destination) {
            Ok(()) => {
                let _ = staging.keep();
                return Ok((destination, count));
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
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

#[derive(Default)]
pub(crate) struct ExtractionControl(Mutex<ExtractionState>);

impl ExtractionControl {
    #[cfg(any(feature = "desktop", test))]
    pub(crate) fn cancel(&self) -> bool {
        let mut state = self.0.lock().unwrap();
        if *state != ExtractionState::Running {
            return false;
        }
        *state = ExtractionState::Cancelled;
        true
    }

    fn check_cancelled(&self) -> Result<()> {
        ensure!(
            *self.0.lock().unwrap() != ExtractionState::Cancelled,
            "Extraction cancelled before publication"
        );
        Ok(())
    }

    fn publish(&self, from: &Path, to: &Path) -> io::Result<()> {
        {
            let mut state = self.0.lock().unwrap();
            if *state == ExtractionState::Cancelled {
                return Err(io::Error::other("Extraction cancelled before publication"));
            }
            *state = ExtractionState::Publishing;
        }
        publish_directory(from, to)
    }

    fn retry_publication(&self) {
        *self.0.lock().unwrap() = ExtractionState::Running;
    }
}

fn stage_extraction(
    path: &Path,
    parent: &Path,
    options: ArchiveReadOptions<'_>,
    control: &ExtractionControl,
) -> Result<(tempfile::TempDir, ExtractionReport)> {
    let password = options.password;
    let (mut archive, _, _) = Archive::open(path, password)?;
    archive.select_apple_volume(options.apple_volume)?;
    // Nothing is written to the final destination until all entries have passed validation.
    let staging = tempfile::Builder::new()
        .prefix(".seven-extract-")
        .tempdir_in(parent)
        .with_context(|| format!("Prepare extraction in {}", parent.display()))?;
    control.check_cancelled()?;
    let skip_special = matches!(
        archive,
        Archive::Debian(_)
            | Archive::Rpm(_)
            | Archive::Initramfs(_)
            | Archive::Squash(_)
            | Archive::Dmg(_)
    );
    let mut skipped_special = 0;
    let mut seen = HashSet::new();
    let count = if let Archive::Rar(archive) = archive {
        archive.extract(password, |entry| {
            control.check_cancelled()?;
            open_staged_entry(staging.path(), &mut seen, entry)
        })
    } else {
        archive.process(password, |entry, member| {
            control.check_cancelled()?;
            if skip_special && entry.kind == EntryKind::Special {
                // Verify data if present, but never create the link or device.
                io::copy(member, &mut io::sink())?;
                skipped_special += 1;
                return Ok(());
            }
            if let Some(mut output) = open_staged_entry(staging.path(), &mut seen, entry)? {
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
            }
            Ok(())
        })
    };
    control.check_cancelled()?;
    let count = count?;
    Ok((
        staging,
        ExtractionReport {
            entries: count - skipped_special,
            skipped_special,
        },
    ))
}

fn open_staged_entry(
    staging: &Path,
    seen: &mut HashSet<PathBuf>,
    entry: &Entry,
) -> Result<Option<BufWriter<File>>> {
    let relative = safe_path(&entry.name)?;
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

    fn open(path: &Path, password: Option<&[u8]>) -> Result<(Self, usize, u64)> {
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
            [b'P', b'K', 3, 4, ..] | [b'P', b'K', 5, 6, ..] => Self::open_zip(Box::new(source))?,
            [0xed, 0xab, 0xee, 0xdb, ..] => Self::Rpm(rpm_archive::RpmArchive::open(source)?),
            b"!<arch" if debian::is_debian(&mut source)? => {
                Self::Debian(debian::DebianArchive::open(source))
            }
            b"!<arch" => Self::Basic(ar_cpio::Archive::open(source, Format::Ar)),
            b"070701" | b"070702" => Self::Basic(ar_cpio::Archive::open(source, Format::Cpio)),
            [b'M', b'S', b'C', b'F', ..] => Self::Cabinet(cabinet::CabinetArchive::open(source)?),
            b"Rar!\x1a\x07" => Self::Rar(rar::RarArchive::new(path, count)),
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
            let kind = match (member.unix_mode().unwrap_or(0) & 0o170000, member.is_dir()) {
                (0 | 0o040000, true) => EntryKind::Directory,
                (0 | 0o100000, false) => EntryKind::File,
                _ => EntryKind::Special,
            };
            entries.push(Entry {
                name: member.name().to_owned(),
                size: member.size(),
                kind,
                has_stream: true,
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
            Self::Rpm(archive) => {
                ensure!(password.is_none(), "RPM does not use passwords");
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
    size: u64,
}

#[derive(Clone, Copy)]
pub enum CreateEncryption<'a> {
    None,
    Password {
        password: &'a [u8],
        hide_names: bool,
    },
}

pub fn create(paths: &[PathBuf], destination: &Path) -> Result<usize> {
    create_with_encryption(paths, destination, CreateEncryption::None)
}

pub fn create_with_encryption(
    paths: &[PathBuf],
    destination: &Path,
    encryption: CreateEncryption<'_>,
) -> Result<usize> {
    ensure!(!paths.is_empty(), "Choose at least one file or folder");
    require_new_path(destination)?;
    let format = Format::from_output_path(destination)
        .context("Choose a supported output extension: .7z, .zip, .tar, .gz, .tar.gz, .bz2, .tar.bz2, .xz, .tar.xz, .lz, .tar.lz, .zst, or .tar.zst")?;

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
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .context("Archive names must be valid Unicode")?;
        ensure!(
            roots.insert(name.to_owned()),
            "Multiple sources have the same name: {name}"
        );
        collect_input(path, name.to_owned(), &mut entries)?;
    }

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
        Format::SevenZip => seven::create(&entries, staged.as_file_mut(), password)?,
        Format::Zip => create_zip(
            &entries,
            staged.as_file_mut(),
            password.map(|(password, _)| password),
        )?,
        other => streams::create(other, &entries, staged.as_file_mut())?,
    }
    staged.as_file().sync_all()?;
    staged
        .persist_noclobber(destination)
        .with_context(|| format!("Save archive to {}", destination.display()))?;
    Ok(entries.len())
}

/// Create a new folder holding a complete sequence of byte-split archive volumes.
pub fn create_numbered(
    paths: &[PathBuf],
    volume_folder: &Path,
    archive_name: &str,
    bytes_per_volume: u64,
    encryption: CreateEncryption<'_>,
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
    let items = create_with_encryption(paths, &archive, encryption)?;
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

fn collect_input(path: &Path, name: String, entries: &mut Vec<InputEntry>) -> Result<()> {
    ensure!(
        !name.contains('\\'),
        "Source name contains a backslash: {name:?}"
    );
    safe_path(&name)?;
    let metadata = path
        .symlink_metadata()
        .with_context(|| format!("Read {}", path.display()))?;
    ensure!(
        metadata.is_dir() || metadata.is_file(),
        "Cannot archive links or special files: {}",
        path.display()
    );
    let directory = metadata.is_dir();
    entries.push(InputEntry {
        path: path.to_owned(),
        name: name.clone(),
        directory,
        size: metadata.len(),
    });
    if directory {
        let mut children = fs::read_dir(path)?.collect::<io::Result<Vec<_>>>()?;
        children.sort_unstable_by_key(|child| child.file_name());
        for child in children {
            let child_name = child.file_name();
            let child_name = child_name
                .to_str()
                .context("Archive names must be valid Unicode")?;
            collect_input(&child.path(), format!("{name}/{child_name}"), entries)?;
        }
    }
    Ok(())
}

fn create_zip(items: &[InputEntry], file: &mut File, password: Option<&[u8]>) -> Result<()> {
    let mut zip = ZipWriter::new(io::BufWriter::new(file));
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .large_file(true);
    for item in items {
        if item.directory {
            zip.add_directory(&item.name, SimpleFileOptions::default())?;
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

        let control = ExtractionControl::default();
        let (staging, _) = stage_extraction(&archive, root, options, &control).unwrap();
        assert!(staging.path().join("synthetic.txt").is_file());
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
        let (staging, _) = stage_extraction(&archive, root, options, &control).unwrap();
        control.publish(staging.path(), &destination).unwrap();
        assert!(!control.cancel());
        assert!(destination.join("synthetic.txt").is_file());
    }
}
