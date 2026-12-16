use super::{ArchiveSource, Entry, EntryKind, Format};
use anyhow::{Context, Result, bail, ensure};
use std::io::{self, Read, Seek, SeekFrom};

const MAX_ENTRIES: usize = 200_000;
const MAX_NAME: usize = 64 * 1024;
const MAX_TABLE: u64 = 16 * 1024 * 1024;
const MAX_NAMES: usize = 64 * 1024 * 1024;

pub(super) struct Archive {
    source: ArchiveSource,
    pub(super) format: Format,
}

impl Archive {
    pub(super) fn open(source: ArchiveSource, format: Format) -> Self {
        Self { source, format }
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
        self.source.seek(SeekFrom::Start(0))?;
        match self.format {
            Format::Ar => ar(&mut self.source, &mut visit),
            Format::Cpio => cpio(&mut self.source, &mut visit),
            _ => bail!("Unsupported archive format"),
        }
    }
}

fn number(bytes: &[u8], radix: u32) -> Result<u64> {
    let value = std::str::from_utf8(bytes)?.trim();
    ensure!(
        !value.is_empty() && value.bytes().all(|b| b.is_ascii_hexdigit()),
        "Invalid archive numeric field"
    );
    u64::from_str_radix(value, radix).context("Invalid archive numeric field")
}

fn emit(
    name: &[u8],
    kind: EntryKind,
    size: u64,
    entries: &mut usize,
    names: &mut usize,
    input: &mut dyn Read,
    visit: &mut impl FnMut(&Entry, &mut dyn Read) -> Result<()>,
) -> Result<()> {
    ensure!(
        !name.is_empty() && name.len() <= MAX_NAME,
        "Invalid archive member name length"
    );
    *entries += 1;
    *names += name.len();
    ensure!(
        *entries <= MAX_ENTRIES && *names <= MAX_NAMES,
        "Archive metadata limit exceeded"
    );
    let entry = Entry {
        name: std::str::from_utf8(name)
            .context("Archive member name is not UTF-8")?
            .to_owned(),
        kind,
        size,
        has_stream: kind == EntryKind::File,
        metadata: Default::default(),
    };
    let mut limited = input.take(size);
    visit(&entry, &mut limited)?;
    io::copy(&mut limited, &mut io::sink())?;
    ensure!(
        limited.limit() == 0,
        "Truncated archive member: {}",
        entry.name
    );
    Ok(())
}

