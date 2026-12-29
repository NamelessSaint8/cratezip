use crate::{
    ArchiveWriteOptions, CreateEncryption, Format, InputPaths,
    archive_write::CreationOptions,
    creation_progress::{CreationReader, CreationStage},
    publish_directory, publish_new_entries, require_new_path, safe_path,
    split::{self, parent_dir},
};
use anyhow::{Context, Result, bail, ensure};
use std::fs::{self, OpenOptions};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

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
        Default::default(),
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
    NumberedDestination {
        volume_folder,
        archive_name,
        bytes_per_volume,
    }
    .create(paths, CreationOptions::new(encryption, settings))
}

#[derive(Clone, Copy)]
/// Destination folder, archive name and maximum size of each numbered volume.
pub struct NumberedDestination<'a> {
    pub volume_folder: &'a Path,
    pub archive_name: &'a str,
    pub bytes_per_volume: u64,
}

impl NumberedDestination<'_> {
    pub fn create(self, paths: &[PathBuf], options: CreationOptions<'_>) -> Result<(usize, usize)> {
        self.validate_size()?;
        require_new_path(self.volume_folder)?;
        let (staging, result) = self.stage(
            parent_dir(self.volume_folder),
            InputPaths::Basenames(paths),
            options,
        )?;
        publish_directory(staging.path(), self.volume_folder)
            .with_context(|| format!("Save volumes to {}", self.volume_folder.display()))?;
        let _ = staging.keep();
        Ok(result)
    }

    fn validate_size(self) -> Result<()> {
        ensure!(
            self.bytes_per_volume >= 1024,
            "Each volume must be at least 1024 bytes"
        );
        Ok(())
    }

    fn stage(
        self,
        parent: &Path,
        paths: InputPaths<'_>,
        options: CreationOptions<'_>,
    ) -> Result<(tempfile::TempDir, (usize, usize))> {
        let Self {
            archive_name,
            bytes_per_volume,
            ..
        } = self;
        let filename = safe_path(archive_name)?;
        ensure!(
            filename.file_name() == Some(std::ffi::OsStr::new(archive_name)),
            "Use only a file name for the split archive"
        );
        let format = match Format::from_output_path(&filename) {
            Some(format @ (Format::SevenZip | Format::Zip)) => format,
            _ => bail!("Numbered split creation supports .7z and .zip"),
        };
        let (mut archive, items) = options.stage_payload(paths, &parent.join(filename), format)?;
        let length = archive.as_file().metadata()?.len();
        let count = length.div_ceil(bytes_per_volume);
        ensure!(
            count > 0 && count <= 4096,
            "Choose a larger volume size; at most 4096 volumes are supported"
        );
        if let Some(progress) = options.progress {
            progress.start(Some(length), CreationStage::Volumes);
        }
        let input = io::BufReader::with_capacity(128 * 1024, archive.as_file_mut());
        let mut input = CreationReader(input, options.progress);
        let staging = tempfile::Builder::new()
            .prefix(".seven-volumes-")
            .tempdir_in(parent)?;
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
        archive.close()?;
        if let Some(progress) = options.progress {
            progress.finalize();
        }
        Ok((staging, (items, count as usize)))
    }
}

/// Create numbered volumes beside a requested archive path.
pub fn create_numbered_beside(
    paths: &[PathBuf],
    archive: &Path,
    bytes_per_volume: u64,
    encryption: CreateEncryption<'_>,
    options: ArchiveWriteOptions,
) -> Result<(usize, usize)> {
    CreationOptions::new(encryption, options).numbered_beside(paths, archive, bytes_per_volume)
}

impl CreationOptions<'_> {
    /// Create numbered volumes beside a requested archive path, preserving relative paths.
    pub fn numbered_beside(
        self,
        paths: &[PathBuf],
        archive: &Path,
        bytes_per_volume: u64,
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
        let volumes = NumberedDestination {
            volume_folder: &parent,
            archive_name: name,
            bytes_per_volume,
        };
        volumes.validate_size()?;
        let (staging, result) = volumes.stage(&parent, InputPaths::Relative(paths), self)?;
        publish_new_entries(staging.path(), &parent).map(|()| result)
    }
}
