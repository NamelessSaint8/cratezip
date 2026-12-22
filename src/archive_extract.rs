use crate::{
    ArchiveReadOptions, EntryKind, ExtractionControl, Selection, inspect_selected,
    require_new_path, safe_path, split::parent_dir, suggested_destination,
};
use anyhow::{Context, Result, ensure};
use std::fmt;
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy)]
pub struct ExtractionReport {
    pub entries: usize,
    pub skipped_special: usize,
}

/// The selected members and publication control for an extraction.
#[derive(Clone, Copy)]
pub struct ExtractionRequest<'a> {
    pub options: ArchiveReadOptions<'a>,
    pub selection: &'a Selection,
    pub flat: bool,
    pub control: &'a ExtractionControl,
}

impl<'a> ExtractionRequest<'a> {
    pub fn new(
        options: ArchiveReadOptions<'a>,
        selection: &'a Selection,
        flat: bool,
        control: &'a ExtractionControl,
    ) -> Self {
        Self {
            options,
            selection,
            flat,
            control,
        }
    }
}

impl fmt::Display for ExtractionReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} entries", self.entries)?;
        if self.skipped_special > 0 {
            write!(
                f,
                " ({} links or special files skipped)",
                self.skipped_special
            )
        } else {
            Ok(())
        }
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
    extract_with_report(path, destination, password).map(|report| report.entries)
}

pub fn extract_with_report(
    path: &Path,
    destination: &Path,
    password: Option<&[u8]>,
) -> Result<ExtractionReport> {
    extract_with_options(
        path,
        destination,
        ArchiveReadOptions::for_password(password),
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
    ExtractionRequest::new(options, &Selection::default(), false, control)
        .extract(path, Some(destination))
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
    extract_here_with_report(path, password)
        .map(|(destination, report)| (destination, report.entries))
}

pub fn extract_here_with_report(
    path: &Path,
    password: Option<&[u8]>,
) -> Result<(PathBuf, ExtractionReport)> {
    extract_here_with_options(path, ArchiveReadOptions::for_password(password))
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
    ExtractionRequest::new(options, &Selection::default(), false, control).extract(path, None)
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

/// Extract to a new directory, allowing cancellation before publication.
pub fn extract_selected_controlled(
    path: &Path,
    destination: Option<&Path>,
    options: ArchiveReadOptions<'_>,
    selection: &Selection,
    flat: bool,
    control: &ExtractionControl,
) -> Result<(PathBuf, ExtractionReport)> {
    ExtractionRequest::new(options, selection, flat, control).extract(path, destination)
}

impl ExtractionRequest<'_> {
    /// Extract selected members into a new directory, or beside the archive.
    pub fn extract(
        self,
        path: &Path,
        destination: Option<&Path>,
    ) -> Result<(PathBuf, ExtractionReport)> {
        if let Some(destination) = destination {
            require_new_path(destination)?;
        }
        let parent = parent_dir(destination.unwrap_or(path));
        let (staging, count) = self.stage(path, parent, destination)?;
        loop {
            let exclusive = destination.is_some();
            let destination = match destination {
                Some(destination) => destination.to_owned(),
                None => suggested_destination(path)?,
            };
            match self.control.publish(staging.path(), &destination) {
                Ok(()) => {
                    staging.published();
                    return Ok((destination, count));
                }
                Err(error) if !exclusive && error.kind() == io::ErrorKind::AlreadyExists => {
                    self.control.retry_publication();
                }
                Err(error) => {
                    return Err(error)
                        .with_context(|| format!("Save extraction to {}", destination.display()));
                }
            }
        }
    }
}

/// Verify selected regular files, then copy their data to a stream in listing order.
pub fn extract_selected_to_writer(
    archive: &Path,
    options: ArchiveReadOptions<'_>,
    selection: &Selection,
    output: &mut impl Write,
) -> Result<()> {
    ensure!(
        !options.wim_links_or_security(),
        "WIM links and ACLs require a new extraction directory"
    );
    let entries = inspect_selected(archive, options, selection)?.entries;
    let staging = tempfile::tempdir()?;
    let (extracted, _) =
        ExtractionRequest::new(options, selection, false, &ExtractionControl::default()).stage(
            archive,
            staging.path(),
            None,
        )?;
    for entry in entries.iter().filter(|entry| entry.kind == EntryKind::File) {
        let path = extracted.path().join(safe_path(&entry.name)?);
        io::copy(&mut File::open(path)?, output)?;
    }
    output.flush().map_err(Into::into)
}
