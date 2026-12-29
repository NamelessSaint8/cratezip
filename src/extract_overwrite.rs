use crate::{
    ArchiveReadOptions, ExtractionControl, ExtractionReport, ExtractionRequest, Selection,
    archive_publish::{PublicationFailure, apply_moves},
    existing_metadata, parent_dir, publish_staged_entry,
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
    ExtractionRequest::new(options, selection, flat, control).overwriting(path, destination, mode)
}

impl ExtractionRequest<'_> {
    /// Merge verified output into an existing directory under the chosen overwrite policy.
    pub fn overwriting(
        self,
        path: &Path,
        destination: &Path,
        mode: OverwriteMode,
    ) -> Result<ExtractionReport> {
        let (destination, staging, mut report) = self.stage_existing(path, destination)?;
        let backup = tempfile::Builder::new()
            .prefix(".cratezip-overwrite-")
            .tempdir_in(&destination)?;
        let mut publication = Publication {
            mode,
            backup: backup.path(),
            archive: &fs::canonicalize(path)?,
            staging: staging.path(),
            moves: Vec::new(),
            skipped: HashSet::new(),
        };
        publication.plan(staging.path(), &destination)?;
        let Publication { moves, skipped, .. } = publication;
        self.control.begin_publication()?;
        publish(&destination, backup, &moves)?;
        // Count archive members only. Staging also contains directories created
        // implicitly as parents of members, which never contribute to the report.
        let skipped_members = staging
            .member_paths
            .iter()
            .filter(|path| path.ancestors().any(|ancestor| skipped.contains(ancestor)))
            .count();
        report.entries -= skipped_members;
        Ok(report)
    }
}

fn publish(root: &Path, backup: tempfile::TempDir, moves: &[(PathBuf, PathBuf)]) -> Result<()> {
    match apply_moves(
        moves,
        |from, to| move_below(root, from, to),
        |from, to| verify_backup_file(backup.path(), from, to),
    ) {
        Ok(()) => remove_backups(backup),
        Err(failure) => retain_failed_backup(backup, failure),
    }
}

fn verify_backup_file(backup: &Path, from: &Path, to: &Path) -> Result<()> {
    if to.parent() != Some(backup) {
        return Ok(());
    }
    let metadata = to.symlink_metadata()?;
    ensure!(
        metadata.is_file() && !is_link(&metadata),
        "Replacement target changed: {}",
        from.display()
    );
    Ok(())
}

fn retain_failed_backup(backup: tempfile::TempDir, failure: PublicationFailure) -> Result<()> {
    if let Some(rollback) = failure.rollback {
        let retained = backup.keep();
        return Err(failure.error).context(format!(
            "Could not roll back all output ({rollback:#}). Backup directory: {}",
            retained.display()
        ));
    }
    Err(failure.error)
}

fn remove_backups(backup: tempfile::TempDir) -> Result<()> {
    let saved = backup.keep();
    // Only remove files that were backed up for replacement. A directory
    // introduced concurrently stays intact rather than being removed recursively.
    for child in fs::read_dir(&saved)? {
        fs::remove_file(child?.path())?;
    }
    fs::remove_dir(&saved).with_context(|| format!("Clean up backups in {}", saved.display()))
}

struct Publication<'a> {
    mode: OverwriteMode,
    backup: &'a Path,
    archive: &'a Path,
    staging: &'a Path,
    moves: Vec<(PathBuf, PathBuf)>,
    skipped: HashSet<PathBuf>,
}

struct Collision<'a> {
    from: PathBuf,
    name: OsString,
    destination: &'a Path,
    reserved: &'a mut HashSet<OsString>,
    target: PathBuf,
    existing: Metadata,
}

