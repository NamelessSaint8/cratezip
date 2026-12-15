use super::{ArchiveInfo, ArchiveSource, Entry, EntryKind, Format};
use anyhow::{Context, Result, bail, ensure};
use rars::{Archive, ArchiveReadOptions, ArchiveReader};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

pub(super) struct RarArchive {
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
    pub(super) fn new(path: &Path, split_volumes: usize) -> Self {
        Self {
            path: path.to_owned(),
            split_volumes,
        }
    }

    fn read(&self, password: Option<&[u8]>) -> Result<RarSet> {
        let policy = options(password);
        let first_path = first_volume_path(&self.path)?;
        let source = ArchiveSource::open(&first_path)?;
        let mut packed_size = source.length();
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
        let mut volumes = vec![first];
        if native {
            let max_volumes = 4096;
            for index in 1..max_volumes {
                if volumes.last().and_then(Archive::has_next_volume) == Some(false) {
                    break;
                }
                let Some(next) = volumes[0].volume_path(&first_path, index) else {
                    ensure!(
                        volumes.last().and_then(Archive::has_next_volume) != Some(true),
                        "Missing RAR volume {}",
                        index + 1
                    );
                    break;
                };
                let file = match File::open(&next) {
                    Ok(file) => file,
                    Err(error)
                        if error.kind() == io::ErrorKind::NotFound
                            && volumes.last().and_then(Archive::has_next_volume) != Some(true) =>
                    {
                        break;
                    }
                    Err(error) => {
                        return Err(error)
                            .with_context(|| format!("Open RAR volume {}", next.display()));
                    }
                };
                let metadata = file.metadata()?;
                ensure!(metadata.is_file(), "RAR volume is not a regular file");
                packed_size = packed_size
                    .checked_add(metadata.len())
                    .context("RAR volume size overflow")?;
                let volume = ArchiveReader::read_reader_with_options(file, policy)
                    .with_context(|| format!("Read RAR volume {}", next.display()))?;
                validate_volume(&volume)?;
                ensure!(
                    volume.family() == volumes[0].family()
                        && volume.is_volume()
                        && volume
                            .volume_index()
                            .is_none_or(|actual| actual == index as u64),
                    "Mismatch in RAR volume {}",
                    index + 1
                );
                volumes.push(volume);
            }
            ensure!(
                volumes.len() < max_volumes,
                "RAR volume set exceeds the supported count"
            );
        }
        let volume_count = if native {
            volumes.len()
        } else {
            self.split_volumes
        };
        Ok(RarSet {
            volumes,
            volume_count,
            packed_size,
        })
    }

    pub(super) fn inspect(&self, password: Option<&[u8]>) -> Result<ArchiveInfo> {
        let set = match self.read(password) {
            Ok(set) => set,
            Err(err)
                if password.is_none()
                    && err
                        .downcast_ref::<rars::Error>()
                        .is_some_and(|cause| cause.kind() == rars::ErrorKind::PasswordRequired) =>
            {
                let source = ArchiveSource::open(&self.path)?;
                return Ok(ArchiveInfo {
                    format: Format::Rar,
                    volumes: self.split_volumes,
                    packed_size: source.length(),
                    entries: Vec::new(),
                    password_protected: true,
                    apple_volumes: Vec::new(),
                });
            }
            Err(err) => return Err(err),
        };
        let (entries, encrypted) = set.entries()?;
        Ok(ArchiveInfo {
            format: Format::Rar,
            volumes: set.volume_count,
            packed_size: set.packed_size,
            entries,
            password_protected: encrypted,
            apple_volumes: Vec::new(),
        })
    }

    pub(super) fn test(&self, password: Option<&[u8]>) -> Result<usize> {
        let set = self.read(password)?;
        let mut count = 0;
        if set.volumes[0].is_volume() {
            rars::test_volumes_with_options_and_callback(&set.volumes, options(password), |_| {
                count += 1;
                Ok(())
            })?;
        } else {
            set.volumes[0].test_with_options_and_callback(options(password), |_| {
                count += 1;
                Ok(())
            })?;
        }
        Ok(count)
    }

    pub(super) fn extract(
        &self,
        password: Option<&[u8]>,
        mut open: impl FnMut(&Entry) -> Result<Option<BufWriter<File>>>,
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
                Ok(match open(entry)? {
                    Some(file) => Box::new(file),
                    None => Box::new(io::sink()),
                })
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
    fn entries(&self) -> Result<(Vec<Entry>, bool)> {
        let mut entries: Vec<Entry> = Vec::new();
        let mut encrypted = false;
        let mut pending = false;
        for volume in &self.volumes {
            for member in volume.members() {
                ensure!(entries.len() < 200_000, "RAR entry count limit exceeded");
                let meta = member.meta;
                encrypted |= meta.is_encrypted;
                let name = std::str::from_utf8(meta.name_bytes())
                    .context("RAR entry name is not UTF-8")?;
                let unix_type = if meta.attr_source() == rars::AttrSource::Unix {
                    meta.file_attr & 0o170000
                } else {
                    0
                };
                let kind = if meta.is_redirection || !matches!(unix_type, 0 | 0o040000 | 0o100000) {
                    EntryKind::Special
                } else if meta.is_directory {
                    EntryKind::Directory
                } else {
                    EntryKind::File
                };
                ensure!(
                    pending == meta.is_split_before,
                    "Incomplete logical member in RAR volume set"
                );
                if meta.is_split_before {
                    let previous = entries
                        .last_mut()
                        .context("RAR member has no start volume")?;
                    ensure!(
                        previous.name == name && previous.kind == kind,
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
                    });
                }
                pending = meta.is_split_after;
            }
        }
        ensure!(!pending, "Missing RAR volume for final member");
        Ok((entries, encrypted))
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
    if let Some(suffix) = path.extension().and_then(|ext| ext.to_str()) {
        let bytes = suffix.as_bytes();
        if bytes.len() == 3
            && (b'r'..=b'z').contains(&bytes[0].to_ascii_lowercase())
            && bytes[1..].iter().all(u8::is_ascii_digit)
        {
            let first = path.with_extension(if bytes[0].is_ascii_uppercase() {
                "RAR"
            } else {
                "rar"
            });
            if fs::metadata(&first)?.is_file() {
                return Ok(first);
            }
            bail!("First RAR volume is not a regular file");
        }
    }
    Ok(path.to_path_buf())
}
