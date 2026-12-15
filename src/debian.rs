use super::{ArchiveSource, Entry, EntryKind, Format, safe_path, streams};
use anyhow::{Context, Result, bail, ensure};
use std::io::{self, Read, Seek, SeekFrom};

const MAX_OUTER_MEMBERS: usize = 256;
const MAX_ENTRIES: usize = 200_000;
const MAX_NAME_BYTES: usize = 64 << 20;
const CONTROL_LIMIT: u64 = 128 << 20;
const DATA_LIMIT: u64 = 64 << 30;

// Debian packages have a version member first, inside a common-format AR
// envelope. Don't treat arbitrary AR payloads with a .deb name as packages.
pub(super) fn is_debian(source: &mut ArchiveSource) -> Result<bool> {
    let pos = source.stream_position()?;
    let result = (|| -> Result<bool> {
        if source.length() < 72 {
            return Ok(false);
        }
        source.seek(SeekFrom::Start(0))?;
        let mut header = [0u8; 68];
        source.read_exact(&mut header)?;
        if &header[..8] != b"!<arch>\n" || &header[66..] != b"`\n" {
            return Ok(false);
        }
        let name = header[8..24].trim_ascii_end();
        Ok(name.strip_suffix(b"/").unwrap_or(name) == b"debian-binary")
    })();
    source.seek(SeekFrom::Start(pos))?;
    result
}

pub(super) struct DebianArchive {
    source: ArchiveSource,
}

impl DebianArchive {
    pub(super) fn open(source: ArchiveSource) -> Self {
        Self { source }
    }

    pub(super) fn inspect(&mut self) -> Result<Vec<Entry>> {
        let mut entries = Vec::new();
        self.process(|entry, _| {
            entries.push(Entry {
                name: entry.name.clone(),
                kind: entry.kind,
                size: entry.size,
                has_stream: entry.has_stream,
                metadata: Default::default(),
            });
            Ok(())
        })?;
        Ok(entries)
    }

    pub(super) fn process(
        &mut self,
        mut visit: impl FnMut(&Entry, &mut dyn Read) -> Result<()>,
    ) -> Result<usize> {
        let input = &mut self.source;
        input.seek(SeekFrom::Start(0))?;
        let mut signature = [0; 8];
        input.read_exact(&mut signature)?;
        ensure!(
            &signature == b"!<arch>\n",
            "Invalid Debian package signature"
        );

        let mut count = 0;
        let mut names = 0usize;
        let mut stage = 0;
        let mut control_found = false;
        let mut members = 0;
        while input.stream_position()? < input.length() {
            members += 1;
            ensure!(
                members <= MAX_OUTER_MEMBERS,
                "Debian package member limit exceeded"
            );
            let mut header = [0; 60];
            input
                .read_exact(&mut header)
                .context("Read Debian package member header")?;
            ensure!(
                &header[58..] == b"`\n",
                "Invalid Debian package member header"
            );
            let name = header[..16].trim_ascii_end();
            let name = std::str::from_utf8(name.strip_suffix(b"/").unwrap_or(name))?;
            let len = std::str::from_utf8(header[48..58].trim_ascii())?.parse::<u64>()?;
            let offset = input.stream_position()?;
            ensure!(
                len <= input.length().saturating_sub(offset),
                "Truncated Debian package member"
            );
            let mut member = (&mut *input).take(len);
            if stage == 0 {
                ensure!(
                    name == "debian-binary" && len == 4,
                    "Missing Debian format version"
                );
                let mut version = [0; 4];
                member.read_exact(&mut version)?;
                ensure!(
                    &version == b"2.0\n",
                    "Unsupported Debian package format version"
                );
                let entry = Entry {
                    name: name.into(),
                    kind: EntryKind::File,
                    size: len,
                    has_stream: true,
                    metadata: Default::default(),
                };
                visit(&entry, &mut version.as_slice())?;
                count += 1;
                stage = 1;
            } else if name.starts_with('_')
                || stage == 3
                    && !name.starts_with("control.tar")
                    && !name.starts_with("data.tar")
                    && name != "debian-binary"
            {
                io::copy(&mut member, &mut io::sink())?;
            } else {
                let (prefix, limit) = match stage {
                    1 => ("control", CONTROL_LIMIT),
                    2 => ("data", DATA_LIMIT),
                    _ => bail!("Duplicate Debian package member: {name}"),
                };
                let expected = format!("{prefix}.tar");
                let suffix = name
                    .strip_prefix(&expected)
                    .with_context(|| format!("Expected {expected}, found {name}"))?;
                let format = match suffix {
                    "" => Format::Tar,
                    ".gz" => Format::TarGzip,
                    ".xz" => Format::TarXz,
                    ".zst" => Format::TarZstd,
                    ".bz2" if stage == 2 => Format::TarBzip2,
                    ".lzma" if stage == 2 => Format::Lzma,
                    _ => bail!("Unsupported Debian package member compression: {name}"),
                };
                let mut decoded = streams::reader(format, &mut member)?.take(limit + 1);
                streams::process_tar(&mut decoded, |entry, data| {
                    let path = safe_path(&entry.name)?;
                    if entry.kind == EntryKind::Directory && path.as_os_str().is_empty() {
                        return Ok(());
                    }
                    ensure!(!path.as_os_str().is_empty(), "Empty Debian package path");
                    let relative = entry.name.replace('\\', "/");
                    if prefix == "control"
                        && entry.kind == EntryKind::File
                        && path == std::path::Path::new("control")
                    {
                        ensure!(!control_found, "Duplicate Debian control file");
                        control_found = true;
                    }
                    let name = format!("{prefix}/{relative}");
                    count += 1;
                    names += name.len();
                    ensure!(
                        count <= MAX_ENTRIES && names <= MAX_NAME_BYTES,
                        "Debian package metadata limit exceeded"
                    );
                    let prefixed = Entry {
                        name,
                        kind: entry.kind,
                        size: entry.size,
                        has_stream: entry.has_stream,
                        metadata: Default::default(),
                    };
                    visit(&prefixed, data)
                })?;
                ensure!(
                    decoded.limit() > 0,
                    "Debian package member exceeds decoded size limit"
                );
                drop(decoded);
                stage += 1;
            }
            ensure!(
                member.limit() == 0,
                "Unread data in Debian package member: {name}"
            );
            if len % 2 != 0 {
                let mut pad = [0];
                input.read_exact(&mut pad)?;
                ensure!(pad[0] == b'\n', "Invalid Debian package padding");
            }
        }
        ensure!(
            stage == 3 && control_found,
            "Debian package needs control metadata and data archives"
        );
        Ok(count)
    }
}
