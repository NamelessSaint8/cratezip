#[cfg(windows)]
use crate::wim_native;
use crate::{
    Archive, ArchiveMemberNotFound, ArchiveReadOptions, Entry, EntryKind, ExtractionControl,
    ExtractionReport, ExtractionRequest, ExtractionWriter, Selection, parent_dir, safe_path,
    wim_restore::{self, RestoreEntry},
};
use anyhow::{Context, Result, bail, ensure};
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::BufWriter;
use std::path::{Path, PathBuf};

pub(crate) struct StagedExtraction {
    // Restore the original permissions before TempDir attempts cleanup.
    #[cfg(windows)]
    pub(crate) acls: wim_native::RestoreAcls,
    directory: tempfile::TempDir,
    pub(crate) member_paths: HashSet<PathBuf>,
}

impl StagedExtraction {
    pub(crate) fn path(&self) -> &Path {
        self.directory.path()
    }

    pub(crate) fn published(self) {
        #[cfg(windows)]
        {
            let mut acls = self.acls;
            acls.commit();
        }
        let _ = self.directory.keep();
    }
}

#[derive(Clone, Copy)]
pub(crate) struct StageRequest<'a> {
    pub(crate) parent: &'a Path,
    pub(crate) destination: Option<&'a Path>,
    pub(crate) options: ArchiveReadOptions<'a>,
    pub(crate) control: &'a ExtractionControl,
    pub(crate) selection: &'a Selection,
    pub(crate) flat: bool,
}

impl ExtractionRequest<'_> {
    pub(crate) fn stage(
        self,
        path: &Path,
        parent: &Path,
        destination: Option<&Path>,
    ) -> Result<(StagedExtraction, ExtractionReport)> {
        stage_extraction(
            path,
            StageRequest {
                parent,
                destination,
                options: self.options,
                control: self.control,
                selection: self.selection,
                flat: self.flat,
            },
        )
    }

    pub(crate) fn stage_existing(
        self,
        path: &Path,
        destination: &Path,
    ) -> Result<(PathBuf, StagedExtraction, ExtractionReport)> {
        ensure!(
            !self.options.wim_links_or_security(),
            "WIM links and ACLs require a new extraction directory"
        );
        let destination = fs::canonicalize(destination)?;
        ensure!(
            destination.is_dir(),
            "Choose an existing extraction directory"
        );
        let (staging, report) = self.stage(path, &destination, None)?;
        Ok((destination, staging, report))
    }
}

struct EntryStager<'a> {
    staging: PathBuf,
    request: StageRequest<'a>,
    skip_special: bool,
    skipped_special: usize,
    seen: HashSet<PathBuf>,
    flat_names: HashSet<String>,
    bounded_paths: Option<HashSet<PathBuf>>,
}

impl<'a> EntryStager<'a> {
    fn new(staging: &Path, request: StageRequest<'a>, skip_special: bool) -> Self {
        Self {
            staging: staging.to_owned(),
            request,
            skip_special,
            skipped_special: 0,
            seen: HashSet::new(),
            flat_names: HashSet::new(),
            bounded_paths: request.control.has_output_limit().then(HashSet::new),
        }
    }

    fn finish_report(self) -> Result<(ExtractionReport, HashSet<PathBuf>)> {
        let expects_members = self.request.flat || !self.request.selection.is_empty();
        let entries = self.seen.len();
        if entries == 0 && expects_members {
            ensure!(
                self.skipped_special == 0,
                "No extractable archive members match"
            );
            return Err(
                ArchiveMemberNotFound("No extractable archive members match".into()).into(),
            );
        }
        Ok((
            ExtractionReport {
                entries,
                skipped_special: self.skipped_special,
            },
            self.seen,
        ))
    }