fn ar(
    input: &mut ArchiveSource,
    visit: &mut impl FnMut(&Entry, &mut dyn Read) -> Result<()>,
) -> Result<usize> {
    let mut signature = [0; 8];
    input.read_exact(&mut signature)?;
    ensure!(&signature == b"!<arch>\n", "Unsupported AR signature");
    let mut table = Vec::new();
    let mut table_seen = false;
    let mut entries = 0;
    let mut names = 0;
    let mut headers = 0;
    while input.stream_position()? < input.length() {
        headers += 1;
        ensure!(
            headers <= MAX_ENTRIES + 32,
            "AR header count limit exceeded"
        );
        let mut header = [0; 60];
        input
            .read_exact(&mut header)
            .context("Truncated AR header")?;
        ensure!(&header[58..] == b"`\n", "Invalid AR header terminator");
        let size = number(&header[48..58], 10)?;
        let data_start = input.stream_position()?;
        let end = data_start
            .checked_add(size)
            .context("Invalid AR member size")?;
        ensure!(
            end <= input.length() && (size % 2) <= input.length() - end,
            "Truncated AR member"
        );
        let tag = std::str::from_utf8(&header[..16])?.trim_end_matches(' ');
        if tag == "//" {
            ensure!(
                !table_seen && size <= MAX_TABLE,
                "Invalid AR long-name table"
            );
            table_seen = true;
            table.resize(size as usize, 0);
            input.read_exact(&mut table)?;
        } else if matches!(
            tag,
            "/" | "/SYM64/" | "__.SYMDEF" | "__.SYMDEF SORTED" | "__.SYMDEF_64"
        ) {
            input.seek(SeekFrom::Start(end))?;
        } else {
            let mut extended = Vec::new();
            let (name, data_size) = if let Some(length) = tag.strip_prefix("#1/") {
                let n = number(length.as_bytes(), 10)?;
                ensure!(
                    n <= size && n <= MAX_NAME as u64,
                    "Invalid BSD AR name length"
                );
                extended.resize(n as usize, 0);
                input.read_exact(&mut extended)?;
                while extended.last() == Some(&0) {
                    extended.pop();
                }
                (extended.as_slice(), size - n)
            } else if let Some(offset) = tag.strip_prefix('/') {
                let n = usize::try_from(number(offset.as_bytes(), 10)?)?;
                ensure!(
                    n < table.len() && (n == 0 || table[n - 1] == b'\n'),
                    "Invalid GNU AR name offset"
                );
                let start = &table[n..];
                let marker = start
                    .iter()
                    .take(MAX_NAME + 2)
                    .position(|b| *b == b'\n')
                    .context("Unterminated GNU AR long name")?;
                (
                    start[..marker]
                        .strip_suffix(b"/")
                        .unwrap_or(&start[..marker]),
                    size,
                )
            } else {
                (tag.strip_suffix('/').unwrap_or(tag).as_bytes(), size)
            };
            if matches!(
                name,
                b"__.SYMDEF" | b"__.SYMDEF SORTED" | b"__.SYMDEF_64" | b"__.SYMDEF_64 SORTED"
            ) {
                input.seek(SeekFrom::Start(end))?;
            } else {
                ensure!(!name.contains(&0), "Invalid AR member name");
                let mode = number(&header[40..48], 8)?;
                let kind = if matches!(mode & 0o170000, 0 | 0o100000) {
                    EntryKind::File
                } else {
                    EntryKind::Special
                };
                emit(
                    name,
                    kind,
                    data_size,
                    &mut entries,
                    &mut names,
                    input,
                    visit,
                )?;
            }
        }
        ensure!(
            input.stream_position()? == end,
            "Invalid AR member boundary"
        );
        if size % 2 != 0 {
            let mut pad = [0];
            input.read_exact(&mut pad)?;
            ensure!(pad == [b'\n'], "Invalid AR alignment padding");
        }
    }
    Ok(entries)
}

struct Checksum<'a> {
    input: &'a mut dyn Read,
    sum: u32,
    enabled: bool,
}

impl Read for Checksum<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let n = self.input.read(buffer)?;
        if self.enabled {
            for b in &buffer[..n] {
                self.sum = self.sum.wrapping_add(u32::from(*b));
            }
        }
        Ok(n)
    }
}

