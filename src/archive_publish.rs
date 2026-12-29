use crate::{
    ArchiveReadOptions, ExtractionControl, ExtractionReport, ExtractionRequest, Selection,
    existing_metadata, safe_path,
    split::{archive_stem, parent_dir},
};
use anyhow::{Context, Result, ensure};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub fn suggested_destination(path: &Path) -> Result<PathBuf> {
    let parent = parent_dir(path);
    let stem = archive_stem(path);
    let candidates = std::iter::once(parent.join(&stem))
        .chain((2..).map(|index| parent.join(format!("{stem} {index}"))));
    for candidate in candidates {
        if existing_metadata(&candidate)
            .with_context(|| format!("Check {}", candidate.display()))?
            .is_none()
        {
            return Ok(candidate);
        }
    }
    unreachable!()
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
    ExtractionRequest::new(options, selection, flat, control).into_directory(
        path,
        destination,
        member_prefix,
    )
}

impl ExtractionRequest<'_> {
    /// Publish selected new entries into an existing directory.
    pub fn into_directory(
        self,
        path: &Path,
        destination: &Path,
        member_prefix: Option<&str>,
    ) -> Result<ExtractionReport> {
        let (destination, staging, report) = self.stage_existing(path, destination)?;
        let source = match member_prefix {
            Some(prefix) => staging.path().join(safe_path(prefix)?),
            None => staging.path().to_owned(),
        };
        self.control.begin_publication()?;
        publish_new_entries(&source, &destination)?;
        Ok(report)
    }
}

pub(crate) fn publish_new_entries(source: &Path, destination: &Path) -> Result<()> {
    let mut moves = Vec::new();
    for child in fs::read_dir(source)? {
        let child = child?;
        let target = destination.join(child.file_name());
        require_new_path(&target)?;
        moves.push((child.path(), target));
    }
    publish_moves(&moves, |from, to| {
        publish_staged_entry(from, to).map_err(Into::into)
    })
}

fn publish_moves(
    moves: &[(PathBuf, PathBuf)],
    relocate: impl Fn(&Path, &Path) -> Result<()>,
) -> Result<()> {
    apply_moves(moves, relocate, |_, _| Ok(())).map_err(|failure| {
        failure.rollback.map_or(failure.error, |error| {
            error.context("Roll back the published entries")
        })
    })
}

pub(crate) struct PublicationFailure {
    pub(crate) error: anyhow::Error,
    pub(crate) rollback: Option<anyhow::Error>,
}

/// Apply a publication journal and undo its completed prefix on any failure.
pub(crate) fn apply_moves(
    moves: &[(PathBuf, PathBuf)],
    relocate: impl Fn(&Path, &Path) -> Result<()>,
    verify: impl Fn(&Path, &Path) -> Result<()>,
) -> Result<(), PublicationFailure> {
    let mut applied = 0;
    let result: Result<()> = (|| {
        for (from, to) in moves {
            relocate(from, to).with_context(|| format!("Save {}", to.display()))?;
            applied += 1;
            verify(from, to)?;
        }
        Ok(())
    })();
    result.map_err(|error| PublicationFailure {
        error,
        rollback: undo_moves(&moves[..applied], relocate).err(),
    })
}

fn undo_moves(
    moves: &[(PathBuf, PathBuf)],
    relocate: impl Fn(&Path, &Path) -> Result<()>,
) -> Result<()> {
    let mut first_error = None;
    for (from, to) in moves.iter().rev() {
        if let Err(error) = relocate(to, from) {
            first_error.get_or_insert(error);
        }
    }
    first_error.map_or(Ok(()), Err)
}

#[cfg(not(windows))]
pub(crate) fn publish_staged_entry(from: &Path, to: &Path) -> io::Result<()> {
    publish_directory(from, to)
}

#[cfg(windows)]
pub(crate) fn publish_staged_entry(from: &Path, to: &Path) -> io::Result<()> {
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

#[cfg(any(target_vendor = "apple", target_os = "linux", target_os = "android"))]
pub(crate) fn publish_directory(from: &Path, to: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE).map_err(Into::into)
}

#[cfg(windows)]
pub(crate) fn publish_directory(from: &Path, to: &Path) -> io::Result<()> {
    use io::ErrorKind::{AlreadyExists, DirectoryNotEmpty, PermissionDenied};

    fs::rename(from, to).map_err(|error| {
        // Windows can report either error when another writer claims the destination.
        if matches!(error.kind(), DirectoryNotEmpty | PermissionDenied)
            && to.symlink_metadata().is_ok()
        {
            AlreadyExists.into()
        } else {
            error
        }
    })
}

