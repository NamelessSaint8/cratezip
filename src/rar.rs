use super::{ArchiveInfo, ArchiveSource, Entry, EntryKind, Format};
use anyhow::{Context, Result, bail, ensure};
use rars::{Archive, ArchiveReadOptions, ArchiveReader};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub(crate) struct RarArchive {
    path: PathBuf,
    split_volumes: usize,
}

struct RarSet {
    volumes: Vec<Archive>,
    volume_count: usize,
    packed_size: u64,
}

fn options(password: Option<&[u8]>) -> ArchiveReadOptions<'_> {
    password
        .map_or_else(ArchiveReadOptions::new, ArchiveReadOptions::with_password)
        .with_max_header_count(200_000)
        .with_max_header_bytes(64 << 20)
        .with_max_rar50_dictionary_bytes(128 << 20)
        .with_max_rar50_buffered_member_bytes(16 << 20)
        .with_max_reader_workspace_bytes(256 << 20)
        .with_max_member_output_bytes(128 << 30)
        .with_max_total_output_bytes(256 << 30)
}

impl RarArchive {
    pub(crate) fn new(path: &Path, split_volumes: usize) -> Self {
        Self {
            path: path.to_owned(),
            split_volumes,
        }
    }

    fn read(&self, password: Option<&[u8]>) -> Result<RarSet> {
        let policy = options(password);
        let first_path = first_volume_path(&self.path)?;
        let source = ArchiveSource::open(&first_path)?;
        let packed_size = source.length();
        let first = ArchiveReader::read_reader_with_options(source, policy)
            .context("Read RAR archive headers")?;
        validate_volume(&first)?;
        ensure!(
            first.is_first_volume() != Some(false),
            "Start with the first RAR volume"
        );
        let native = first.is_volume();
        ensure!(
            !native || self.split_volumes == 1,
            "RAR volume sets cannot also be wrapped in numbered byte splits"
        );
        let mut set = RarSet {
            volumes: vec![first],
            volume_count: self.split_volumes,
            packed_size,
        };
        if native {
            set.read_volumes(&first_path, policy)?;
            set.volume_count = set.volumes.len();
        }
        Ok(set)
    }

    pub(crate) fn inspect(&self, password: Option<&[u8]>) -> Result<ArchiveInfo> {
        let (entries, encrypted, volumes, packed_size) = match self.read(password) {
            Ok(set) => {
                let (entries, encrypted) = set.entries()?;
                (entries, encrypted, set.volume_count, set.packed_size)
            }
            Err(err)
                if password.is_none()
                    && err
                        .downcast_ref::<rars::Error>()
                        .is_some_and(|cause| cause.kind() == rars::ErrorKind::PasswordRequired) =>
            {
                let source = ArchiveSource::open(&self.path)?;
                (Vec::new(), true, self.split_volumes, source.length())
            }
            Err(err) => return Err(err),
        };
        Ok(ArchiveInfo {
            format: Format::Rar,
            volumes,
            packed_size,
            entries,
            password_protected: encrypted,
            apple_volumes: Vec::new(),
        })
    }

    pub(crate) fn test(&self, password: Option<&[u8]>) -> Result<usize> {
        let set = self.read(password)?;
        let mut count = 0;
        let count_entry = |_: &rars::ExtractedEntryMeta| {
            count += 1;
            Ok(())
        };
        if set.volumes[0].is_volume() {
            rars::test_volumes_with_options_and_callback(
                &set.volumes,
                options(password),
                count_entry,
            )?;
        } else {
            set.volumes[0].test_with_options_and_callback(options(password), count_entry)?;
        }
        Ok(count)
    }

