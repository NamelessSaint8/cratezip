use crate::{
    ArchiveWriteOptions, CreateEncryption, Format, InputPaths,
    archive_write::CreationOptions,
    publish_directory, publish_new_entries, require_new_path, safe_path,
    split::{self, parent_dir},
};
use anyhow::{Context, Result, ensure};
use std::fs::{self, File, OpenOptions};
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
    NumberedDestination {
        volume_folder,
        archive_name,
        bytes_per_volume,
    }
    .create(paths, CreationOptions::new(encryption, Default::default()))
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
        self.create_from_paths(InputPaths::Basenames(paths), options)
    }

    fn create_from_paths(
        self,
        paths: InputPaths<'_>,
        options: CreationOptions<'_>,
    ) -> Result<(usize, usize)> {
        let Self {
            volume_folder,
            archive_name,
            bytes_per_volume,
        } = self;
        ensure!(
            bytes_per_volume >= 1024,
            "Each volume must be at least 1024 bytes"
        );
        require_new_path(volume_folder)?;
        let filename = safe_path(archive_name)?;
        ensure!(
            filename.file_name() == Some(std::ffi::OsStr::new(archive_name)),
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
        let items = options.create(paths, &archive)?;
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
        let staging = tempfile::tempdir_in(&parent)?;
        let volumes = staging.path().join("volumes");
        let result = NumberedDestination {
            volume_folder: &volumes,
            archive_name: name,
            bytes_per_volume,
        }
        .create_from_paths(InputPaths::Relative(paths), self)?;
        publish_new_entries(&volumes, &parent).map(|()| result)
    }
}
