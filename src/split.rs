use anyhow::{Context, Result, ensure};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

pub(crate) struct ArchiveSource {
    volumes: Vec<Volume>,
    position: u64,
    prefix: u64,
    open: Option<OpenVolume>,
    length: u64,
}

struct Volume {
    path: PathBuf,
    start: u64,
    end: u64,
}

struct OpenVolume {
    index: usize,
    reader: BufReader<File>,
    offset: u64,
}

impl ArchiveSource {
    pub(crate) fn from_file(mut file: File, path: &Path) -> Result<Self> {
        let length = file.metadata()?.len();
        file.rewind()?;
        Ok(Self {
            volumes: vec![Volume {
                path: path.to_owned(),
                start: 0,
                end: length,
            }],
            position: 0,
            prefix: 0,
            length,
            open: Some(OpenVolume {
                index: 0,
                reader: BufReader::with_capacity(128 * 1024, file),
                offset: 0,
            }),
        })
    }

    pub(crate) fn open(path: &Path) -> Result<Self> {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        let mut paths = BTreeMap::new();
        if let Some((base, suffix)) = numbered_name(name) {
            let number = suffix
                .parse::<usize>()
                .context("Volume number is too large")?;
            ensure!(number > 0, "Numbered archive volumes start at 001");
            let prefix = format!("{base}.");
            let parent = parent_dir(path);
            for sibling in fs::read_dir(parent)? {
                let sibling = sibling?;
                let sibling_name = sibling.file_name();
                let Some(suffix) = sibling_name
                    .to_str()
                    .and_then(|name| name.strip_prefix(&prefix))
                else {
                    continue;
                };
                if let Some(index) = volume_index(suffix) {
                    ensure!(
                        paths.insert(index, sibling.path()).is_none(),
                        "Found multiple files for volume {index:03} of {base}"
                    );
                }
            }
            ensure!(
                paths
                    .get(&number)
                    .is_some_and(|volume| volume.file_name() == path.file_name()),
                "Selected volume is missing: {}",
                path.display()
            );
            for (offset, index) in paths.keys().copied().enumerate() {
                let expected = offset + 1;
                ensure!(index == expected, "Missing volume {expected:03} of {base}");
            }
        } else {
            paths.insert(1, path.to_path_buf());
        }

        let mut length: u64 = 0;
        let mut volumes = Vec::with_capacity(paths.len());
        for path in paths.into_values() {
            let metadata =
                fs::metadata(&path).with_context(|| format!("Open {}", path.display()))?;
            ensure!(
                metadata.is_file(),
                "{} is not a regular file",
                path.display()
            );
            let end = length
                .checked_add(metadata.len())
                .context("Archive is too large")?;
            volumes.push(Volume {
                path,
                start: length,
                end,
            });
            length = end;
        }
        Ok(Self {
            volumes,
            position: 0,
            prefix: 0,
            open: None,
            length,
        })
    }

    pub(crate) fn length(&self) -> u64 {
        self.length
    }

    pub(crate) fn volume_count(&self) -> usize {
        self.volumes.len()
    }

    pub(super) fn skip_prefix(mut self, bytes: u64) -> Result<Self> {
        ensure!(
            self.prefix == 0 && bytes < self.length,
            "Invalid archive payload offset"
        );
        self.prefix = bytes;
        self.position = 0;
        self.length -= bytes;
        Ok(self)
    }
}

pub(crate) fn numbered_name(name: &str) -> Option<(&str, &str)> {
    let (base, suffix) = name.rsplit_once('.')?;
    if suffix.len() >= 3 && suffix.bytes().all(|byte| byte.is_ascii_digit()) {
        Some((base, suffix))
    } else {
        None
    }
}

/// A file picker or desktop drop may hand us several pieces of one archive.
/// Keep exactly one representative; ArchiveSource discovers and checks the
/// complete set, including pieces the user didn't explicitly select.
#[cfg(any(feature = "desktop", test))]
pub(crate) fn one_archive_selection(mut paths: Vec<PathBuf>) -> Result<PathBuf> {
    paths.sort_unstable();
    paths.dedup();
    let first = paths
        .first()
        .context("Choose an archive or its numbered parts")?;
    if paths.len() > 1 {
        if let Some(identity) = super::wim_image::split_identity(first) {
            ensure!(
                paths
                    .iter()
                    .skip(1)
                    .all(|path| parent_dir(path) == parent_dir(first)
                        && super::wim_image::split_identity(path) == Some(identity)),
                "Choose SWM parts from one image set in one folder"
            );
            return Ok(paths.remove(0));
        }
        let rar_group = |path: &Path| {
            let (base, _, digits) = super::rar::part_name(path.file_name()?.to_str()?)?;
            (digits.parse::<usize>().ok()? > 0).then(|| base.to_owned())
        };
        if let Some(base) = rar_group(first) {
            ensure!(
                paths
                    .iter()
                    .all(|path| parent_dir(path) == parent_dir(first)
                        && rar_group(path).as_deref() == Some(&base)),
                "Choose RAR parts from one archive in one folder"
            );
            return Ok(paths.remove(0));
        }
        let zip_group = |path: &Path| {
            let (base, suffix) = path.file_name()?.to_str()?.rsplit_once('.')?;
            let lower = suffix.to_ascii_lowercase();
            let is_part = lower.strip_prefix('z').is_some_and(|digits| {
                (2..=4).contains(&digits.len())
                    && digits.bytes().all(|byte| byte.is_ascii_digit())
                    && digits.parse::<u16>().is_ok_and(|part| part > 0)
            });
            (lower == "zip" || is_part).then(|| base.to_owned())
        };
        if let Some(base) = zip_group(first) {
            ensure!(
                paths
                    .iter()
                    .all(|path| parent_dir(path) == parent_dir(first)
                        && zip_group(path).as_deref() == Some(&base)),
                "Choose ZIP disks from one archive in one folder"
            );
            return Ok(paths.remove(0));
        }
        let base = first
            .file_name()
            .and_then(|name| numbered_name(name.to_str()?))
            .map(|(base, _)| base)
            .context("Choose one archive at a time, or several parts of the same archive")?;
        ensure!(
            paths.iter().all(|path| {
                parent_dir(path) == parent_dir(first)
                    && path
                        .file_name()
                        .and_then(|name| numbered_name(name.to_str()?))
                        .is_some_and(|(other, suffix)| {
                            other == base && volume_index(suffix).is_some()
                        })
            }),
            "Choose parts of one archive from the same folder"
        );
    }
    Ok(paths.remove(0))
}