fn align(input: &mut dyn Read, bytes: u64, boundary: u64) -> Result<()> {
    let mut pad = [0; 3];
    input.read_exact(&mut pad[..((boundary - bytes % boundary) % boundary) as usize])?;
    Ok(())
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum CpioLayout {
    Newc,
    Odc,
    BinaryLe,
    BinaryBe,
}

impl CpioLayout {
    fn detect(magic: &[u8; 6]) -> Option<Self> {
        match magic {
            b"070701" | b"070702" => Some(Self::Newc),
            b"070707" => Some(Self::Odc),
            [0xc7, 0x71, ..] => Some(Self::BinaryLe),
            [0x71, 0xc7, ..] => Some(Self::BinaryBe),
            _ => None,
        }
    }

    fn header_length(self) -> usize {
        match self {
            Self::Newc => 110,
            Self::Odc => 76,
            Self::BinaryLe | Self::BinaryBe => 26,
        }
    }

    fn alignment(self) -> u64 {
        match self {
            Self::Newc => 4,
            Self::Odc => 1,
            Self::BinaryLe | Self::BinaryBe => 2,
        }
    }

    fn fields(self, header: &[u8; 110]) -> Result<CpioFields> {
        let (mode, links, size, name_length, checksum) = match self {
            Self::Newc => {
                let field = |i: usize| number(&header[6 + 8 * i..14 + 8 * i], 16);
                let sum = field(12)? as u32;
                (field(1)?, field(4)?, field(6)?, field(11)?, sum)
            }
            Self::Odc => (
                number(&header[18..24], 8)?,
                number(&header[36..42], 8)?,
                number(&header[65..76], 8)?,
                number(&header[59..65], 8)?,
                0,
            ),
            Self::BinaryLe | Self::BinaryBe => {
                let word = |offset: usize| {
                    let bytes = [header[offset], header[offset + 1]];
                    u64::from(if self == Self::BinaryLe {
                        u16::from_le_bytes(bytes)
                    } else {
                        u16::from_be_bytes(bytes)
                    })
                };
                // Binary CPIO stores the high word of the size first in both byte orders.
                (word(6), word(12), word(22) << 16 | word(24), word(20), 0)
            }
        };
        Ok(CpioFields {
            mode,
            links,
            size,
            name_length,
            checksum,
        })
    }
}

struct CpioFields {
    mode: u64,
    links: u64,
    size: u64,
    name_length: u64,
    checksum: u32,
}

pub(super) fn is_cpio(magic: &[u8; 6]) -> bool {
    CpioLayout::detect(magic).is_some()
}

pub(super) fn cpio(
    input: &mut dyn Read,
    visit: &mut impl FnMut(&Entry, &mut dyn Read) -> Result<()>,
) -> Result<usize> {
    let count = read_cpio(input, visit, None)?;
    let mut padding = [0; 4096];
    loop {
        let n = input.read(&mut padding)?;
        if n == 0 {
            return Ok(count);
        }
        ensure!(
            padding[..n].iter().all(|&byte| byte == 0),
            "Unexpected data after the CPIO trailer"
        );
    }
}

pub(super) fn cpio_member(
    input: &mut dyn Read,
    visit: &mut impl FnMut(&Entry, &mut dyn Read) -> Result<()>,
) -> Result<usize> {
    read_cpio(input, visit, Some(CpioLayout::Newc))
}

fn read_cpio(
    input: &mut dyn Read,
    visit: &mut impl FnMut(&Entry, &mut dyn Read) -> Result<()>,
    mut expected_layout: Option<CpioLayout>,
) -> Result<usize> {
    let mut entries = 0;
    let mut names = 0;
    loop {
        let mut header = [0; 110];
        input
            .read_exact(&mut header[..6])
            .context("Incomplete CPIO header or missing TRAILER!!!")?;
        let layout = CpioLayout::detect(header[..6].try_into().unwrap())
            .context("Unsupported CPIO header")?;
        ensure!(
            *expected_layout.get_or_insert(layout) == layout,
            "Unexpected CPIO header layout"
        );
        let header_length = layout.header_length();
        input
            .read_exact(&mut header[6..header_length])
            .context("Incomplete CPIO header")?;
        let crc = &header[..6] == b"070702";
        let CpioFields {
            mode,
            links,
            size,
            name_length: length,
            checksum: expected_sum,
        } = layout.fields(&header)?;
        ensure!(
            (2..=MAX_NAME as u64 + 1).contains(&length),
            "Invalid CPIO name length"
        );
        let mut name = vec![0; length as usize];
        input.read_exact(&mut name)?;
        ensure!(
            name.pop() == Some(0) && !name.contains(&0),
            "Invalid CPIO name terminator"
        );
        let boundary = layout.alignment();
        align(input, header_length as u64 + length, boundary)?;
        if name == b"TRAILER!!!" {
            ensure!(size == 0 && expected_sum == 0, "Invalid CPIO trailer");
            return Ok(entries);
        }
        // Hard-link groups can omit bytes from aliases. Do not extract empty aliases.
        let kind = match mode & 0o170000 {
            0o100000 if links == 1 => EntryKind::File,
            0o040000 if size == 0 => EntryKind::Directory,
            _ => EntryKind::Special,
        };
        let mut reader = Checksum {
            input,
            sum: 0,
            enabled: crc,
        };
        emit(
            &name,
            kind,
            size,
            &mut entries,
            &mut names,
            &mut reader,
            visit,
        )?;
        ensure!(
            !crc || reader.sum == expected_sum,
            "CPIO checksum did not match"
        );
        align(reader.input, size, boundary)?;
    }
}
