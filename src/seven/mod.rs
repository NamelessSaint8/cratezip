mod parallel;

use crate::{
    ArchiveWriteOptions, Entry, EntryKind, InputEntry,
    archive_inputs::ArchiveSources,
    creation_progress::{CreationProgress, CreationReader},
};
use anyhow::{Context, Result, bail, ensure};
use sevenz_rust2::{
    Archive as Metadata, ArchiveEntry, ArchiveReader, ArchiveWriter, EncoderConfiguration,
    EncoderMethod, NtTime, Password, SourceReader,
    encoder_options::{AesEncoderOptions, EncoderOptions, Lzma2Options},
};
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Seek};

pub(crate) const MAGIC: &[u8; 6] = b"7z\xbc\xaf\x27\x1c";
const MAX_ENTRIES: usize = 500_000;
const MAX_DECODER_KIB: usize = 128 * 1024;
// Match the work factor of standard password-encrypted 7-Zip output.
const AES_CYCLES_POWER: u8 = 19;

pub(crate) struct SevenArchive<R: Read + Seek> {
    reader: Option<ArchiveReader<R>>,
    pub(crate) entries: Vec<Entry>,
    pub(crate) protected: bool,
}

fn text_password(password: &[u8]) -> Result<Password> {
    let text = std::str::from_utf8(password).context("7z passwords must be valid UTF-8 text")?;
    Ok(Password::new(text))
}

impl<R: Read + Seek> SevenArchive<R> {
    pub(crate) fn members(&self) -> &[ArchiveEntry] {
        self.reader
            .as_ref()
            .map_or(&[], |reader| reader.archive().files.as_slice())
    }

    pub(crate) fn open(mut source: R, password: Option<&[u8]>) -> Result<Self> {
        let key = password.map(text_password).transpose()?.unwrap_or_default();
        // First parse without a password to distinguish hidden headers from
        // visible headers in which only individual data streams are encrypted.
        let (metadata, hidden) = match Metadata::read_with_memory_limit(
            &mut source,
            &Password::empty(),
            MAX_DECODER_KIB,
        ) {
            Ok(metadata) => (metadata, false),
            Err(sevenz_rust2::Error::PasswordRequired) if password.is_none() => {
                return Ok(Self {
                    reader: None,
                    entries: Vec::new(),
                    protected: true,
                });
            }
            Err(sevenz_rust2::Error::PasswordRequired) => {
                use std::io::SeekFrom;
                source.seek(SeekFrom::Start(0))?;
                let metadata = Metadata::read_with_memory_limit(&mut source, &key, MAX_DECODER_KIB)
                    .context("Unlock 7z headers; password may be incorrect")?;
                (metadata, true)
            }
            Err(error) => return Err(error).context("Read 7z headers"),
        };
        ensure!(
            metadata.files.len() <= MAX_ENTRIES,
            "Too many entries in 7z archive"
        );
        let protected = hidden || (0..metadata.files.len()).any(|i| metadata.is_file_encrypted(i));
        let entries = metadata.files.iter().map(to_entry).collect();
        let mut reader = ArchiveReader::from_archive(metadata, source, key);
        reader.set_thread_count(1);
        Ok(Self {
            reader: Some(reader),
            entries,
            protected,
        })
    }

    pub(crate) fn process(
        &mut self,
        mut visit: impl FnMut(&Entry, &mut dyn Read) -> Result<()>,
    ) -> Result<usize> {
        self.visit_members(|member, data| visit(&to_entry(member), data))
    }

    pub(crate) fn visit_members(
        &mut self,
        mut visit: impl FnMut(&ArchiveEntry, &mut dyn Read) -> Result<()>,
    ) -> Result<usize> {
        let Some(reader) = &mut self.reader else {
            bail!("A password is required to open this 7z archive");
        };
        let mut count = 0;
        let mut caller_error = None;
        let decoded = reader.for_each_entries(|member, data| {
            let result = visit(member, data);
            if let Err(error) = result {
                caller_error = Some(error);
                return Err(io::Error::other("Could not process 7z entry").into());
            }
            count += 1;
            Ok(true)
        });
        if let Some(error) = caller_error {
            return Err(error);
        }
        decoded.context("Verify 7z streams; password may be incorrect if encrypted")?;
        ensure!(
            count == self.entries.len(),
            "7z decoder did not process all listed entries"
        );
        Ok(count)
    }
}

