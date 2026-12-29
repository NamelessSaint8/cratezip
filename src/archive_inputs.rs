use crate::{
    archive_paths::validate_layout,
    creation_progress::{CreationProgress, CreationReader},
    validate_path,
};
use anyhow::{Context, Result, ensure};
use std::collections::HashSet;
use std::fs;
use std::io::{self, BufReader, Write};
use std::path::PathBuf;

pub(crate) struct InputEntry {
    pub(crate) path: PathBuf,
    pub(crate) name: String,
    pub(crate) directory: bool,
    pub(crate) symlink: bool,
    pub(crate) size: u64,
    pub(crate) modified: Option<std::time::SystemTime>,
}

#[derive(Clone, Copy)]
pub(crate) struct ArchiveSources<'a> {
    pub(crate) entries: &'a [InputEntry],
    pub(crate) progress: Option<&'a CreationProgress>,
}

impl InputEntry {
    pub(crate) fn reader<'a>(
        &self,
        capacity: usize,
        progress: Option<&'a CreationProgress>,
    ) -> io::Result<CreationReader<'a, BufReader<fs::File>>> {
        let file = BufReader::with_capacity(capacity, fs::File::open(&self.path)?);
        Ok(CreationReader(file, progress))
    }

    pub(crate) fn copy_to(
        &self,
        output: &mut impl Write,
        progress: Option<&CreationProgress>,
    ) -> Result<()> {
        let bytes = io::copy(&mut self.reader(8 * 1024, progress)?, output)?;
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
            let path = if path.file_name().is_none() {
                path.canonicalize().context("Resolve source folder")?
            } else {
                path.clone()
            };
            let name = if relative
                && path
                    .components()
                    .all(|part| matches!(part, std::path::Component::Normal(_)))
            {
                path.iter()
                    .map(|part| part.to_str())
                    .collect::<Option<Vec<_>>>()
                    .context("Archive names must be valid Unicode")?
                    .join("/")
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
    mut path: PathBuf,
    name: String,
    entries: &mut Vec<InputEntry>,
    allow_symlinks: bool,
) -> Result<()> {
    ensure!(
        !name.contains('\\'),
        "Source name contains a backslash: {name:?}"
    );
    validate_path(&name)?;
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
    let directory = metadata.is_dir();
    // Avoid retaining spare join capacity for every archived member.
    path.shrink_to_fit();
    let index = entries.len();
    entries.push(InputEntry {
        path,
        name,
        directory,
        symlink,
        size: metadata.len(),
        modified: metadata.modified().ok(),
    });
    if directory {
        let mut children = fs::read_dir(&entries[index].path)?
            .map(|child| child.map(|child| child.file_name()))
            .collect::<io::Result<Vec<_>>>()?;
        children.sort_unstable();
        for child_name in children {
            let child_name = child_name
                .to_str()
                .context("Archive names must be valid Unicode")?;
            let member = [entries[index].name.as_str(), child_name].join("/");
            let child = entries[index].path.join(child_name);
            collect_input(child, member, entries, allow_symlinks)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