impl Publication<'_> {
    fn plan(&mut self, source: &Path, destination: &Path) -> Result<()> {
        let mut children = fs::read_dir(source)?
            .map(|child| child.map(|child| (child.file_name(), child)))
            .collect::<io::Result<Vec<_>>>()?;
        children.sort_unstable_by(|(left, _), (right, _)| left.cmp(right));
        let mut reserved = if matches!(
            self.mode,
            OverwriteMode::RenameIncoming | OverwriteMode::RenameExisting
        ) {
            children.iter().map(|(name, _)| name_key(name)).collect()
        } else {
            HashSet::new()
        };
        for child in children {
            self.plan_child(child, destination, &mut reserved)?;
        }
        Ok(())
    }

    fn plan_child(
        &mut self,
        (name, child): (OsString, fs::DirEntry),
        destination: &Path,
        reserved: &mut HashSet<OsString>,
    ) -> Result<()> {
        let from = child.path();
        let target = destination.join(&name);
        let source_is_dir = child.file_type()?.is_dir();
        let Some(existing) = existing_metadata(&target)? else {
            self.moves.push((from, target));
            return Ok(());
        };
        if merges_directories(source_is_dir, &existing) {
            return self.plan(&from, &target);
        }
        self.plan_collision(Collision {
            from,
            name,
            destination,
            reserved,
            target,
            existing,
        })
    }

    fn plan_collision(&mut self, mut collision: Collision<'_>) -> Result<()> {
        match self.mode {
            OverwriteMode::Skip => {
                self.skipped
                    .insert(collision.from.strip_prefix(self.staging)?.to_owned());
            }
            OverwriteMode::RenameIncoming => {
                let to = unused_name(&mut collision)?;
                self.moves.push((collision.from, to));
            }
            OverwriteMode::RenameExisting | OverwriteMode::Replace => {
                self.replace_collision(collision)?;
            }
        }
        Ok(())
    }

    fn replace_collision(&mut self, mut collision: Collision<'_>) -> Result<()> {
        ensure!(
            !is_link(&collision.existing)
                && (collision.existing.is_file() || collision.existing.is_dir()),
            "Cannot replace a link or special file: {}",
            collision.target.display()
        );
        let existing_path = fs::canonicalize(&collision.target)?;
        ensure!(
            !self.archive.starts_with(&existing_path)
                && !same_numbered_set(self.archive, &existing_path),
            "Extraction would move an input archive: {}",
            collision.target.display()
        );
        let saved = self.save_target(&mut collision)?;
        self.moves.push((collision.target.clone(), saved));
        self.moves.push((collision.from, collision.target));
        Ok(())
    }

    fn save_target(&self, collision: &mut Collision<'_>) -> Result<PathBuf> {
        if self.mode == OverwriteMode::RenameExisting {
            return unused_name(collision);
        }
        ensure!(
            collision.existing.is_file(),
            "Cannot replace a directory: {}",
            collision.target.display()
        );
        Ok(self.backup.join(self.moves.len().to_string()))
    }
}

