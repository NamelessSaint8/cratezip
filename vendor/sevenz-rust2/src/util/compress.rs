//! 7z Compressor helper functions

use std::{
    fs::{DirEntry, File},
    io::{ErrorKind, Seek, Write},
    path::{Path, PathBuf},
};

use crate::{ArchiveEntry, ArchiveWriter, Error, writer::LazyFileReader};
#[cfg(feature = "aes256")]
use crate::{EncoderMethod, Password, encoder_options::AesEncoderOptions};

/// Compresses a source file or directory to a destination writer.
///
/// Symbolic links inside a source directory are followed. A link that creates a cycle is
/// an error and a link without a target is skipped.
///
/// # Arguments
/// * `src` - Path to the source file or directory to compress
/// * `dest` - Writer that implements `Write + Seek` to write the compressed archive to
pub fn compress<W: Write + Seek>(src: impl AsRef<Path>, dest: W) -> Result<W, Error> {
    compress_archive(src.as_ref(), ArchiveWriter::new(dest)?)
}

/// Compresses a source file or directory to a destination writer with password encryption.
///
/// Symbolic links inside a source directory are followed. A link that creates a cycle is
/// an error and a link without a target is skipped.
///
/// # Arguments
/// * `src` - Path to the source file or directory to compress
/// * `dest` - Writer that implements `Write + Seek` to write the compressed archive to
/// * `password` - Password to encrypt the archive with
#[cfg(feature = "aes256")]
pub fn compress_encrypted<W: Write + Seek>(
    src: impl AsRef<Path>,
    dest: W,
    password: Password,
) -> Result<W, Error> {
    let mut archive_writer = ArchiveWriter::new(dest)?;
    if !password.is_empty() {
        archive_writer.set_content_methods(vec![
            AesEncoderOptions::new(password).into(),
            EncoderMethod::LZMA2.into(),
        ]);
    }
    compress_archive(src.as_ref(), archive_writer)
}

/// Compresses a source file or directory to a destination file path.
///
/// This is a convenience function that handles file creation automatically.
///
/// Symbolic links inside a source directory are followed. A link that creates a cycle is
/// an error and a link without a target is skipped.
///
/// # Arguments
/// * `src` - Path to the source file or directory to compress
/// * `dest` - Path where the compressed archive will be created
pub fn compress_to_path(src: impl AsRef<Path>, dest: impl AsRef<Path>) -> Result<(), Error> {
    compress(src, create_archive_file(dest.as_ref())?)?;
    Ok(())
}

/// Compresses a source file or directory to a destination file path with password encryption.
///
/// This is a convenience function that handles file creation automatically.
///
/// Symbolic links inside a source directory are followed. A link that creates a cycle is
/// an error and a link without a target is skipped.
///
/// # Arguments
/// * `src` - Path to the source file or directory to compress
/// * `dest` - Path where the encrypted compressed archive will be created
/// * `password` - Password to encrypt the archive with
#[cfg(feature = "aes256")]
pub fn compress_to_path_encrypted(
    src: impl AsRef<Path>,
    dest: impl AsRef<Path>,
    password: Password,
) -> Result<(), Error> {
    compress_encrypted(src, create_archive_file(dest.as_ref())?, password)?;
    Ok(())
}

fn create_archive_file(dest: &Path) -> Result<File, Error> {
    if let Some(path) = dest.parent()
        && !path.exists()
    {
        std::fs::create_dir_all(path)
            .map_err(|e| Error::io_msg(e, format!("Create dir failed:{dest:?}")))?;
    }
    File::create(dest).map_err(|e| Error::file_open(e, dest.to_string_lossy().to_string()))
}

fn compress_archive<W: Write + Seek>(
    src: &Path,
    mut archive_writer: ArchiveWriter<W>,
) -> Result<W, Error> {
    let root = if src.is_dir() {
        src
    } else {
        src.parent().unwrap_or(src)
    };
    compress_path(src, root, &mut archive_writer)?;
    Ok(archive_writer.finish()?)
}

fn compress_path<W: Write + Seek>(
    src: &Path,
    root: &Path,
    archive_writer: &mut ArchiveWriter<W>,
) -> Result<(), Error> {
    if src.is_dir() {
        let canonical_src = std::fs::canonicalize(src)
            .map_err(|e| Error::file_open(e, src.to_string_lossy().to_string()))?;
        let mut traversal = DirectoryWalk {
            ancestors: Vec::new(),
            filter: &|_| true,
            read_dir_error: |e| Error::io_msg(e, "error read dir"),
            visit: |path: &Path, directory: bool| {
                if directory {
                    let entry = ArchiveEntry::from_path(path, entry_name(path, root)?);
                    archive_writer.push_archive_entry::<&[u8]>(entry, None)?;
                    Ok(())
                } else {
                    compress_file(path, root, archive_writer)
                }
            },
        };
        traversal.walk(src, &canonical_src)
    } else {
        compress_file(src, root, archive_writer)
    }
}

