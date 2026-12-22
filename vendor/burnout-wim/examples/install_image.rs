use burnout_core::{Entry, FileSource, Result, TreePath};

/// Find the install image using the calling example's supported filenames.
pub(super) fn install_path(source: &impl FileSource, names: &[&str]) -> Result<Option<TreePath>> {
    Ok(source.entries()?.into_iter().find_map(|entry| match entry {
        Entry::File(path, _)
            if names
                .iter()
                .any(|name| path.as_str().eq_ignore_ascii_case(name)) =>
        {
            Some(path)
        }
        _ => None,
    }))
}