fn to_entry(file: &ArchiveEntry) -> Entry {
    let raw = file.windows_attributes;
    let kind = if file.is_anti_item || raw & 0x400 != 0 {
        EntryKind::Special
    } else {
        crate::archive_member_kind(raw >> 16, file.is_directory, file.size)
    };
    Entry {
        name: file.name.clone(),
        kind,
        size: file.size,
        has_stream: file.has_stream,
        metadata: crate::MemberMetadata {
            mtime: file.has_last_modified_date.then(|| {
                crate::MemberTime::Unix(
                    (u64::from(file.last_modified_date) / 10_000_000) as i64 - 11_644_473_600,
                )
            }),
            mode: (file.has_windows_attributes && raw & 0x8000 != 0).then_some((raw >> 16) & 0o777),
        },
    }
}

fn random_block() -> Result<[u8; 16]> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes)
        .map_err(|error| anyhow::anyhow!("Secure random generator failed: {error}"))?;
    Ok(bytes)
}

fn encrypted_methods(
    password: &Password,
    salt: [u8; 16],
    level: Option<u32>,
) -> Result<Vec<EncoderConfiguration>> {
    let aes = AesEncoderOptions {
        password: password.clone(),
        iv: random_block()?,
        salt,
        num_cycles_power: AES_CYCLES_POWER,
    };
    Ok(vec![aes.into(), compression(level)])
}

pub(super) fn compression(level: Option<u32>) -> EncoderConfiguration {
    if level == Some(0) {
        EncoderConfiguration::new(EncoderMethod::COPY)
    } else {
        EncoderConfiguration::new(EncoderMethod::LZMA2).with_options(EncoderOptions::Lzma2(
            Lzma2Options::from_level(level.unwrap_or(3)),
        ))
    }
}

fn entry_for_input(item: &InputEntry) -> ArchiveEntry {
    let mut entry = if item.directory {
        ArchiveEntry::new_directory(&item.name)
    } else {
        ArchiveEntry::new_file(&item.name)
    };
    if let Some(modified) = item.modified.and_then(|time| NtTime::try_from(time).ok()) {
        entry.last_modified_date = modified;
        entry.has_last_modified_date = u64::from(modified) != 0;
    }
    entry
}

pub(crate) fn create(
    sources: ArchiveSources<'_>,
    file: &mut File,
    password: Option<(&[u8], bool)>,
    settings: ArchiveWriteOptions,
) -> Result<()> {
    ensure!(
        sources.entries.len() <= MAX_ENTRIES,
        "Too many files for a 7z archive"
    );
    let mut writer = ArchiveWriter::new(BufWriter::new(file))?;
    writer.set_content_methods(vec![compression(settings.level)]);
    if settings.solid == Some(true) {
        write_solid(sources, &mut writer)?;
    } else if password.is_none() && settings.level != Some(0) {
        parallel::write(sources, &mut writer, settings.level.unwrap_or(3))?;
    } else {
        write_independent(sources, &mut writer, password, settings.level)?;
    }
    writer
        .finish()?
        .into_inner()
        .map_err(|error| error.into_error())?;
    Ok(())
}

fn write_independent<W: io::Write + Seek>(
    sources: ArchiveSources<'_>,
    writer: &mut ArchiveWriter<W>,
    password: Option<(&[u8], bool)>,
    level: Option<u32>,
) -> Result<()> {
    let key = password
        .map(|(value, _)| text_password(value))
        .transpose()?;
    let hide_names = password.is_some_and(|(_, hide)| hide);
    let salt = key.as_ref().map(|_| random_block()).transpose()?;
    let encryption = key.as_ref().zip(salt);
    writer.set_encrypt_header(hide_names);

    for item in sources.entries {
        if item.directory || item.size == 0 {
            push_empty_entry(writer, item)?;
            continue;
        }
        if let Some((key, salt)) = encryption {
            // Share a salt for content in this archive only; each block has a fresh IV.
            writer.set_content_methods(encrypted_methods(key, salt, level)?);
        }
        push_input(writer, item, sources.progress)?;
    }
    // Header encryption uses this final coder configuration, irrespective of
    // whether the archive contained any nonempty file. Give it independent salt and IV.
    if hide_names {
        writer.set_content_methods(encrypted_methods(
            key.as_ref().context("Missing header password")?,
            random_block()?,
            level,
        )?);
    }
    Ok(())
}