    fn open(
        &mut self,
        entry: &Entry,
        record: Option<&mut RestoreEntry>,
    ) -> Result<Option<ExtractionWriter>> {
        self.request.control.check_cancelled()?;
        let relative = safe_path(&entry.name)?;
        if !self.request.selection.matches(&relative) {
            return Ok(None);
        }
        if self.skip_special && entry.kind == EntryKind::Special {
            self.skipped_special += 1;
            return Ok(None);
        }
        let relative = if self.request.flat {
            if entry.kind == EntryKind::Directory {
                return Ok(None);
            }
            let name = relative
                .file_name()
                .context("Missing archive member filename")?;
            ensure!(
                self.flat_names
                    .insert(name.to_string_lossy().to_ascii_lowercase()),
                "Flat extraction filename collision: {}",
                entry.name
            );
            PathBuf::from(name)
        } else {
            relative
        };
        self.check_output_bounds(&relative)?;
        let target = self.staging.join(&relative);
        let output = self.open_staged_entry(entry, relative, &target)?;
        if let Some(record) = record {
            record.destination = Some(target);
        }
        Ok(output.map(|file| ExtractionWriter {
            file,
            control: self.request.control.clone(),
        }))
    }

    fn open_staged_entry(
        &mut self,
        entry: &Entry,
        relative: PathBuf,
        target: &Path,
    ) -> Result<Option<BufWriter<File>>> {
        let restoring_link = self.request.options.wim_links && entry.kind == EntryKind::Special;
        let root_allowed = entry.kind == EntryKind::Directory || restoring_link;
        ensure!(
            !relative.as_os_str().is_empty() || root_allowed,
            "Unsafe archive path: {:?}",
            entry.name
        );
        ensure!(
            self.seen.insert(relative),
            "Duplicate archive entry: {}",
            entry.name
        );
        let directory = match entry.kind {
            EntryKind::Directory => target,
            EntryKind::Special if !restoring_link => {
                bail!("Cannot extract links or special files: {}", entry.name)
            }
            _ => parent_dir(target),
        };
        fs::create_dir_all(directory)?;
        if entry.kind != EntryKind::File {
            return Ok(None);
        }
        let output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(target)
            .with_context(|| format!("Create {}", entry.name))?;
        Ok(Some(BufWriter::with_capacity(128 * 1024, output)))
    }

    fn check_output_bounds(&mut self, relative: &Path) -> Result<()> {
        let Some(paths) = &mut self.bounded_paths else {
            return Ok(());
        };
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
        Ok(())
    }
}

pub(crate) fn stage_extraction(
    path: &Path,
    request: StageRequest<'_>,
) -> Result<(StagedExtraction, ExtractionReport)> {
    let StageRequest {
        parent,
        options,
        control,
        flat,
        ..
    } = request;
    ensure!(
        !flat || !options.wim_links_or_security(),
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
        member_paths: HashSet::new(),
    };
    control.check_cancelled()?;
    let mut restore = if let Archive::Wim(image) = &mut archive {
        image.verify_integrity(|| control.check_cancelled())?;
        std::mem::take(&mut image.restore)
    } else {
        Vec::new()
    };
    let skip_special = skips_special_entries(&archive);
    let mut stager = EntryStager::new(staging.path(), request, skip_special);
    // WIM restore records follow the member order; optional XML streams are last.
    let mut records = restore.iter_mut();
    let processed = archive.write_members(password, |entry| stager.open(entry, records.next()));
    control.check_cancelled()?;
    processed?;
    if let Archive::Wim(archive) = &mut archive {
        wim_restore::restore(archive, &mut staging, request, restore)?;
    }
    let (report, member_paths) = stager.finish_report()?;
    staging.member_paths = member_paths;
    Ok((staging, report))
}

fn skips_special_entries(archive: &Archive) -> bool {
    matches!(
        archive,
        Archive::Debian(_)
            | Archive::Rpm(_)
            | Archive::Initramfs(_)
            | Archive::Squash(_)
            | Archive::Dmg(_)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CreateEncryption, create_with_encryption};
    use sha2::{Digest, Sha256};
    use std::sync::{Arc, Mutex};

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
            StageRequest {
                parent: root,
                destination: None,
                options,
                control: &control,
                selection: &Selection::default(),
                flat: false,
            },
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
            StageRequest {
                parent: root,
                destination: None,
                options,
                control: &control,
                selection: &Selection::default(),
                flat: false,
            },
        )
        .unwrap();
        control.publish(staging.path(), &destination).unwrap();
        assert!(!control.cancel());
        assert!(destination.join("synthetic.txt").is_file());
    }
}
