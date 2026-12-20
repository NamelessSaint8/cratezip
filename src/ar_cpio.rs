use super::{ArchiveSource, Entry, EntryKind, Format};
use anyhow::{Context, Result, bail, ensure};
use std::borrow::Cow;
use std::io::{self, Read, Seek, SeekFrom};

const MAX_ENTRIES: usize = 200_000;
const MAX_NAME: usize = 64 * 1024;
const MAX_TABLE: u64 = 16 * 1024 * 1024;
const MAX_NAMES: usize = 64 * 1024 * 1024;

pub(crate) struct Archive {
    source: ArchiveSource,
    pub(super) format: Format,
}

impl Archive {
    pub(crate) fn open(source: ArchiveSource, format: Format) -> Self {
        Self { source, format }
    }

    pub(crate) fn inspect(&mut self) -> Result<Vec<Entry>> {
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

    pub(crate) fn process(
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

#[derive(Default)]
struct EntryBudget {
    entries: usize,
    names: usize,
}

impl EntryBudget {
    fn entry(&mut self, name: &[u8], kind: EntryKind, size: u64) -> Result<Entry> {
        ensure!(
            !name.is_empty() && name.len() <= MAX_NAME,
            "Invalid archive member name length"
        );
        self.entries += 1;
        self.names += name.len();
        ensure!(
            self.entries <= MAX_ENTRIES && self.names <= MAX_NAMES,
            "Archive metadata limit exceeded"
        );
        Ok(Entry {
            name: std::str::from_utf8(name)
                .context("Archive member name is not UTF-8")?
                .to_owned(),
            kind,
            size,
            has_stream: kind == EntryKind::File,
            metadata: Default::default(),
        })
    }
}

fn emit(
    entry: &Entry,
    input: &mut dyn Read,
    visit: &mut impl FnMut(&Entry, &mut dyn Read) -> Result<()>,
) -> Result<()> {
    let mut limited = input.take(entry.size);
    visit(entry, &mut limited)?;
    io::copy(&mut limited, &mut io::sink())?;
    ensure!(
        limited.limit() == 0,
        "Truncated archive member: {}",
        entry.name
    );
    Ok(())
}

struct ArHeader<'a> {
    tag: &'a str,
    mode: &'a [u8],
    size: u64,
    end: u64,
}

impl<'a> ArHeader<'a> {
    fn read(input: &mut ArchiveSource, header: &'a mut [u8; 60]) -> Result<Self> {
        input.read_exact(header).context("Truncated AR header")?;
        ensure!(&header[58..] == b"`\n", "Invalid AR header terminator");
        let size = number(&header[48..58], 10)?;
        let end = input
            .stream_position()?
            .checked_add(size)
            .context("Invalid AR member size")?;
        ensure!(
            end.checked_add(size % 2)
                .is_some_and(|padded| padded <= input.length()),
            "Truncated AR member"
        );
        Ok(Self {
            tag: std::str::from_utf8(&header[..16])?.trim_end_matches(' '),
            mode: &header[40..48],
            size,
            end,
        })
    }

    fn payload(
        &self,
        input: &mut ArchiveSource,
        table: &[u8],
        budget: &mut EntryBudget,
    ) -> Result<Option<Entry>> {
        let (name, size) = ar_name(input, self.tag, self.size, table)?;
        if matches!(
            name.as_ref(),
            b"__.SYMDEF" | b"__.SYMDEF SORTED" | b"__.SYMDEF_64" | b"__.SYMDEF_64 SORTED"
        ) {
            input.seek(SeekFrom::Start(self.end))?;
            return Ok(None);
        }
        ensure!(!name.contains(&0), "Invalid AR member name");
        let mode = number(self.mode, 8)?;
        let kind = if matches!(mode & 0o170000, 0 | 0o100000) {
            EntryKind::File
        } else {
            EntryKind::Special
        };
        Ok(Some(budget.entry(&name, kind, size)?))
    }
}

fn ar(
    input: &mut ArchiveSource,
    visit: &mut impl FnMut(&Entry, &mut dyn Read) -> Result<()>,
) -> Result<usize> {
    let mut signature = [0; 8];
    input.read_exact(&mut signature)?;
    ensure!(&signature == b"!<arch>\n", "Unsupported AR signature");
    let mut table = None;
    let mut budget = EntryBudget::default();
    let mut headers = 0;
    while input.stream_position()? < input.length() {
        headers += 1;
        ensure!(
            headers <= MAX_ENTRIES + 32,
            "AR header count limit exceeded"
        );
        let mut bytes = [0; 60];
        let header = ArHeader::read(input, &mut bytes)?;
        match header.tag {
            "//" => {
                ensure!(
                    table.is_none() && header.size <= MAX_TABLE,
                    "Invalid AR long-name table"
                );
                let mut names = vec![0; header.size as usize];
                input.read_exact(&mut names)?;
                table = Some(names);
            }
            "/" | "/SYM64/" | "__.SYMDEF" | "__.SYMDEF SORTED" | "__.SYMDEF_64" => {
                input.seek(SeekFrom::Start(header.end))?;
            }
            _ => {
                if let Some(entry) =
                    header.payload(input, table.as_deref().unwrap_or_default(), &mut budget)?
                {
                    emit(&entry, input, visit)?;
                }
            }
        }
        ensure!(
            input.stream_position()? == header.end,
            "Invalid AR member boundary"
        );
        if header.size % 2 != 0 {
            let mut pad = [0];
            input.read_exact(&mut pad)?;
            ensure!(pad == [b'\n'], "Invalid AR alignment padding");
        }
    }
    Ok(budget.entries)
}

fn ar_name<'a>(
    input: &mut dyn Read,
    tag: &'a str,
    size: u64,
    table: &'a [u8],
) -> Result<(Cow<'a, [u8]>, u64)> {
    if let Some(length) = tag.strip_prefix("#1/") {
        let n = number(length.as_bytes(), 10)?;
        ensure!(
            n <= size && n <= MAX_NAME as u64,
            "Invalid BSD AR name length"
        );
        let mut name = vec![0; n as usize];
        input.read_exact(&mut name)?;
        while name.last() == Some(&0) {
            name.pop();
        }
        return Ok((Cow::Owned(name), size - n));
    }
    if let Some(offset) = tag.strip_prefix('/') {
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
        let name = start[..marker]
            .strip_suffix(b"/")
            .unwrap_or(&start[..marker]);
        return Ok((Cow::Borrowed(name), size));
    }
    Ok((
        Cow::Borrowed(tag.strip_suffix('/').unwrap_or(tag).as_bytes()),
        size,
    ))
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

pub(crate) fn is_cpio(magic: &[u8; 6]) -> bool {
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
    let mut budget = EntryBudget::default();
    loop {
        let (fields, name, boundary, crc) = cpio_header(input, &mut expected_layout)?;
        let CpioFields {
            mode,
            links,
            size,
            checksum: expected_sum,
            ..
        } = fields;
        if name == b"TRAILER!!!" {
            ensure!(size == 0 && expected_sum == 0, "Invalid CPIO trailer");
            return Ok(budget.entries);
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
        emit(&budget.entry(&name, kind, size)?, &mut reader, visit)?;
        ensure!(
            !crc || reader.sum == expected_sum,
            "CPIO checksum did not match"
        );
        align(reader.input, size, boundary)?;
    }
}

fn cpio_header(
    input: &mut dyn Read,
    expected_layout: &mut Option<CpioLayout>,
) -> Result<(CpioFields, Vec<u8>, u64, bool)> {
    let mut header = [0; 110];
    input
        .read_exact(&mut header[..6])
        .context("Incomplete CPIO header or missing TRAILER!!!")?;
    let layout =
        CpioLayout::detect(header[..6].try_into().unwrap()).context("Unsupported CPIO header")?;
    ensure!(
        *expected_layout.get_or_insert(layout) == layout,
        "Unexpected CPIO header layout"
    );
    let header_length = layout.header_length();
    input
        .read_exact(&mut header[6..header_length])
        .context("Incomplete CPIO header")?;
    let crc = &header[..6] == b"070702";
    let fields = layout.fields(&header)?;
    let length = fields.name_length;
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
    Ok((fields, name, boundary, crc))
}