fn merges_directories(source_is_dir: bool, existing: &Metadata) -> bool {
    source_is_dir && existing.is_dir() && !is_link(existing)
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

fn unused_name(collision: &mut Collision<'_>) -> Result<PathBuf> {
    let staged = parent_dir(&collision.from);
    let name = Path::new(&collision.name);
    let stem = name.file_stem().context("Missing filename")?;
    for suffix in 1..=1_000_000 {
        let mut candidate = stem.to_owned();
        candidate.push(format!("_{suffix}"));
        if let Some(extension) = name.extension() {
            candidate.push(".");
            candidate.push(extension);
        }
        let path = collision.destination.join(&candidate);
        let key = name_key(&candidate);
        if collision.reserved.contains(&key) || existing_metadata(&path)?.is_some() {
            continue;
        }
        // The staging directory also exposes filesystem aliases of incoming names.
        if existing_metadata(&staged.join(&candidate))?.is_some() {
            continue;
        }
        collision.reserved.insert(key);
        return Ok(path);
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

    #[test]
    fn a_changed_replacement_target_is_restored_after_verification_fails() {
        let temporary = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(temporary.path()).unwrap();
        let backup = tempfile::tempdir_in(&root).unwrap();
        let target = root.join("existing");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("precious.txt"), b"keep the directory").unwrap();

        // A directory replaced a file after the publication plan was built.
        let saved = backup.path().join("saved");
        let error = publish(&root, backup, &[(target.clone(), saved.clone())]).unwrap_err();
        assert!(format!("{error:#}").contains("Replacement target changed"));
        assert_eq!(
            fs::read(target.join("precious.txt")).unwrap(),
            b"keep the directory"
        );
        assert!(!saved.exists());
    }

    #[test]
    fn unexpected_directory_in_backups_is_preserved() {
        let root = tempfile::tempdir().unwrap();
        let backup = tempfile::tempdir_in(root.path()).unwrap();
        let saved = backup.path().join("unexpected");
        fs::create_dir(&saved).unwrap();
        fs::write(saved.join("data"), b"precious").unwrap();
        assert!(remove_backups(backup).is_err());
        assert_eq!(fs::read(saved.join("data")).unwrap(), b"precious");
    }

    #[test]
    fn move_below_rejects_paths_outside_the_destination() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let from = root.path().join("incoming");
        let target = outside.path().join("target");
        fs::write(&from, b"data").unwrap();
        let error = move_below(root.path(), &from, &target).unwrap_err();
        assert!(format!("{error:#}").contains("Extraction path left the destination"));
        assert_eq!(fs::read(from).unwrap(), b"data");
        assert!(!target.exists());
    }

    #[test]
    fn rollback_retains_backup_if_original_name_was_reoccupied() {
        let temporary = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(temporary.path()).unwrap();
        let backup = tempfile::tempdir_in(&root).unwrap();
        let target = root.join("existing");
        let saved = backup.path().join("saved");
        fs::write(&target, b"original").unwrap();
        let failure = apply_moves(
            &[(target.clone(), saved.clone())],
            |from, to| move_below(&root, from, to),
            |_, _| {
                // A concurrent occupant claims the original name after the backup move.
                fs::write(&target, b"new occupant")?;
                Err(anyhow::anyhow!("publication failed"))
            },
        )
        .unwrap_err();
        let error = retain_failed_backup(backup, failure).unwrap_err();
        assert!(format!("{error:#}").contains("Could not roll back all output"));
        assert_eq!(fs::read(saved).unwrap(), b"original");
        assert_eq!(fs::read(target).unwrap(), b"new occupant");
    }

    #[test]
    fn move_below_refuses_a_directory_replaced_by_a_file() {
        let temporary = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(temporary.path()).unwrap();
        let from = root.join("incoming");
        let parent = root.join("directory");
        fs::write(&from, b"data").unwrap();
        fs::create_dir(&parent).unwrap();
        fs::remove_dir(&parent).unwrap();
        fs::write(&parent, b"new occupant").unwrap();
        let error = move_below(&root, &from, &parent.join("output")).unwrap_err();
        assert!(format!("{error:#}").contains("Extraction folder changed"));
        assert_eq!(fs::read(&from).unwrap(), b"data");
        assert_eq!(fs::read(&parent).unwrap(), b"new occupant");
    }

    #[test]
    fn publication_leaves_a_replaced_destination_root_untouched() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("destination");
        let incoming = temporary.path().join("incoming");
        fs::write(&root, b"new occupant").unwrap();
        fs::write(&incoming, b"staged data").unwrap();

        let error = move_below(&root, &incoming, &root.join("output")).unwrap_err();
        assert_eq!(error.to_string(), "Extraction destination changed");
        assert_eq!(fs::read(&root).unwrap(), b"new occupant");
        assert_eq!(fs::read(&incoming).unwrap(), b"staged data");
    }

    #[cfg(unix)]
    #[test]
    fn move_below_refuses_changed_parent_symlink() {
        let temporary = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(temporary.path()).unwrap();
        let outside = tempfile::tempdir().unwrap();
        let from = root.join("incoming");
        let link = root.join("directory");
        fs::write(&from, b"data").unwrap();
        std::os::unix::fs::symlink(outside.path(), &link).unwrap();
        let error = move_below(&root, &from, &link.join("output")).unwrap_err();
        assert!(format!("{error:#}").contains("Extraction folder changed"));
        assert!(!outside.path().join("output").exists());
        assert_eq!(fs::read(from).unwrap(), b"data");
    }
}