fn push_input<W: io::Write + Seek>(
    writer: &mut ArchiveWriter<W>,
    item: &InputEntry,
    progress: Option<&CreationProgress>,
) -> Result<()> {
    let input = item.reader(128 * 1024, progress)?;
    let result = writer.push_archive_entry(entry_for_input(item), Some(input))?;
    ensure!(result.size == item.size, "Source changed: {}", item.name);
    Ok(())
}

fn push_empty_entry<W: io::Write + Seek>(
    writer: &mut ArchiveWriter<W>,
    item: &InputEntry,
) -> Result<()> {
    if !item.directory {
        ensure!(
            File::open(&item.path)?.metadata()?.len() == 0,
            "Source changed: {}",
            item.name
        );
    }
    let mut entry = entry_for_input(item);
    entry.has_stream = false;
    writer.push_archive_entry::<io::Empty>(entry, None)?;
    Ok(())
}

fn write_solid<W: io::Write + Seek>(
    sources: ArchiveSources<'_>,
    writer: &mut ArchiveWriter<W>,
) -> Result<()> {
    const MAX_GROUP_BYTES: u64 = 32 * 1024 * 1024;
    let mut items = sources.entries;
    while let Some(first) = items.first() {
        if first.directory || first.size == 0 {
            push_empty_entry(writer, first)?;
            items = &items[1..];
            continue;
        }
        let mut bytes = 0u64;
        let count = items
            .iter()
            .take(8)
            .take_while(|item| {
                bytes = bytes.saturating_add(item.size);
                !item.directory && item.size != 0 && bytes <= MAX_GROUP_BYTES
            })
            .count()
            .max(1);
        let (batch, rest) = items.split_at(count);
        let mut entries = Vec::with_capacity(count);
        let mut readers = Vec::with_capacity(count);
        for item in batch {
            entries.push(entry_for_input(item));
            readers.push(SourceReader::new(ExactInput {
                file: item.reader(8 * 1024, sources.progress)?,
                remaining: item.size,
            }));
        }
        writer.push_archive_entries(entries, readers)?;
        items = rest;
    }
    Ok(())
}

struct ExactInput<'a> {
    file: CreationReader<'a, BufReader<File>>,
    remaining: u64,
}

