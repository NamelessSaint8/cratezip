use anyhow::{Context, Result, bail, ensure};
use cratezip::Selection;
use std::path::{Path, PathBuf};

pub(super) fn append_path(paths: &mut Vec<PathBuf>, path: PathBuf) -> Result<()> {
    ensure!(paths.len() < 32_768, "Too many matching source paths");
    paths.push(path);
    Ok(())
}

pub(super) fn has_wildcards(path: &Path) -> bool {
    path.to_str().is_some_and(|text| text.contains(['*', '?']))
}

pub(super) fn append_matches(
    source: &Path,
    recursive: bool,
    symlinks: bool,
    paths: &mut Vec<PathBuf>,
) -> Result<()> {
    let relative = source.parent().context("Missing source directory")?;
    ensure!(
        !has_wildcards(relative),
        "Use wildcards in the last source path component"
    );
    let pattern = source
        .file_name()
        .and_then(|leaf| leaf.to_str())
        .context("Invalid source pattern")?;
    let mut selection = Selection::default();
    selection.add("--include", pattern)?;
    SourceSearch {
        selection,
        recursive,
        symlinks,
        paths,
        examined: 0,
        directories: vec![(relative.to_owned(), 0)],
    }
    .collect()
}

struct SourceSearch<'a> {
    selection: Selection,
    recursive: bool,
    symlinks: bool,
    paths: &'a mut Vec<PathBuf>,
    examined: usize,
    directories: Vec<(PathBuf, usize)>,
}

impl SourceSearch<'_> {
    fn collect(&mut self) -> Result<()> {
        while let Some((directory, depth)) = self.directories.pop() {
            self.visit(&directory, depth)?;
        }
        Ok(())
    }

    fn visit(&mut self, directory: &Path, depth: usize) -> Result<()> {
        let directory_path = if directory.as_os_str().is_empty() {
            Path::new(".")
        } else {
            directory
        };
        let mut children = std::fs::read_dir(directory_path)
            .with_context(|| format!("Read {}", directory_path.display()))?
            .take(262_144 - self.examined + 1)
            .collect::<std::io::Result<Vec<_>>>()?;
        self.examined += children.len();
        ensure!(self.examined <= 262_144, "Source search limit exceeded");
        children.sort_by_cached_key(|entry| entry.file_name());
        for child in children {
            self.visit_child(directory, depth, child)?;
        }
        Ok(())
    }

    fn visit_child(
        &mut self,
        directory: &Path,
        depth: usize,
        child: std::fs::DirEntry,
    ) -> Result<()> {
        let name = child.file_name();
        let kind = child.file_type()?;
        if self.matches(&name, &kind) {
            return append_path(self.paths, directory.join(name));
        }
        if self.recursive && kind.is_dir() {
            ensure!(depth < 128, "Source directory depth limit exceeded");
            self.directories.push((directory.join(name), depth + 1));
        }
        Ok(())
    }

    fn matches(&self, name: &std::ffi::OsStr, kind: &std::fs::FileType) -> bool {
        self.selection.matches(Path::new(name))
            && (kind.is_file() || kind.is_dir() || (self.symlinks && kind.is_symlink()))
    }
}

pub(super) fn volume_size(input: &str) -> Result<u64> {
    let input = input.to_ascii_lowercase();
    let digits = input.trim_end_matches(['b', 'k', 'm', 'g']);
    let multiple = match &input[digits.len()..] {
        "b" | "" => 1,
        "k" => 1 << 10,
        "m" => 1 << 20,
        "g" => 1 << 30,
        _ => bail!("Choose a volume size with a b, k, m or g suffix"),
    };
    digits
        .parse::<u64>()?
        .checked_mul(multiple)
        .context("Volume size is too large")
}

#[cfg(test)]
mod tests;