#[cfg(not(any(
    windows,
    target_vendor = "apple",
    target_os = "linux",
    target_os = "android"
)))]
pub(crate) fn publish_directory(_from: &Path, _to: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Exclusive directory moves are unavailable on this platform",
    ))
}

pub(crate) fn require_new_path(path: &Path) -> Result<()> {
    ensure!(
        existing_metadata(path)
            .with_context(|| format!("Check {}", path.display()))?
            .is_none(),
        "Destination already exists: {}",
        path.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(any(
        windows,
        target_vendor = "apple",
        target_os = "linux",
        target_os = "android"
    ))]
    #[test]
    fn occupied_extraction_directory_is_a_publication_collision() {
        let root = tempfile::tempdir().unwrap();
        let staged = root.path().join("staged");
        let destination = root.path().join("output");
        fs::create_dir(&staged).unwrap();
        fs::create_dir(&destination).unwrap();
        fs::write(staged.join("file"), b"staged").unwrap();
        fs::write(destination.join("file"), b"existing").unwrap();

        let error = publish_directory(&staged, &destination).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(staged.join("file")).unwrap(), b"staged");
        assert_eq!(fs::read(destination.join("file")).unwrap(), b"existing");
    }

    #[test]
    fn late_collision_restores_already_published_entries() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("staged");
        let destination = root.path().join("output");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&destination).unwrap();
        let first = source.join("first");
        let second = source.join("second");
        fs::write(&first, b"first").unwrap();
        fs::write(&second, b"second").unwrap();
        let collision = destination.join("second");
        fs::write(&collision, b"concurrent output").unwrap();
        let published = destination.join("first");
        let error = publish_moves(
            &[
                (first.clone(), published.clone()),
                (second.clone(), collision.clone()),
            ],
            |from, to| publish_staged_entry(from, to).map_err(Into::into),
        )
        .unwrap_err();
        assert!(format!("{error:#}").contains("Save"));
        assert_eq!(fs::read(first).unwrap(), b"first");
        assert_eq!(fs::read(second).unwrap(), b"second");
        assert_eq!(fs::read(collision).unwrap(), b"concurrent output");
        assert!(!published.exists());
    }

    #[test]
    fn rollback_attempts_all_moves_after_a_conflict() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("staged");
        let destination = root.path().join("output");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&destination).unwrap();
        let first = source.join("first");
        let second = source.join("second");
        let published_first = destination.join("first");
        let published_second = destination.join("second");
        let third = source.join("third");
        let occupied = destination.join("occupied");
        fs::write(&first, b"first").unwrap();
        fs::write(&second, b"second").unwrap();
        fs::write(&third, b"third").unwrap();
        fs::write(&occupied, b"occupied").unwrap();
        let error = publish_moves(
            &[
                (first.clone(), published_first.clone()),
                (second.clone(), published_second.clone()),
                (third.clone(), occupied.clone()),
            ],
            |from, to| {
                publish_staged_entry(from, to)?;
                if from == second {
                    // Another writer claims the staged name before rollback.
                    fs::write(&second, b"concurrent")?;
                }
                Ok(())
            },
        )
        .unwrap_err();
        assert!(format!("{error:#}").contains("Roll back the published entries"));
        assert_eq!(fs::read(third).unwrap(), b"third");
        assert_eq!(fs::read(occupied).unwrap(), b"occupied");
        assert_eq!(fs::read(first).unwrap(), b"first");
        assert_eq!(fs::read(second).unwrap(), b"concurrent");
        assert_eq!(fs::read(published_second).unwrap(), b"second");
        assert!(!published_first.exists());
    }

    #[cfg(unix)]
    #[test]
    fn inaccessible_parent_is_not_a_free_destination() {
        let root = tempfile::tempdir().unwrap();
        let existing = root.path().join("file");
        fs::write(&existing, b"file").unwrap();
        let path = existing.join("archive.zip");
        assert!(suggested_destination(&path).is_err());
        assert!(require_new_path(&path).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn dangling_link_is_an_occupied_name() {
        let root = tempfile::tempdir().unwrap();
        let archive = root.path().join("archive.zip");
        let link = root.path().join("archive");
        std::os::unix::fs::symlink(root.path().join("missing"), &link).unwrap();
        assert!(require_new_path(&link).is_err());
        assert_eq!(
            suggested_destination(&archive).unwrap(),
            root.path().join("archive 2")
        );
        assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
    }
}