#[cfg(test)]
mod selection_tests {
    use super::*;

    #[test]
    fn one_archive_or_several_parts_of_the_same_set() {
        let choose =
            |paths: &[&str]| one_archive_selection(paths.iter().map(PathBuf::from).collect());
        assert_eq!(
            choose(&["/tmp/a.7z.003"]).unwrap(),
            PathBuf::from("/tmp/a.7z.003")
        );
        assert_eq!(
            choose(&["/tmp/a.7z.003", "/tmp/a.7z.002", "/tmp/a.7z.002"]).unwrap(),
            PathBuf::from("/tmp/a.7z.002")
        );
        for paths in [
            &[][..],
            &["/one/a.7z.001", "/two/a.7z.002"],
            &["/one/a.zip.001", "/one/b.zip.002"],
            &["a.zip", "a.zip.001"],
            &["a.7z.000", "a.7z.001"],
        ] {
            assert!(choose(paths).is_err(), "{paths:?}");
        }
    }
}
fn volume_index(suffix: &str) -> Option<usize> {
    if suffix.len() >= 3 && suffix.bytes().all(|byte| byte.is_ascii_digit()) {
        suffix.parse::<usize>().ok().filter(|index| *index > 0)
    } else {
        None
    }
}

pub(crate) fn archive_base(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let base = numbered_name(&name).map_or(name.as_ref(), |(base, _)| base);
    base.to_owned()
}

pub(crate) fn archive_stem(path: &Path) -> String {
    if let Some((stem, _, _)) = super::wim_image::split_identity(path) {
        return stem.to_owned();
    }
    let base = archive_base(path);
    if let Some((stem, _, _)) = super::rar::part_name(&base) {
        return stem.to_owned();
    }
    let lower = base.to_ascii_lowercase();
    let compound = [".tar.gz", ".tar.bz2", ".tar.xz", ".tar.lz", ".tar.zst"];
    let stem = compound
        .iter()
        .find_map(|suffix| {
            lower
                .ends_with(suffix)
                .then(|| &base[..base.len() - suffix.len()])
        })
        .or_else(|| Path::new(&base).file_stem().and_then(|part| part.to_str()));
    stem.filter(|stem| !stem.is_empty() && *stem != "." && *stem != "..")
        .unwrap_or("archive")
        .to_owned()
}

pub(crate) fn parent_dir(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

impl Read for ArchiveSource {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || self.position >= self.length {
            return Ok(0);
        }
        let physical_position = self.prefix + self.position;
        let index = self
            .volumes
            .partition_point(|volume| volume.end <= physical_position);
        let volume = &self.volumes[index];
        if self.open.as_ref().map(|open| open.index) != Some(index) {
            self.open = Some(OpenVolume {
                index,
                reader: BufReader::with_capacity(128 * 1024, File::open(&volume.path)?),
                offset: 0,
            });
        }
        let open = self.open.as_mut().expect("the volume is open");
        let offset = physical_position - volume.start;
        if open.offset != offset {
            open.reader.seek(SeekFrom::Start(offset))?;
            open.offset = offset;
        }
        let limit = buf.len().min(
            (volume.end - physical_position)
                .try_into()
                .unwrap_or(usize::MAX),
        );
        let count = open.reader.read(&mut buf[..limit])?;
        if count == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Archive volume changed while reading",
            ));
        }
        open.offset += count as u64;
        self.position += count as u64;
        Ok(count)
    }
}

impl Seek for ArchiveSource {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        self.position = match from {
            SeekFrom::Start(position) => Some(position),
            SeekFrom::End(offset) => self.length.checked_add_signed(offset),
            SeekFrom::Current(offset) => self.position.checked_add_signed(offset),
        }
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Invalid archive seek"))?;
        Ok(self.position)
    }
}
