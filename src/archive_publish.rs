use crate::{
    ArchiveReadOptions, ExtractionControl, ExtractionReport, Selection, StageRequest, safe_path,
    split::{archive_stem, parent_dir},
    stage_extraction,
};
use anyhow::{Context, Result, bail, ensure};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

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
        !options.wim_links_or_security(),
        "WIM links and ACLs require a new extraction directory"
    );
    let destination = fs::canonicalize(destination)?;
    ensure!(
        destination.is_dir(),
        "Choose an existing extraction directory"
    );
    let (staging, report) = stage_extraction(
        path,
        StageRequest {
            parent: &destination,
            destination: None,
            options,
            control,
            selection,
            flat,
        },
    )?;
    let source = match member_prefix {
        Some(prefix) => staging.path().join(safe_path(prefix)?),
        None => staging.path().to_owned(),
    };
    control.begin_publication()?;
    publish_new_entries(&source, &destination)?;
    Ok(report)
}

pub(crate) fn publish_new_entries(source: &Path, destination: &Path) -> Result<()> {
    let mut moves = Vec::new();
    for child in fs::read_dir(source)? {
        let child = child?;
        let target = destination.join(child.file_name());
        require_new_path(&target)?;
        moves.push((child.path(), target));
    }
    publish_moves(&moves)
}

fn publish_moves(moves: &[(PathBuf, PathBuf)]) -> Result<()> {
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
pub(crate) fn publish_directory(_from: &Path, _to: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Exclusive directory moves are unavailable on this platform",
    ))
}

pub(crate) fn require_new_path(path: &Path) -> Result<()> {
    match path.symlink_metadata() {
        Ok(_) => bail!("Destination already exists: {}", path.display()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("Check {}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let error = publish_moves(&[
            (first.clone(), published.clone()),
            (second.clone(), collision.clone()),
        ])
        .unwrap_err();
        assert!(format!("{error:#}").contains("Save"));
        assert_eq!(fs::read(first).unwrap(), b"first");
        assert_eq!(fs::read(second).unwrap(), b"second");
        assert_eq!(fs::read(collision).unwrap(), b"concurrent output");
        assert!(!published.exists());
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
