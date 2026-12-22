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
    let Some((base, suffix)) = path
        .file_name()
        .and_then(|name| numbered_name(name.to_str()?))
    else {
        return Ok(vec![path.to_path_buf()]);
    };
    let number = suffix
        .parse::<usize>()
        .context("Volume number is too large")?;
    ensure!(number > 0, "Numbered archive volumes start at 001");
    let volumes = SiblingVolumes::find(
        path,
        base,
        |suffix| volume_index(suffix).map(Some),
        |index| format!("Found multiple files for volume {index:03} of {base}"),
    )?;
    ensure!(
        volumes.includes(number, path),
        "Selected volume is missing: {}",
        path.display()
    );
    for (offset, index) in volumes.parts.keys().copied().enumerate() {
        let expected = offset + 1;
        ensure!(index == expected, "Missing volume {expected:03} of {base}");
    }
    Ok(volumes.parts.into_values().collect())
}

pub(super) struct SiblingVolumes<N> {
    pub(super) parts: BTreeMap<N, PathBuf>,
    pub(super) finals: Vec<PathBuf>,
}

impl<N: Copy + Ord> SiblingVolumes<N> {
    // Only ZIP has an unnumbered final disk; the outer Option rejects unrelated names.
    pub(super) fn find(
        path: &Path,
        base: &str,
        parse_suffix: impl Fn(&str) -> Option<Option<N>>,
        duplicate: impl Fn(N) -> String,
    ) -> Result<Self> {
        let mut parts = BTreeMap::new();
        let mut finals = Vec::new();
        let prefix = format!("{base}.");
        for sibling in fs::read_dir(parent_dir(path))? {
            let sibling = sibling?;
            let name = sibling.file_name();
            let Some(suffix) = name.to_str().and_then(|name| name.strip_prefix(&prefix)) else {
                continue;
            };
            match parse_suffix(suffix) {
                Some(Some(index)) => ensure!(
                    parts.insert(index, sibling.path()).is_none(),
                    "{}",
                    duplicate(index)
                ),
                Some(None) => finals.push(sibling.path()),
                None => {}
            }
        }
        Ok(Self { parts, finals })
    }

    pub(super) fn includes(&self, number: N, selected: &Path) -> bool {
        self.parts
            .get(&number)
            .is_some_and(|path| path.file_name() == selected.file_name())
    }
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
    let family = ArchiveFamily::identify(first, true)
        .context("Choose one archive at a time, or several parts of the same archive")?;
    let inspect_wim = matches!(family, ArchiveFamily::Wim(_));
    ensure!(
        !matches!(family, ArchiveFamily::Numbered(None))
            && paths
                .iter()
                .all(|path| parent_dir(path) == parent_dir(first))
            && paths
                .iter()
                .skip(1)
                .all(|path| ArchiveFamily::identify(path, inspect_wim) == Some(family)),
        "{}",
        family.selection_error()
    );
    Ok(paths.remove(0))
}