/// Follows directory entries without following a link back into the directory tree
/// already on the traversal stack.
struct DirectoryWalk<'a, E, F> {
    ancestors: Vec<PathBuf>,
    filter: &'a dyn Fn(&Path) -> bool,
    read_dir_error: fn(std::io::Error) -> E,
    visit: F,
}

impl<E: From<std::io::Error>, F: FnMut(&Path, bool) -> Result<(), E>> DirectoryWalk<'_, E, F> {
    fn walk(&mut self, dir: &Path, canonical_dir: &Path) -> Result<(), E> {
        for entry in dir.read_dir().map_err(self.read_dir_error)? {
            let entry = entry?;
            let path = entry.path();
            if !(self.filter)(&path) {
                continue;
            }
            match resolve_entry(&entry, canonical_dir, &self.ancestors)? {
                EntryKind::Directory(canonical_path) => {
                    (self.visit)(&path, true)?;
                    self.ancestors.push(canonical_dir.to_path_buf());
                    self.walk(&path, &canonical_path)?;
                    self.ancestors.pop();
                }
                EntryKind::File => (self.visit)(&path, false)?,
                EntryKind::Skip => {}
            }
        }
        Ok(())
    }
}

fn compress_file<W: Write + Seek>(
    path: &Path,
    root: &Path,
    archive_writer: &mut ArchiveWriter<W>,
) -> Result<(), Error> {
    let entry = ArchiveEntry::from_path(path, entry_name(path, root)?);
    let file =
        File::open(path).map_err(|e| Error::file_open(e, path.to_string_lossy().to_string()))?;
    archive_writer.push_archive_entry(entry, Some(file))?;
    Ok(())
}

fn entry_name(path: &Path, root: &Path) -> Result<String, Error> {
    Ok(path
        .strip_prefix(root)
        .map_err(|e| Error::other(e.to_string()))?
        .to_string_lossy()
        .to_string())
}

/// The kind of a directory entry after its symbolic links are resolved.
enum EntryKind {
    /// A directory with its canonical path.
    Directory(PathBuf),
    /// A regular file.
    File,
    /// A link without a target, a FIFO, a socket or a device file.
    Skip,
}

/// Resolves an entry of the directory with the canonical path `canonical_dir`.
///
/// A symbolic link is followed. A link to a directory that contains
/// `canonical_dir` or one of its `ancestors` creates a cycle and is an error.
fn resolve_entry(
    entry: &DirEntry,
    canonical_dir: &Path,
    ancestors: &[PathBuf],
) -> std::io::Result<EntryKind> {
    let file_type = entry.file_type()?;
    if !file_type.is_symlink() {
        return Ok(entry_kind(file_type, || {
            canonical_dir.join(entry.file_name())
        }));
    }

    let path = entry.path();
    let target = match std::fs::canonicalize(&path) {
        Ok(target) => target,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(EntryKind::Skip),
        Err(e) => {
            return Err(std::io::Error::new(
                e.kind(),
                format!("can't resolve symbolic link {path:?}: {e}"),
            ));
        }
    };
    let file_type = std::fs::metadata(&target)?.file_type();
    if file_type.is_dir() && creates_cycle(&target, canonical_dir, ancestors) {
        return Err(std::io::Error::new(
            ErrorKind::InvalidInput,
            format!("symbolic link {path:?} creates a cycle"),
        ));
    }
    Ok(entry_kind(file_type, || target))
}

fn creates_cycle(target: &Path, directory: &Path, ancestors: &[PathBuf]) -> bool {
    directory.starts_with(target)
        || ancestors
            .iter()
            .any(|ancestor| ancestor.starts_with(target))
}

fn entry_kind(file_type: std::fs::FileType, target: impl FnOnce() -> PathBuf) -> EntryKind {
    if file_type.is_dir() {
        EntryKind::Directory(target())
    } else if file_type.is_file() {
        EntryKind::File
    } else {
        EntryKind::Skip
    }
}

impl<W: Write + Seek> ArchiveWriter<W> {
    /// Adds a source path to the compression builder with a filter function using solid compression.
    ///
    /// The filter function allows selective inclusion of files based on their paths.
    /// Files are compressed using solid compression for better compression ratios.
    ///
    /// Symbolic links inside a source directory are followed. A link that creates a cycle is
    /// an error and a link without a target is skipped.
    ///
    /// # Arguments
    /// * `path` - Path to add to the compression
    /// * `filter` - Function that returns `true` for paths that should be included
    pub fn push_source_path(
        &mut self,
        path: impl AsRef<Path>,
        filter: impl Fn(&Path) -> bool,
    ) -> Result<&mut Self, Error> {
        encode_path(true, &path, self, filter)?;
        Ok(self)
    }

    /// Adds a source path to the compression builder with a filter function using non-solid compression.
    ///
    /// Non-solid compression allows individual file extraction without decompressing the entire archive,
    /// but typically results in larger archive sizes compared to solid compression.
    ///
    /// Symbolic links inside a source directory are followed. A link that creates a cycle is
    /// an error and a link without a target is skipped.
    ///
    /// # Arguments
    /// * `path` - Path to add to the compression
    /// * `filter` - Function that returns `true` for paths that should be included
    pub fn push_source_path_non_solid(
        &mut self,
        path: impl AsRef<Path>,
        filter: impl Fn(&Path) -> bool,
    ) -> Result<&mut Self, Error> {
        encode_path(false, &path, self, filter)?;
        Ok(self)
    }
}

