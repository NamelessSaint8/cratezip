use crate::{
    ArchiveReadOptions, ExtractionControl, ExtractionReport, Selection, publish_staged_entry,
    stage_extraction,
};
use anyhow::{Context, Result, ensure};
use std::{
    collections::HashSet,
    ffi::{OsStr, OsString},
    fs::{self, Metadata},
    io,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OverwriteMode {
    Replace,
    Skip,
    RenameIncoming,
    RenameExisting,
}

/// Verify selected archive data before merging it into an existing directory.
pub fn extract_overwriting(
    path: &Path,
    destination: &Path,
    options: ArchiveReadOptions<'_>,
    selection: &Selection,
    flat: bool,
    mode: OverwriteMode,
) -> Result<ExtractionReport> {
    extract_overwriting_controlled(
        path,
        destination,
        options,
        selection,
        flat,
        mode,
        &ExtractionControl::default(),
    )
}

/// Merge verified output into an existing directory, allowing cancellation before publication.
pub fn extract_overwriting_controlled(
    path: &Path,
    destination: &Path,
    options: ArchiveReadOptions<'_>,
    selection: &Selection,
    flat: bool,
    mode: OverwriteMode,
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
    let (staging, mut report) =
        stage_extraction(path, &destination, None, options, control, selection, flat)?;
    let backup = tempfile::Builder::new()
        .prefix(".cratezip-overwrite-")
        .tempdir_in(&destination)?;
    let mut publication = Publication {
        mode,
        backup: backup.path(),
        archive: &fs::canonicalize(path)?,
        moves: Vec::new(),
        skipped: 0,
    };
    publication.plan(staging.path(), &destination)?;
    let Publication { moves, skipped, .. } = publication;
    control.begin_publication()?;
    publish(&destination, backup, &moves)?;
    report.entries = report.entries.saturating_sub(skipped);
    Ok(report)
}

fn publish(root: &Path, backup: tempfile::TempDir, moves: &[(PathBuf, PathBuf)]) -> Result<()> {
    let mut applied = 0;
    let result = (|| {
        for (from, to) in moves {
            move_below(root, from, to).with_context(|| format!("Save {}", to.display()))?;
            applied += 1;
            if to.parent() == Some(backup.path()) {
                let metadata = to.symlink_metadata()?;
                ensure!(
                    metadata.is_file() && !is_link(&metadata),
                    "Replacement target changed: {}",
                    from.display()
                );
            }
        }
        Ok::<(), anyhow::Error>(())
    })();
    if let Err(error) = result {
        let mut rollback_error = None;
        for (from, to) in moves[..applied].iter().rev() {
            if let Err(failure) = move_below(root, to, from) {
                rollback_error.get_or_insert(failure);
            }
        }
        if let Some(failure) = rollback_error {
            let retained = backup.keep();
            return Err(error).context(format!(
                "Could not roll back all output ({failure:#}). Backup directory: {}",
                retained.display()
            ));
        }
        return Err(error);
    }
    let saved = backup.keep();
    // Only remove files that were backed up for replacement. A directory
    // introduced concurrently stays intact rather than being removed recursively.
    (|| {
        for child in fs::read_dir(&saved)? {
            fs::remove_file(child?.path())?;
        }
        fs::remove_dir(&saved)
    })()
    .with_context(|| format!("Clean up backups in {}", saved.display()))
}

struct Publication<'a> {
    mode: OverwriteMode,
    backup: &'a Path,
    archive: &'a Path,
    moves: Vec<(PathBuf, PathBuf)>,
    skipped: usize,
}

impl Publication<'_> {
    fn plan(&mut self, source: &Path, destination: &Path) -> Result<()> {
        let mut children = fs::read_dir(source)?.collect::<io::Result<Vec<_>>>()?;
        children.sort_unstable_by_key(|child| child.file_name());
        let mut reserved: HashSet<_> = children
            .iter()
            .map(|child| name_key(&child.file_name()))
            .collect();
        for child in children {
            let from = child.path();
            let name = child.file_name();
            let target = destination.join(&name);
            let source_is_dir = child.file_type()?.is_dir();
            let Some(existing) = existing(&target)? else {
                self.moves.push((from, target));
                continue;
            };
            let linked = is_link(&existing);
            if source_is_dir && existing.is_dir() && !linked {
                self.plan(&from, &target)?;
                continue;
            }
            match self.mode {
                OverwriteMode::Skip => self.skipped += count_entries(&child)?,
                OverwriteMode::RenameIncoming => {
                    let to = unused_name(destination, &name, &mut reserved)?;
                    self.moves.push((from, to));
                }
                OverwriteMode::RenameExisting | OverwriteMode::Replace => {
                    ensure!(
                        !linked && (existing.is_file() || existing.is_dir()),
                        "Cannot replace a link or special file: {}",
                        target.display()
                    );
                    let existing_path = fs::canonicalize(&target)?;
                    ensure!(
                        !self.archive.starts_with(&existing_path)
                            && !same_numbered_set(self.archive, &existing_path),
                        "Extraction would move an input archive: {}",
                        target.display()
                    );
                    let saved = if self.mode == OverwriteMode::RenameExisting {
                        unused_name(destination, &name, &mut reserved)?
                    } else {
                        ensure!(
                            existing.is_file(),
                            "Cannot replace a directory: {}",
                            target.display()
                        );
                        self.backup.join(self.moves.len().to_string())
                    };
                    self.moves.push((target.clone(), saved));
                    self.moves.push((from, target));
                }
            }
        }
        Ok(())
    }
}