    pub(crate) fn extract(
        &self,
        password: Option<&[u8]>,
        mut open: impl FnMut(&Entry) -> Result<Box<dyn Write>>,
    ) -> Result<usize> {
        let set = self.read(password)?;
        let (entries, _) = set.entries()?;
        ensure!(
            entries.iter().all(|entry| entry.kind != EntryKind::Special),
            "Cannot extract RAR redirects, links, or special files"
        );
        let mut by_name = HashMap::new();
        for entry in &entries {
            ensure!(
                by_name.insert(entry.name.as_bytes(), entry).is_none(),
                "Duplicate RAR entry"
            );
        }
        let mut outer_error = None;
        let mut visited = HashSet::new();
        let writer = |meta: &rars::ExtractedEntryMeta| -> rars::Result<Box<dyn Write>> {
            let result = (|| -> Result<Box<dyn Write>> {
                let entry = by_name
                    .get(meta.name_bytes())
                    .context("RAR produced an unlisted entry")?;
                ensure!(
                    visited.insert(entry.name.as_str()),
                    "RAR produced a duplicate entry"
                );
                ensure!(
                    meta.is_directory == (entry.kind == EntryKind::Directory),
                    "RAR entry type changed"
                );
                open(entry)
            })();
            match result {
                Ok(writer) => Ok(writer),
                Err(error) => {
                    outer_error = Some(error);
                    Err(rars::Error::WriterFailure("Cannot stage RAR entry"))
                }
            }
        };
        let result = if set.volumes[0].is_volume() {
            rars::extract_volumes_to_with_options(&set.volumes, options(password), writer)
        } else {
            set.volumes[0].extract_to_with_options(options(password), writer)
        };
        if let Some(error) = outer_error {
            return Err(error);
        }
        result?;
        ensure!(
            visited.len() == entries.len(),
            "RAR decoder did not visit all listed entries"
        );
        Ok(visited.len())
    }
}

impl RarSet {
    fn read_volumes(&mut self, first_path: &Path, policy: ArchiveReadOptions<'_>) -> Result<()> {
        const MAX_VOLUMES: usize = 4096;
        for index in 1..MAX_VOLUMES {
            let Some((file, next)) = self.next_file(first_path, index)? else {
                return Ok(());
            };
            let metadata = file.metadata()?;
            ensure!(metadata.is_file(), "RAR volume is not a regular file");
            self.packed_size = self
                .packed_size
                .checked_add(metadata.len())
                .context("RAR volume size overflow")?;
            let volume = ArchiveReader::read_reader_with_options(file, policy)
                .with_context(|| format!("Read RAR volume {}", next.display()))?;
            validate_volume(&volume)?;
            ensure!(
                (volume.family(), volume.is_volume()) == (self.volumes[0].family(), true)
                    && volume
                        .volume_index()
                        .is_none_or(|actual| actual == index as u64),
                "Mismatch in RAR volume {}",
                index + 1
            );
            self.volumes.push(volume);
        }
        bail!("RAR volume set exceeds the supported count")
    }

    fn next_file(&self, first_path: &Path, index: usize) -> Result<Option<(File, PathBuf)>> {
        let next_volume = self.volumes.last().and_then(Archive::has_next_volume);
        if next_volume == Some(false) {
            return Ok(None);
        }
        let Some(next) = self.volumes[0].volume_path(first_path, index) else {
            ensure!(
                next_volume != Some(true),
                "Missing RAR volume {}",
                index + 1
            );
            return Ok(None);
        };
        match File::open(&next) {
            Ok(file) => Ok(Some((file, next))),
            Err(error) if error.kind() == io::ErrorKind::NotFound && next_volume != Some(true) => {
                Ok(None)
            }
            Err(error) => Err(error).with_context(|| format!("Open RAR volume {}", next.display())),
        }
    }

