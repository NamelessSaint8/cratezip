use crate::{ArchiveWriteOptions, Entry, EntryKind, InputEntry};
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
    items: &[InputEntry],
    file: &mut File,
    password: Option<(&[u8], bool)>,
    settings: ArchiveWriteOptions,
) -> Result<()> {
    ensure!(
        items.len() <= MAX_ENTRIES,
        "Too many files for a 7z archive"
    );
    let mut writer = ArchiveWriter::new(BufWriter::new(file))?;
    writer.set_content_methods(vec![compression(settings.level)]);
    if settings.solid == Some(true) {
        return write_solid(items, writer);
    }
    let key = password
        .map(|(value, _)| text_password(value))
        .transpose()?;
    let hide_names = password.is_some_and(|(_, hide)| hide);
    let salt = key.as_ref().map(|_| random_block()).transpose()?;
    writer.set_encrypt_header(hide_names);

    for item in items {
        if item.directory || item.size == 0 {
            push_empty_entry(&mut writer, item)?;
            continue;
        }
        push_file_entry(&mut writer, item, key.as_ref().zip(salt), settings.level)?;
    }
    // Header encryption uses this final coder configuration, irrespective of
    // whether the archive contained any nonempty file. Give it independent salt and IV.
    if hide_names {
        encrypt_header(
            &mut writer,
            key.as_ref().context("Missing header password")?,
            settings.level,
        )?;
    }
    writer
        .finish()?
        .into_inner()
        .map_err(|error| error.into_error())?;
    Ok(())
}

fn encrypt_header<W: io::Write + Seek>(
    writer: &mut ArchiveWriter<W>,
    key: &Password,
    level: Option<u32>,
) -> Result<()> {
    writer.set_content_methods(encrypted_methods(key, random_block()?, level)?);
    Ok(())
}

fn push_file_entry<W: io::Write + Seek>(
    writer: &mut ArchiveWriter<W>,
    item: &InputEntry,
    encryption: Option<(&Password, [u8; 16])>,
    level: Option<u32>,
) -> Result<()> {
    if let Some((key, salt)) = encryption {
        // Share a salt for content in this archive only; each block has a fresh IV.
        writer.set_content_methods(encrypted_methods(key, salt, level)?);
    }
    let input = BufReader::with_capacity(128 * 1024, File::open(&item.path)?);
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
    mut items: &[InputEntry],
    mut writer: ArchiveWriter<W>,
) -> Result<()> {
    const MAX_GROUP_BYTES: u64 = 32 * 1024 * 1024;
    while let Some(first) = items.first() {
        if first.directory || first.size == 0 {
            push_empty_entry(&mut writer, first)?;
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
                file: BufReader::new(File::open(&item.path)?),
                remaining: item.size,
            }));
        }
        writer.push_archive_entries(entries, readers)?;
        items = rest;
    }
    writer.finish()?.flush()?;
    Ok(())
}

struct ExactInput {
    file: BufReader<File>,
    remaining: u64,
}

impl Read for ExactInput {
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