impl Read for ExactInput<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        if self.remaining == 0 {
            if self.file.read(&mut [0])? != 0 {
                return Err(io::Error::other("Solid source increased in size"));
            }
            return Ok(0);
        }
        let limit = buffer
            .len()
            .min(usize::try_from(self.remaining).unwrap_or(usize::MAX));
        let n = self.file.read(&mut buffer[..limit])?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Solid source decreased in size",
            ));
        }
        self.remaining -= n as u64;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MemberMetadata, MemberTime};
    use std::{
        fs,
        io::Cursor,
        path::Path,
        time::{Duration, UNIX_EPOCH},
    };

    fn item(root: &Path, name: &str, data: &[u8]) -> InputEntry {
        let path = root.join(name);
        fs::write(&path, data).unwrap();
        InputEntry {
            path,
            name: name.into(),
            directory: false,
            symlink: false,
            size: data.len() as u64,
            modified: Some(UNIX_EPOCH + Duration::from_secs(1_700_000_000)),
        }
    }

    fn write_items(items: &[InputEntry], path: &Path, solid: bool) -> Result<()> {
        create(
            ArchiveSources {
                entries: items,
                progress: None,
            },
            &mut File::create(path)?,
            None,
            ArchiveWriteOptions {
                level: Some(0),
                solid: Some(solid),
                ..Default::default()
            },
        )
    }

    #[test]
    fn solid_batches_stop_at_eight_files_and_empty_entries() {
        let root = tempfile::tempdir().unwrap();
        let mut items: Vec<_> = (0..9)
            .map(|index| item(root.path(), &format!("file-{index}"), &[index]))
            .collect();
        items.push(item(root.path(), "empty", b""));
        let mut directory = item(root.path(), "dir", b"");
        fs::remove_file(&directory.path).unwrap();
        fs::create_dir(&directory.path).unwrap();
        directory.directory = true;
        items.push(directory);
        items.push(item(root.path(), "last", b"last"));
        let path = root.path().join("result.7z");
        write_items(&items, &path, true).unwrap();

        let meta = Metadata::read(&mut File::open(&path).unwrap(), &Password::empty()).unwrap();
        assert_eq!(
            meta.blocks
                .iter()
                .map(|block| block.get_unpack_size())
                .collect::<Vec<_>>(),
            vec![8, 1, 4]
        );
        let mut reader = SevenArchive::open(File::open(path).unwrap(), None).unwrap();
        let mut visited = std::collections::HashSet::new();
        let count = reader
            .process(|entry, data| {
                let mut bytes = Vec::new();
                data.read_to_end(&mut bytes)?;
                let expected = items.iter().find(|item| item.name == entry.name).unwrap();
                assert!(visited.insert(entry.name.clone()));
                assert_eq!(entry.size, expected.size);
                if !expected.directory {
                    assert_eq!(bytes, fs::read(&expected.path)?);
                }
                Ok(())
            })
            .unwrap();
        assert_eq!(count, items.len());
    }

    #[test]
    fn size_changes_are_rejected_for_solid_and_non_solid_writes() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("result.7z");
        for (reported, actual, solid, reason) in [
            (2, b"x".as_slice(), true, "Solid source decreased in size"),
            (1, b"xy".as_slice(), true, "Solid source increased in size"),
            (1, b"xy".as_slice(), false, "Source changed"),
            (0, b"x".as_slice(), false, "Source changed"),
            (0, b"x".as_slice(), true, "Source changed"),
        ] {
            let mut entry = item(root.path(), "changed", actual);
            entry.size = reported;
            let error = write_items(&[entry], &path, solid).unwrap_err();
            assert!(format!("{error:#}").contains(reason), "{error:#}");
        }
    }

    #[test]
    fn exact_input_empty_reads_do_not_consume_data() {
        let root = tempfile::tempdir().unwrap();
        let input = item(root.path(), "file", b"x");
        let mut reader = ExactInput {
            file: input.reader(8 * 1024, None).unwrap(),
            remaining: 1,
        };
        assert_eq!(reader.read(&mut []).unwrap(), 0);
        let mut bytes = [0; 2];
        assert_eq!(reader.read(&mut bytes).unwrap(), 1);
        assert_eq!(bytes[0], b'x');
        assert_eq!(reader.read(&mut bytes).unwrap(), 0);
    }

    #[test]
    fn sevenzip_reader_preserves_error_from_visiting_a_member() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("result.7z");
        write_items(&[item(root.path(), "file", b"data")], &path, false).unwrap();
        let mut reader = SevenArchive::open(File::open(path).unwrap(), None).unwrap();
        let error = reader
            .process(|_, _| bail!("specific visitor error"))
            .unwrap_err();
        assert_eq!(error.to_string(), "specific visitor error");
    }

    #[test]
    fn malformed_headers_and_non_utf8_passwords_are_rejected() {
        let invalid = Cursor::new(MAGIC);
        let error = SevenArchive::open(invalid, None).err().unwrap();
        assert!(format!("{error:#}").contains("Read 7z headers"));
        let error = SevenArchive::open(Cursor::new(MAGIC), Some(&[0xff]))
            .err()
            .unwrap();
        assert!(format!("{error:#}").contains("7z passwords must be valid UTF-8 text"));
    }

    #[test]
    fn member_listing_represents_anti_items_reparse_points_and_posix_metadata() {
        let mut writer = ArchiveWriter::new(Cursor::new(Vec::new())).unwrap();
        for (name, anti, attributes) in [
            ("removed", true, 0),
            ("reparse", false, 0x400),
            ("regular", false, (0o100640 << 16) | 0x8000),
        ] {
            let mut entry = ArchiveEntry::new_file(name);
            entry.is_anti_item = anti;
            entry.has_windows_attributes = true;
            entry.windows_attributes = attributes;
            entry.has_last_modified_date = true;
            entry.last_modified_date =
                NtTime::try_from(UNIX_EPOCH + Duration::from_secs(1_700_000_000)).unwrap();
            writer.push_archive_entry::<io::Empty>(entry, None).unwrap();
        }
        let mut reader = SevenArchive::open(writer.finish().unwrap(), None).unwrap();
        let [removed, reparse, regular] = reader.entries.as_slice() else {
            panic!("expected all archive entries");
        };
        assert_eq!(removed.kind, EntryKind::Special);
        assert_eq!(reparse.kind, EntryKind::Special);
        assert_eq!(regular.kind, EntryKind::File);
        let MemberMetadata { mode, mtime } = &regular.metadata;
        assert_eq!(*mode, Some(0o640));
        assert!(matches!(mtime, Some(MemberTime::Unix(1_700_000_000))));
        assert_eq!(reader.members().len(), 3);
        assert_eq!(reader.process(|_, _| Ok(())).unwrap(), 3);
    }
}
