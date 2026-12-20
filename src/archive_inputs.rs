use crate::{archive_paths::validate_layout, safe_path, selection};
use anyhow::{Context, Result, ensure};
use std::collections::HashSet;
use std::fs;
use std::io::{self, BufReader, Write};
use std::path::{Path, PathBuf};

pub(crate) struct InputEntry {
    pub(crate) path: PathBuf,
    pub(crate) name: String,
    pub(crate) directory: bool,
    pub(crate) symlink: bool,
    pub(crate) size: u64,
    pub(crate) modified: Option<std::time::SystemTime>,
}

impl InputEntry {
    pub(crate) fn copy_to(&self, output: &mut impl Write) -> Result<()> {
        let bytes = io::copy(&mut BufReader::new(fs::File::open(&self.path)?), output)?;
        ensure!(
            bytes == self.size,
            "Source file changed during compression: {}",
            self.path.display()
        );
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(crate) enum InputPaths<'a> {
    Basenames(&'a [PathBuf]),
    Relative(&'a [PathBuf]),
}

impl InputPaths<'_> {
    pub(crate) fn entries(self, symlinks: bool) -> Result<Vec<InputEntry>> {
        let (paths, relative) = match self {
            Self::Basenames(paths) => (paths, false),
            Self::Relative(paths) => (paths, true),
        };
        ensure!(!paths.is_empty(), "Choose at least one file or folder");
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
            let name = if relative
                && path
                    .components()
                    .all(|part| matches!(part, std::path::Component::Normal(_)))
            {
                ensure!(
                    path.to_str().is_some(),
                    "Archive names must be valid Unicode"
                );
                selection::slash_path(path)
            } else {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .context("Archive names must be valid Unicode")?
                    .to_owned()
            };
            ensure!(
                roots.insert(name.clone()),
                "Multiple sources have the same name: {name}"
            );
            collect_input(path, name, &mut entries, symlinks)?;
        }
        if relative {
            validate_layout(
                entries
                    .iter()
                    .map(|item| (item.name.as_str(), item.directory)),
            )?;
        }
        Ok(entries)
    }
}

fn collect_input(
    path: &Path,
    name: String,
    entries: &mut Vec<InputEntry>,
    allow_symlinks: bool,
) -> Result<()> {
    ensure!(
        !name.contains('\\'),
        "Source name contains a backslash: {name:?}"
    );
    safe_path(&name)?;
    let metadata = path
        .symlink_metadata()
        .with_context(|| format!("Read {}", path.display()))?;
    let symlink = metadata.is_symlink();
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        ensure!(
            metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0 || symlink,
            "Cannot traverse a reparse point while archiving: {}",
            path.display()
        );
    }
    ensure!(
        if symlink {
            allow_symlinks
        } else {
            metadata.is_dir() || metadata.is_file()
        },
        "Cannot archive links or special files: {}",
        path.display()
    );
    let directory = metadata.is_dir() && !symlink;
    entries.push(InputEntry {
        path: path.to_owned(),
        name: name.clone(),
        directory,
        symlink,
        size: metadata.len(),
        modified: metadata.modified().ok(),
    });
    if directory {
        let mut children = fs::read_dir(path)?.collect::<io::Result<Vec<_>>>()?;
        children.sort_unstable_by_key(|child| child.file_name());
        for child in children {
            let child_name = child.file_name();
            let child_name = child_name
                .to_str()
                .context("Archive names must be valid Unicode")?;
            collect_input(
                &child.path(),
                format!("{name}/{child_name}"),
                entries,
                allow_symlinks,
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copying_input_rejects_changes_to_the_collected_size() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        fs::write(&source, b"abc").unwrap();
        let entries = InputPaths::Basenames(std::slice::from_ref(&source))
            .entries(false)
            .unwrap();
        let mut output = Vec::new();
        entries[0].copy_to(&mut output).unwrap();
        assert_eq!(output, b"abc");
        for bytes in [b"ab".as_slice(), b"abcd".as_slice()] {
            fs::write(&source, bytes).unwrap();
            assert!(entries[0].copy_to(&mut io::sink()).is_err());
        }
    }
}
