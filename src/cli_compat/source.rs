use anyhow::{Context, Result, bail, ensure};
use cratezip::Selection;
use std::path::{Path, PathBuf};

pub(super) fn append_matches(
    source: &Path,
    recursive: bool,
    symlinks: bool,
    paths: &mut Vec<PathBuf>,
) -> Result<()> {
    let relative = source.parent().context("Missing source directory")?;
    let parent = if relative.as_os_str().is_empty() {
        Path::new(".")
    } else {
        relative
    };
    ensure!(
        !parent
            .to_str()
            .is_some_and(|text| text.contains(['*', '?'])),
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
    }
    .collect(relative, parent)
}

struct SourceSearch<'a> {
    selection: Selection,
    recursive: bool,
    symlinks: bool,
    paths: &'a mut Vec<PathBuf>,
    examined: usize,
}

impl SourceSearch<'_> {
    fn collect(&mut self, relative: &Path, parent: &Path) -> Result<()> {
        let mut directories = vec![(relative.to_owned(), 0)];
        while let Some((directory, depth)) = directories.pop() {
            self.visit(&directory, parent, depth, &mut directories)?;
        }
        Ok(())
    }

    fn visit(
        &mut self,
        directory: &Path,
        parent: &Path,
        depth: usize,
        directories: &mut Vec<(PathBuf, usize)>,
    ) -> Result<()> {
        let directory_path = if directory.as_os_str().is_empty() {
            parent
        } else {
            directory
        };
        let mut children = std::fs::read_dir(directory_path)
            .with_context(|| format!("Read {}", directory_path.display()))?
            .collect::<std::io::Result<Vec<_>>>()?;
        self.examined += children.len();
        ensure!(self.examined <= 262_144, "Source search limit exceeded");
        children.sort_unstable_by_key(|entry| entry.file_name());
        for child in children {
            self.visit_child(directory, depth, child, directories)?;
        }
        Ok(())
    }

    fn visit_child(
        &mut self,
        directory: &Path,
        depth: usize,
        child: std::fs::DirEntry,
        directories: &mut Vec<(PathBuf, usize)>,
    ) -> Result<()> {
        let name = child.file_name();
        let kind = child.file_type()?;
        let path = directory.join(&name);
        if self.matches(&name, &kind) {
            self.paths.push(path);
            ensure!(self.paths.len() <= 32_768, "Too many matching source paths");
            return Ok(());
        }
        if self.recursive && kind.is_dir() {
            ensure!(depth < 128, "Source directory depth limit exceeded");
            directories.push((path, depth + 1));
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