fn collect_file_paths(
    src: impl AsRef<Path>,
    paths: &mut Vec<PathBuf>,
    filter: &dyn Fn(&Path) -> bool,
) -> std::io::Result<()> {
    let path = src.as_ref();
    if !filter(path) {
        return Ok(());
    }
    if path.is_dir() {
        let canonical_path = std::fs::canonicalize(path)?;
        let mut traversal = DirectoryWalk {
            ancestors: Vec::new(),
            filter,
            read_dir_error: |e| e,
            visit: |path: &Path, directory: bool| {
                if !directory {
                    paths.push(path.to_path_buf());
                }
                Ok(())
            },
        };
        traversal.walk(path, &canonical_path)
    } else {
        paths.push(path.to_path_buf());
        Ok(())
    }
}

const MAX_BLOCK_SIZE: u64 = 4 * 1024 * 1024 * 1024; // 4 GiB

fn encode_path<W: Write + Seek>(
    solid: bool,
    src: impl AsRef<Path>,
    zip: &mut ArchiveWriter<W>,
    filter: impl Fn(&Path) -> bool,
) -> Result<(), Error> {
    let mut paths = Vec::new();
    collect_file_paths(&src, &mut paths, &filter).map_err(|e| {
        Error::io_msg(
            e,
            format!("Failed to collect entries from path:{:?}", src.as_ref()),
        )
    })?;

    if solid {
        return encode_solid(&src, zip, paths);
    }
    for path in paths {
        push_file(zip, &path, extract_file_name(&src, &path)?)?;
    }
    Ok(())
}

fn push_file<W: Write + Seek>(
    zip: &mut ArchiveWriter<W>,
    path: &Path,
    name: String,
) -> Result<(), Error> {
    zip.push_archive_entry(ArchiveEntry::from_path(path, name), Some(File::open(path)?))?;
    Ok(())
}

fn encode_solid<W: Write + Seek>(
    src: &impl AsRef<Path>,
    zip: &mut ArchiveWriter<W>,
    paths: Vec<PathBuf>,
) -> Result<(), Error> {
    let mut entries = Vec::new();
    let mut files = Vec::new();
    let mut file_size = 0;
    for ele in paths.into_iter() {
        let size = ele.metadata()?.len();
        let name = extract_file_name(src, &ele)?;

        if size >= MAX_BLOCK_SIZE {
            push_file(zip, &ele, name)?;
            continue;
        }
        if file_size + size >= MAX_BLOCK_SIZE {
            zip.push_archive_entries(std::mem::take(&mut entries), std::mem::take(&mut files))?;
            file_size = 0;
        }
        file_size += size;
        entries.push(ArchiveEntry::from_path(ele.as_path(), name));
        files.push(LazyFileReader::new(ele).into());
    }
    if !entries.is_empty() {
        zip.push_archive_entries(entries, files)?;
    }

    Ok(())
}

fn extract_file_name(src: &impl AsRef<Path>, ele: &PathBuf) -> Result<String, Error> {
    if ele == src.as_ref() {
        // Single file case: use just the filename.
        Ok(ele
            .file_name()
            .ok_or_else(|| {
                Error::io_msg(
                    std::io::Error::new(std::io::ErrorKind::InvalidInput, "Invalid filename"),
                    format!("Failed to get filename from {ele:?}"),
                )
            })?
            .to_string_lossy()
            .to_string())
    } else {
        // Directory case: remove path.
        Ok(ele.strip_prefix(src).unwrap().to_string_lossy().to_string())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::{ArchiveReader, Password};
    use std::io::Cursor;
    use std::os::unix::fs::symlink;

    #[test]
    fn both_source_traversals_follow_links_and_reject_directory_cycles() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        std::fs::write(root.join("target"), b"payload").unwrap();
        symlink("target", root.join("alias")).unwrap();
        symlink("missing", root.join("broken")).unwrap();

        let archive = compress(root, Cursor::new(Vec::new())).unwrap();
        let mut reader = ArchiveReader::new(archive, Password::empty()).unwrap();
        assert_eq!(reader.read_file("alias").unwrap(), b"payload");
        assert!(reader.read_file("broken").is_err());

        let mut writer = ArchiveWriter::new(Cursor::new(Vec::new())).unwrap();
        writer.push_source_path(root, |_| true).unwrap();
        let mut reader = ArchiveReader::new(writer.finish().unwrap(), Password::empty()).unwrap();
        assert_eq!(reader.read_file("alias").unwrap(), b"payload");
        assert!(reader.read_file("broken").is_err());

        symlink(".", root.join("cycle")).unwrap();
        assert!(compress(root, Cursor::new(Vec::new())).is_err());
        let mut writer = ArchiveWriter::new(Cursor::new(Vec::new())).unwrap();
        assert!(writer.push_source_path(root, |_| true).is_err());
    }
}