    fn entries(&self) -> Result<(Vec<Entry>, bool)> {
        let mut entries: Vec<Entry> = Vec::new();
        let mut encrypted = false;
        let mut pending = false;
        for member in self.volumes.iter().flat_map(Archive::members) {
            ensure!(entries.len() < 200_000, "RAR entry count limit exceeded");
            let meta = member.meta;
            encrypted |= meta.is_encrypted;
            let name =
                std::str::from_utf8(meta.name_bytes()).context("RAR entry name is not UTF-8")?;
            let kind = member_kind(&meta);
            ensure!(
                pending == meta.is_split_before,
                "Incomplete logical member in RAR volume set"
            );
            if pending {
                let previous = entries
                    .last_mut()
                    .context("RAR member has no start volume")?;
                ensure!(
                    (previous.name.as_str(), previous.kind) == (name, kind),
                    "RAR split member metadata mismatch"
                );
                if meta.unpacked_size != u64::MAX {
                    previous.size = meta.unpacked_size;
                }
            } else {
                entries.push(Entry {
                    name: name.to_owned(),
                    size: meta.unpacked_size,
                    kind,
                    has_stream: kind == EntryKind::File,
                    metadata: Default::default(),
                });
            }
            pending = meta.is_split_after;
        }
        ensure!(!pending, "Missing RAR volume for final member");
        Ok((entries, encrypted))
    }
}

fn member_kind(meta: &rars::ArchiveMemberMeta) -> EntryKind {
    let unix_type = if meta.attr_source() == rars::AttrSource::Unix {
        meta.file_attr & 0o170000
    } else {
        0
    };
    if meta.is_redirection || !matches!(unix_type, 0 | 0o040000 | 0o100000) {
        EntryKind::Special
    } else if meta.is_directory {
        EntryKind::Directory
    } else {
        EntryKind::File
    }
}

fn validate_volume(archive: &Archive) -> Result<()> {
    ensure!(
        archive.truncation().is_none() && archive.header_damage().is_empty(),
        "The RAR volume is truncated or damaged"
    );
    Ok(())
}

pub(super) fn part_name(name: &str) -> Option<(&str, &str, &str)> {
    let split = name.len().checked_sub(4)?;
    let stem = name.get(..split)?;
    let extension = name.get(split..)?;
    if !extension.eq_ignore_ascii_case(".rar") {
        return None;
    }
    let position = stem.to_ascii_lowercase().rfind(".part")?;
    let digits = &stem[position + 5..];
    (!digits.is_empty() && digits.len() <= 8 && digits.bytes().all(|b| b.is_ascii_digit()))
        .then_some((&stem[..position], &stem[position..position + 5], digits))
}

fn first_volume_path(path: &Path) -> Result<PathBuf> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    if let Some((base, tag, digits)) = part_name(name) {
        let part: usize = digits.parse()?;
        ensure!(part > 0, "RAR part numbers start at one");
        return Ok(path.with_file_name(format!(
            "{base}{tag}{:0width$}{}",
            1,
            &name[name.len() - 4..],
            width = digits.len()
        )));
    }
    let suffix = path.extension().and_then(|ext| ext.to_str()).unwrap_or("");
    if let [letter, b'0'..=b'9', b'0'..=b'9'] = suffix.as_bytes() {
        if (b'r'..=b'z').contains(&letter.to_ascii_lowercase()) {
            let first = path.with_extension(if letter.is_ascii_uppercase() {
                "RAR"
            } else {
                "rar"
            });
            ensure!(
                fs::metadata(&first)?.is_file(),
                "First RAR volume is not a regular file"
            );
            return Ok(first);
        }
    }
    Ok(path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_volume_names_require_a_regular_first_part() {
        let dir = tempfile::tempdir().unwrap();
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rar/solid.rar");
        for (later, first) in [("lower.r00", "lower.rar"), ("upper.R00", "upper.RAR")] {
            let later = dir.path().join(later);
            let first = dir.path().join(first);
            fs::copy(&fixture, &first).unwrap();
            assert_eq!(first_volume_path(&later).unwrap(), first);
            fs::remove_file(&first).unwrap();
            fs::create_dir(&first).unwrap();
            let error = first_volume_path(&later).unwrap_err();
            assert!(format!("{error:#}").contains("First RAR volume is not a regular file"));
        }
        let error = first_volume_path(&dir.path().join("archive.part00.rar")).unwrap_err();
        assert!(format!("{error:#}").contains("RAR part numbers start at one"));
    }
}