#[cfg(any(feature = "desktop", test))]
#[derive(Clone, Copy, PartialEq, Eq)]
enum ArchiveFamily<'a> {
    Wim((&'a str, [u8; 16], u16)),
    Rar(&'a str),
    Zip(&'a str),
    Numbered(Option<&'a str>),
}

#[cfg(any(feature = "desktop", test))]
impl<'a> ArchiveFamily<'a> {
    fn identify(path: &'a Path, inspect_wim: bool) -> Option<Self> {
        let (stem, suffix) = path.file_name()?.to_str()?.rsplit_once('.')?;
        if is_numbered_suffix(suffix) {
            // Keep invalid numbered parts distinct from an unrecognized name.
            return Some(Self::Numbered(positive_index(suffix).map(|_| stem)));
        }
        if inspect_wim && suffix.eq_ignore_ascii_case("swm") {
            return super::wim_image::split_identity(path).map(Self::Wim);
        }
        if suffix.eq_ignore_ascii_case("rar") {
            let (base, _, digits) = rar_part_stem(stem)?;
            return positive_index(digits).map(|_| Self::Rar(base));
        }
        zip_suffix(suffix).map(|_| Self::Zip(stem))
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

pub(super) fn rar_part_name(name: &str) -> Option<(&str, &str, &str)> {
    let (stem, suffix) = name.rsplit_once('.')?;
    if suffix.eq_ignore_ascii_case("rar") {
        rar_part_stem(stem)
    } else {
        None
    }
}

fn rar_part_stem(stem: &str) -> Option<(&str, &str, &str)> {
    let prefix = stem.trim_end_matches(|ch: char| ch.is_ascii_digit());
    let digits = &stem[prefix.len()..];
    let (base, tag) = prefix.split_at_checked(prefix.len().checked_sub(5)?)?;
    (tag.eq_ignore_ascii_case(".part") && (1..=8).contains(&digits.len()))
        .then_some((base, tag, digits))
}

pub(super) fn zip_name(path: &Path) -> Option<(&str, Option<u16>)> {
    let (base, suffix) = path.file_name()?.to_str()?.rsplit_once('.')?;
    Some((base, zip_suffix(suffix)?))
}

pub(super) fn zip_suffix(suffix: &str) -> Option<Option<u16>> {
    let selected = zip_disk_number(suffix);
    (suffix.eq_ignore_ascii_case("zip") || selected.is_some()).then_some(selected)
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
    fn multipart_names_preserve_selection_errors_and_rar_suffixes() {
        let choose =
            |paths: &[&str]| one_archive_selection(paths.iter().map(PathBuf::from).collect());
        let generic = "Choose one archive at a time, or several parts of the same archive";
        let numbered = "Choose parts of one archive from the same folder";
        let rar = "Choose RAR parts from one archive in one folder";
        let zip = "Choose ZIP disks from one archive in one folder";
        for (paths, expected) in [
            (["a.000", "a.001"], numbered),
            (["a.001", "a.99999999999999999999999999"], numbered),
            (["a.000.part0.rar", "a.000.part1.rar"], generic),
            (["a.part1.rar", "b.part2.rar"], rar),
            (["a.part1.rar", "a.part999999999.rar"], rar),
            (["a.z00", "a.zip"], generic),
            (["a.z001", "b.ZIP"], zip),
            (["a.001", "a.swm"], numbered),
        ] {
            assert_eq!(
                choose(&paths).unwrap_err().to_string(),
                expected,
                "{paths:?}"
            );
        }
        for paths in [
            ["目录.Part00000001.RAR", "目录.pART00000002.rar"],
            ["a.z0001", "a.ZIP"],
            ["a.0001", "a.002"],
        ] {
            assert!(choose(&paths).is_ok(), "{paths:?}");
        }
        for (name, parsed) in [
            ("目录.Part01.RAR", Some(("目录", ".Part", "01"))),
            ("a.part0.part000.rar", Some(("a.part0", ".part", "000"))),
            (".part1.rar", Some(("", ".part", "1"))),
            ("a.part123456789.rar", None),
            ("a.part١.rar", None),
            ("a.paré1.rar", None),
            ("a.part1.rar.001", None),
            ("a.part1.rar/", None),
        ] {
            assert_eq!(rar_part_name(name), parsed, "{name:?}");
        }
    }

    #[test]
    fn numbered_discovery_rejects_duplicates_missing_selected_and_invalid_ordinals() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let first = root.join("archive.001");
        fs::write(&first, b"abc").unwrap();
        fs::write(root.join("archive.000"), b"ignored").unwrap();
        fs::write(root.join("archive.99999999999999999999999999"), b"ignored").unwrap();
        fs::write(root.join("archive.decoy.002"), b"ignored").unwrap();
        assert_eq!(ArchiveSource::open(&first).unwrap().volume_count(), 1);
        for (name, diagnostic) in [
            ("archive.000", "Numbered archive volumes start at 001"),
            (
                "archive.99999999999999999999999999",
                "Volume number is too large",
            ),
            ("archive.0001", "Selected volume is missing:"),
        ] {
            assert!(
                ArchiveSource::open(&root.join(name))
                    .err()
                    .unwrap()
                    .to_string()
                    .contains(diagnostic)
            );
        }
        fs::write(root.join("archive.003"), b"gap").unwrap();
        assert_eq!(
            ArchiveSource::open(&first).err().unwrap().to_string(),
            "Missing volume 002 of archive"
        );
        fs::write(root.join("archive.0001"), b"duplicate").unwrap();
        assert_eq!(
            ArchiveSource::open(&first).err().unwrap().to_string(),
            "Found multiple files for volume 001 of archive"
        );
    }

    #[test]
    fn swm_picker_requires_matching_admitted_headers() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let first = root.join("split.SWM");
        let second = root.join("split2.SWM");
        let mut bytes = include_bytes!("../tests/fixtures/wim/two-images.wim").to_vec();
        bytes[0x2a..0x2c].copy_from_slice(&2u16.to_le_bytes());
        fs::write(&first, &bytes).unwrap();
        bytes[0x28..0x2a].copy_from_slice(&2u16.to_le_bytes());
        fs::write(&second, &bytes).unwrap();
        let choose = || one_archive_selection(vec![second.clone(), first.clone()]);
        assert_eq!(choose().unwrap(), first);
        bytes[0x18] ^= 1;
        fs::write(&second, &bytes).unwrap();
        assert_eq!(
            choose().unwrap_err().to_string(),
            "Choose SWM parts from one image set in one folder"
        );
        bytes[0x18] ^= 1;
        bytes[0x50..0x58].copy_from_slice(&u64::MAX.to_le_bytes());
        fs::write(&second, &bytes).unwrap();
        assert!(choose().is_err());
        // A short or nonregular part is never admitted as an image member.
        fs::write(&second, &bytes[..burnout_wim::HEADER_BYTES - 1]).unwrap();
        assert!(choose().is_err());
        fs::remove_file(&second).unwrap();
        fs::create_dir(&second).unwrap();
        assert!(choose().is_err());
    }

    #[cfg(unix)]
    #[test]
    fn non_unicode_numbered_names_remain_single_files() {
        use std::os::unix::ffi::OsStrExt;
        let temp = tempfile::tempdir().unwrap();
        let path = |name: &[u8]| temp.path().join(std::ffi::OsStr::from_bytes(name));
        let first = path(b"\xff.001");
        let second = path(b"\xff.002");
        // APFS rejects non-Unicode filenames, but the picker also handles them lexically.
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            fs::write(&first, b"first").unwrap();
            fs::write(&second, b"second").unwrap();
            assert_eq!(ArchiveSource::open(&first).unwrap().volume_count(), 1);
        }
        assert!(one_archive_selection(vec![first, second]).is_err());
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
        positive_index(suffix)
    } else {
        None
    }
}

fn positive_index(digits: &str) -> Option<usize> {
    digits.parse::<usize>().ok().filter(|index| *index > 0)
}

pub(crate) fn archive_base(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let base = numbered_name(&name).map_or(name.as_ref(), |(base, _)| base);
    base.to_owned()
}

pub(super) fn has_suffix(name: &str, suffix: &str) -> bool {
    name.as_bytes()[name.len().saturating_sub(suffix.len())..]
        .eq_ignore_ascii_case(suffix.as_bytes())
}

pub(crate) fn archive_stem(path: &Path) -> String {
    if let Some((stem, _, _)) = super::wim_image::split_identity(path) {
        return stem.to_owned();
    }
    let base = archive_base(path);
    if let Some((stem, _, _)) = rar_part_name(&base) {
        return stem.to_owned();
    }
    let compound = [".tar.gz", ".tar.bz2", ".tar.xz", ".tar.lz", ".tar.zst"];
    let stem = compound
        .iter()
        .find_map(|suffix| has_suffix(&base, suffix).then(|| &base[..base.len() - suffix.len()]))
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