fn same_numbered_set(left: &Path, right: &Path) -> bool {
    if left.parent() != right.parent() {
        return false;
    }
    let base = |path: &Path| {
        path.file_name()
            .and_then(OsStr::to_str)
            .and_then(crate::split::numbered_name)
            .map(|(base, _)| base.to_ascii_lowercase())
    };
    base(left)
        .zip(base(right))
        .is_some_and(|(left, right)| left == right)
}

fn count_entries(entry: &fs::DirEntry) -> io::Result<usize> {
    let mut count = 1;
    if entry.file_type()?.is_dir() {
        for child in fs::read_dir(entry.path())? {
            count += count_entries(&child?)?;
        }
    }
    Ok(count)
}

fn existing(path: &Path) -> io::Result<Option<Metadata>> {
    match path.symlink_metadata() {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn unused_name(
    directory: &Path,
    name: &OsStr,
    reserved: &mut HashSet<OsString>,
) -> Result<PathBuf> {
    let name = Path::new(name);
    let stem = name.file_stem().context("Missing filename")?;
    for suffix in 1..=1_000_000 {
        let mut candidate = stem.to_owned();
        candidate.push(format!("_{suffix}"));
        if let Some(extension) = name.extension() {
            candidate.push(".");
            candidate.push(extension);
        }
        let path = directory.join(&candidate);
        let key = name_key(&candidate);
        if !reserved.contains(&key) && existing(&path)?.is_none() {
            reserved.insert(key);
            return Ok(path);
        }
    }
    anyhow::bail!("No unused filename for {}", name.display());
}

fn name_key(name: &OsStr) -> OsString {
    if cfg!(windows) {
        name.to_string_lossy().to_lowercase().into()
    } else {
        name.to_owned()
    }
}

fn is_link(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

fn move_below(root: &Path, from: &Path, to: &Path) -> Result<()> {
    let metadata = root.symlink_metadata()?;
    ensure!(
        metadata.is_dir() && !is_link(&metadata),
        "Extraction destination changed"
    );
    for path in [from, to] {
        let parent = path.parent().context("Missing extraction parent")?;
        let relative = parent
            .strip_prefix(root)
            .context("Extraction path left the destination")?;
        let mut directory = root.to_owned();
        for part in relative.components() {
            directory.push(part);
            let metadata = directory.symlink_metadata()?;
            ensure!(
                metadata.is_dir() && !is_link(&metadata),
                "Extraction folder changed: {}",
                directory.display()
            );
        }
    }
    publish_staged_entry(from, to)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_late_publication_conflict_restores_the_replaced_file() {
        let temporary = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(temporary.path()).unwrap();
        let backup = tempfile::tempdir_in(&root).unwrap();
        let kept = root.join("existing.txt");
        let replacement = root.join("incoming.txt");
        let other = root.join("another-incoming.txt");
        let occupied = root.join("occupied.txt");
        fs::write(&kept, b"original").unwrap();
        fs::write(&replacement, b"replacement").unwrap();
        fs::write(&other, b"another").unwrap();
        fs::write(&occupied, b"late output").unwrap();
        let moves = [
            (kept.clone(), backup.path().join("saved")),
            (replacement.clone(), kept.clone()),
            (other.clone(), occupied.clone()),
        ];
        assert!(publish(&root, backup, &moves).is_err());
        assert_eq!(fs::read(kept).unwrap(), b"original");
        assert_eq!(fs::read(replacement).unwrap(), b"replacement");
        assert_eq!(fs::read(other).unwrap(), b"another");
        assert_eq!(fs::read(occupied).unwrap(), b"late output");
    }
}
