use crate::{
    Format, InputEntry, InputPaths, WimImageOptions, edit_time, require_new_path, safe_path, seven,
    split::parent_dir, streams, test, wim_write,
};
use crate::{
    archive_inputs::ArchiveSources,
    creation_progress::{CreationProgress, CreationStage},
};
use anyhow::{Context, Result, ensure};
use std::fs::File;
use std::io::{self, Read, Seek};
use std::path::{Path, PathBuf};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

#[derive(Clone, Copy)]
pub enum CreateEncryption<'a> {
    None,
    Password {
        password: &'a [u8],
        hide_names: bool,
    },
}

impl<'a> CreateEncryption<'a> {
    /// The name policy applies when a password was supplied.
    pub fn from_password(password: Option<&'a [u8]>, hide_names: bool) -> Self {
        password.map_or(Self::None, |password| Self::Password {
            password,
            hide_names,
        })
    }

    fn password_for(
        self,
        format: Format,
        entries: &[InputEntry],
    ) -> Result<Option<(&'a [u8], bool)>> {
        match self {
            Self::None => Ok(None),
            Self::Password {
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
                        || entries.iter().any(
                            |item| !item.directory && (format == Format::Zip || item.size != 0)
                        ),
                    "There is no file data to encrypt; enable encrypted 7z names or add a nonempty file"
                );
                Ok(Some((password, hide_names)))
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ArchiveWriteOptions {
    pub level: Option<u32>,
    pub solid: Option<bool>,
    pub wim: Option<WimImageOptions>,
    pub wim_capture: WimCaptureOptions,
}

#[derive(Clone, Copy)]
/// Shared encryption and output settings for archive creation.
pub struct CreationOptions<'a> {
    pub(crate) encryption: CreateEncryption<'a>,
    settings: ArchiveWriteOptions,
    pub(crate) progress: Option<&'a CreationProgress>,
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

    pub(crate) fn validate(self, wim: bool) -> Result<()> {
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
            let supported = match format.tar_codec().unwrap_or(format) {
                Format::Bzip2 => (1..=9).contains(&level),
                Format::Zip | Format::SevenZip | Format::Gzip | Format::Xz => level <= 9,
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
    CreationOptions::new(encryption, settings).create(InputPaths::Basenames(paths), destination)
}

/// Create an archive preserving relative paths such as `folder/file.txt`.
pub fn create_with_relative_paths(
    paths: &[PathBuf],
    destination: &Path,
    encryption: CreateEncryption<'_>,
    settings: ArchiveWriteOptions,
) -> Result<usize> {
    CreationOptions::new(encryption, settings).create(InputPaths::Relative(paths), destination)
}

/// Publish an empty archive after a source selection matches no inputs.
pub fn create_empty_archive(
    destination: &Path,
    encryption: CreateEncryption<'_>,
    settings: ArchiveWriteOptions,
) -> Result<()> {
    require_new_path(destination)?;
    CreationOptions::new(encryption, settings)
        .write(&[], destination)
        .map(|_| ())
}

/// Write one named file from a stream through the normal archive creation path.
pub fn create_from_reader(
    name: &str,
    input: impl Read,
    destination: &Path,
    encryption: CreateEncryption<'_>,
    settings: ArchiveWriteOptions,
) -> Result<usize> {
    CreationOptions::new(encryption, settings).from_reader(name, input, destination)
}

impl<'a> CreationOptions<'a> {
    pub fn new(encryption: CreateEncryption<'a>, settings: ArchiveWriteOptions) -> Self {
        Self {
            encryption,
            settings,
            progress: None,
        }
    }

    #[cfg(any(feature = "desktop", test))]
    pub(crate) fn with_progress(mut self, progress: &'a CreationProgress) -> Self {
        self.progress = Some(progress);
        self
    }

    /// Write one named file from a stream through the normal archive creation path.
    pub fn from_reader(
        self,
        name: &str,
        mut input: impl Read,
        destination: &Path,
    ) -> Result<usize> {
        require_new_path(destination)?;
        let name = safe_path(name)?.to_string_lossy().replace('\\', "/");
        ensure!(!name.is_empty(), "Provide an archive member name for stdin");
        let mut source = tempfile::NamedTempFile::new_in(parent_dir(destination))?;
        let size = io::copy(&mut input, &mut source).context("Read archive data from stdin")?;
        let entry = InputEntry {
            path: source.path().to_owned(),
            name,
            directory: false,
            symlink: false,
            size,
            modified: None,
        };
        self.write(&[entry], destination)
    }

    pub(crate) fn create(self, paths: InputPaths<'_>, destination: &Path) -> Result<usize> {
        require_new_path(destination)?;
        self.write(
            &paths.entries(self.settings.wim_capture.symlinks)?,
            destination,
        )
    }

    /// Prepare an archive for an enclosing output without publishing an intermediate file.
    pub(crate) fn stage_payload(
        self,
        paths: InputPaths<'_>,
        destination: &Path,
        format: Format,
    ) -> Result<(tempfile::NamedTempFile, usize)> {
        let entries = paths.entries(self.settings.wim_capture.symlinks)?;
        let mut staged = self.stage(&entries, destination, format)?;
        staged.as_file_mut().rewind()?;
        Ok((staged, entries.len()))
    }

    fn write(self, entries: &[InputEntry], destination: &Path) -> Result<usize> {
        let format = Format::from_output_path(destination)
        .context("Choose a supported output extension: .7z, .zip, .wim, .tar, .gz, .tar.gz, .bz2, .tar.bz2, .xz, .tar.xz, .lz, .tar.lz, .zst, or .tar.zst")?;
        let staged = self.stage(entries, destination, format)?;
        staged.as_file().sync_all()?;
        staged
            .persist_noclobber(destination)
            .with_context(|| format!("Save archive to {}", destination.display()))
            .map(|_| entries.len())
    }

    pub(crate) fn stage(
        self,
        entries: &[InputEntry],
        destination: &Path,
        format: Format,
    ) -> Result<tempfile::NamedTempFile> {
        let Self {
            encryption,
            settings,
            progress,
        } = self;
        settings.validate(format, encryption)?;

        let password = encryption.password_for(format, entries)?;
        if let Some(progress) = progress {
            let total = (format != Format::Wim).then(|| {
                entries
                    .iter()
                    .filter(|entry| !entry.directory)
                    .fold(0u64, |sum, entry| sum.saturating_add(entry.size))
            });
            progress.start(total, CreationStage::Source);
        }
        let sources = ArchiveSources { entries, progress };
        let mut staged = tempfile::Builder::new()
            .prefix(".seven-create-")
            .tempfile_in(parent_dir(destination))?;
        match format {
            Format::SevenZip => seven::create(sources, staged.as_file_mut(), password, settings),
            Format::Zip => create_zip(
                sources,
                staged.as_file_mut(),
                password.map(|(password, _)| password),
                settings.level,
            ),
            Format::Wim => {
                wim_write::create(
                    entries,
                    staged.as_file_mut(),
                    settings.wim.unwrap_or_default(),
                    settings.wim_capture,
                )?;
                test(staged.path())
                    .context("Verify the WIM before publication")
                    .map(|_| ())
            }
            other => streams::create(other, sources, staged.as_file_mut(), settings.level),
        }?;
        if let Some(progress) = progress {
            progress.finalize();
        }
        Ok(staged)
    }
}

fn create_zip(
    sources: ArchiveSources<'_>,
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
    for item in sources.entries {
        write_zip_input(&mut zip, (item, sources.progress), options, password)?;
    }
    zip.finish()?
        .into_inner()
        .map(|_| ())
        .map_err(|error| error.into_error().into())
}

pub(crate) fn write_zip_input(
    zip: &mut ZipWriter<io::BufWriter<&mut File>>,
    input: (&InputEntry, Option<&CreationProgress>),
    options: SimpleFileOptions,
    password: Option<&[u8]>,
) -> Result<()> {
    let (item, progress) = input;
    let options = edit_time::zip_write_options(options, item.modified)?;
    if item.directory {
        zip.add_directory(&item.name, options)?;
    } else {
        let options = match password {
            Some(password) => options.with_aes_encryption_bytes(zip::AesMode::Aes256, password),
            None => options,
        };
        zip.start_file(&item.name, options)?;
        item.copy_to(zip, progress)?;
    }
    Ok(())
}
