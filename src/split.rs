use anyhow::{Context, Result, ensure};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

pub(crate) struct ArchiveSource {
    volumes: Vec<Volume>,
    position: u64,
    prefix: u64,
    bounded: bool,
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
            bounded: false,
            length,
            open: Some(OpenVolume {
                index: 0,
                reader: BufReader::with_capacity(128 * 1024, file),
                offset: 0,
            }),
        })
    }

    pub(crate) fn open(path: &Path) -> Result<Self> {
        Self::open_volumes(discover_volumes(path)?, false)
    }

    pub(crate) fn open_volumes(paths: Vec<PathBuf>, nonempty: bool) -> Result<Self> {
        let mut length: u64 = 0;
        let mut volumes = Vec::with_capacity(paths.len());
        for path in paths {
            let metadata =
                fs::metadata(&path).with_context(|| format!("Open {}", path.display()))?;
            ensure!(
                metadata.is_file(),
                "{} is not a regular file",
                path.display()
            );
            ensure!(
                !nonempty || metadata.len() > 0,
                "{} is an empty archive volume",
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
            bounded: false,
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

    pub(crate) fn volume_range(&self, index: usize) -> Option<std::ops::Range<u64>> {
        self.volumes
            .get(index)
            .map(|volume| volume.start..volume.end)
    }

    pub(crate) fn skip_prefix(mut self, bytes: u64) -> Result<Self> {
        ensure!(
            self.prefix == 0 && bytes < self.length,
            "Invalid archive payload offset"
        );
        self.prefix = bytes;
        self.position = 0;
        self.length -= bytes;
        Ok(self)
    }

    pub(crate) fn bounded_region(mut self, start: u64, len: u64) -> Result<Self> {
        ensure!(
            self.prefix == 0 && start <= self.length && len <= self.length - start,
            "Invalid archive region"
        );
        self.prefix = start;
        self.length = len;
        self.position = 0;
        self.bounded = true;
        Ok(self)
    }
}

fn discover_volumes(path: &Path) -> Result<Vec<PathBuf>> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    let Some((base, suffix)) = numbered_name(name) else {
        return Ok(vec![path.to_path_buf()]);
    };
    let mut paths = BTreeMap::new();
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
    Ok(paths.into_values().collect())
}

pub(crate) fn numbered_name(name: &str) -> Option<(&str, &str)> {
    let (base, suffix) = name.rsplit_once('.')?;
    if is_numbered_suffix(suffix) {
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
    if paths.len() == 1 {
        return Ok(paths.remove(0));
    }
    let family = ArchiveFamily::identify(first)?;
    ensure!(
        paths
            .iter()
            .all(|path| parent_dir(path) == parent_dir(first))
            && family.matches_parts(&paths),
        "{}",
        family.selection_error()
    );
    Ok(paths.remove(0))
}

#[cfg(any(feature = "desktop", test))]
enum ArchiveFamily<'a> {
    Wim((&'a str, [u8; 16], u16)),
    Rar(&'a str),
    Zip(&'a str),
    Numbered(&'a str),
}

#[cfg(any(feature = "desktop", test))]
impl<'a> ArchiveFamily<'a> {
    fn identify(path: &'a Path) -> Result<Self> {
        if let Some(identity) = super::wim_image::split_identity(path) {
            return Ok(Self::Wim(identity));
        }
        if let Some(stem) = rar_group(path) {
            return Ok(Self::Rar(stem));
        }
        if let Some((stem, _)) = zip_name(path) {
            return Ok(Self::Zip(stem));
        }
        let stem = path
            .file_name()
            .and_then(|name| numbered_name(name.to_str()?))
            .map(|(base, _)| base)
            .context("Choose one archive at a time, or several parts of the same archive")?;
        Ok(Self::Numbered(stem))
    }

    fn matches_parts(&self, paths: &[PathBuf]) -> bool {
        match self {
            Self::Wim(identity) => paths
                .iter()
                .skip(1)
                .all(|path| super::wim_image::split_identity(path) == Some(*identity)),
            Self::Rar(stem) => paths.iter().all(|path| rar_group(path) == Some(stem)),
            Self::Zip(stem) => paths
                .iter()
                .all(|path| zip_name(path).is_some_and(|(base, _)| base == *stem)),
            Self::Numbered(stem) => paths.iter().all(|path| {
                path.file_name()
                    .and_then(|name| numbered_name(name.to_str()?))
                    .is_some_and(|(other, suffix)| {
                        other == *stem && suffix.parse::<usize>().is_ok_and(|index| index > 0)
                    })
            }),
        }
    }

    fn selection_error(&self) -> &'static str {
        match self {
            Self::Wim(_) => "Choose SWM parts from one image set in one folder",
            Self::Rar(_) => "Choose RAR parts from one archive in one folder",
            Self::Zip(_) => "Choose ZIP disks from one archive in one folder",
            Self::Numbered(_) => "Choose parts of one archive from the same folder",
        }
    }
}

#[cfg(any(feature = "desktop", test))]
fn rar_group(path: &Path) -> Option<&str> {
    let (base, _, digits) = super::rar::part_name(path.file_name()?.to_str()?)?;
    (digits.parse::<usize>().ok()? > 0).then_some(base)
}

pub(super) fn zip_name(path: &Path) -> Option<(&str, Option<u16>)> {
    let (base, suffix) = path.file_name()?.to_str()?.rsplit_once('.')?;
    let selected = zip_disk_number(suffix);
    (suffix.eq_ignore_ascii_case("zip") || selected.is_some()).then_some((base, selected))
}

fn zip_disk_number(ext: &str) -> Option<u16> {
    let digits = ext.strip_prefix(['z', 'Z'])?;
    if !(2..=4).contains(&digits.len()) || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let value = digits.parse().ok()?;
    (value > 0).then_some(value)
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
        assert_eq!(
            choose(&["/tmp/a.part1.rar", "/tmp/a.part2.rar"]).unwrap(),
            PathBuf::from("/tmp/a.part1.rar")
        );
        assert_eq!(
            choose(&["/tmp/a.z01", "/tmp/a.zip"]).unwrap(),
            PathBuf::from("/tmp/a.z01")
        );
        for paths in [
            &[][..],
            &["/one/a.7z.001", "/two/a.7z.002"],
            &["/one/a.zip.001", "/one/b.zip.002"],
            &["a.zip", "a.zip.001"],
            &["a.7z.000", "a.7z.001"],
            &["/one/a.part1.rar", "/two/a.part2.rar"],
            &["a.z01", "b.zip"],
        ] {
            assert!(choose(paths).is_err(), "{paths:?}");
        }
    }

    #[test]
    fn reads_seeks_and_rejects_truncated_numbered_volume() {
        let root = tempfile::tempdir().unwrap();
        let first = root.path().join("archive.7z.001");
        let second = root.path().join("archive.7z.002");
        fs::write(&first, b"abc").unwrap();
        fs::write(&second, b"def").unwrap();
        let mut source = ArchiveSource::open(&second).unwrap();
        assert_eq!(source.volume_count(), 2);
        assert_eq!(source.length(), 6);
        source.seek(SeekFrom::End(-4)).unwrap();
        let mut bytes = [0; 4];
        source.read_exact(&mut bytes).unwrap();
        assert_eq!(&bytes, b"cdef");
        source.seek(SeekFrom::Current(-3)).unwrap();
        assert!(source.seek(SeekFrom::Start(0)).is_ok());
        let mut truncated = ArchiveSource::open(&second).unwrap();
        fs::write(&second, b"").unwrap();
        assert!(truncated.read_exact(&mut [0; 6]).is_err());
    }

    #[test]
    fn bounded_region_crosses_volumes_without_exposing_outside_bytes() {
        let root = tempfile::tempdir().unwrap();
        let first = root.path().join("archive.001");
        let second = root.path().join("archive.002");
        fs::write(&first, b"abc").unwrap();
        fs::write(&second, b"def").unwrap();
        let source = ArchiveSource::open(&first).unwrap();
        assert!(source.bounded_region(4, 3).is_err());
        let mut region = ArchiveSource::open(&first)
            .unwrap()
            .bounded_region(1, 4)
            .unwrap();
        let mut bytes = Vec::new();
        region.read_to_end(&mut bytes).unwrap();
        assert_eq!(&bytes, b"bcde");
        assert!(region.seek(SeekFrom::End(1)).is_err());
        assert_eq!(region.stream_position().unwrap(), 4);
        region.seek(SeekFrom::End(-2)).unwrap();
        let mut bytes = [0; 2];
        region.read_exact(&mut bytes).unwrap();
        assert_eq!(&bytes, b"de");
        assert_eq!(region.read(&mut bytes).unwrap(), 0);
    }
}
fn is_numbered_suffix(suffix: &str) -> bool {
    suffix.len() >= 3 && suffix.bytes().all(|byte| byte.is_ascii_digit())
}

fn volume_index(suffix: &str) -> Option<usize> {
    if is_numbered_suffix(suffix) {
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
        let remaining = (volume.end - physical_position).min(self.length - self.position);
        let limit = buf
            .len()
            .min(usize::try_from(remaining).unwrap_or(usize::MAX));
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
        .filter(|&position| !self.bounded || position <= self.length)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Invalid archive seek"))?;
        Ok(self.position)
    }
}
