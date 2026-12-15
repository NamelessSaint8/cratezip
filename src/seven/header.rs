use super::*;
use crate::EntryKind;
use anyhow::bail;

pub(super) struct Block {
    pub offset: u64,
    pub packed_size: u64,
    pub packed_crc: Option<u32>,
    pub size: u64,
    pub crc: Option<u32>,
    pub method: Method,
    pub streams: Vec<(u64, Option<u32>)>,
}

pub(super) enum Method {
    Copy,
    Lzma(u8, u32),
    Lzma2(u32),
}

pub(super) struct Parser<'a>(&'a [u8]);

impl<'a> Parser<'a> {
    pub(super) fn new(data: &'a [u8]) -> Self {
        Self(data)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn take(&mut self, amount: usize) -> Result<&'a [u8]> {
        let (data, rest) = self
            .0
            .split_at_checked(amount)
            .context("Truncated 7z metadata")?;
        self.0 = rest;
        Ok(data)
    }

    fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn expect(&mut self, property: u8) -> Result<()> {
        let found = self.byte()?;
        ensure!(
            found == property,
            "Unsupported 7z metadata field {found:#04x}, expected {property:#04x}"
        );
        Ok(())
    }

    fn has(&mut self, property: u8) -> bool {
        if self.0.first() == Some(&property) {
            self.0 = &self.0[1..];
            return true;
        }
        false
    }

    fn number(&mut self) -> Result<u64> {
        let first = self.byte()?;
        let extra = first.leading_ones() as usize;
        let mut result = 0;
        for (shift, &byte) in self.take(extra)?.iter().enumerate() {
            result |= u64::from(byte) << (shift * 8);
        }
        if extra < 8 {
            result |= (u64::from(first & (0x7f >> extra))) << (extra * 8);
        }
        Ok(result)
    }

    fn count(&mut self) -> Result<usize> {
        let value = self.number()?;
        ensure!(
            value <= MAX_ENTRIES as u64,
            "7z archive contains too many entries or streams"
        );
        Ok(value as usize)
    }

    fn property(&mut self) -> Result<Self> {
        let length = usize::try_from(self.number()?).context("Invalid 7z property length")?;
        Ok(Self(self.take(length)?))
    }

    fn bits(&mut self, count: usize) -> Result<Vec<bool>> {
        let bytes = self.take(count.div_ceil(8))?;
        Ok((0..count)
            .map(|index| bytes[index / 8] & (0x80 >> (index % 8)) != 0)
            .collect())
    }

    fn defined<T>(
        &mut self,
        count: usize,
        external_flag: bool,
        mut read: impl FnMut(&mut Self) -> Result<T>,
    ) -> Result<Vec<Option<T>>> {
        let defined = if self.byte()? == 0 {
            self.bits(count)?
        } else {
            vec![true; count]
        };
        if external_flag {
            self.expect(0)
                .context("External 7z attributes are unsupported")?;
        }
        defined
            .into_iter()
            .map(|present| {
                if present {
                    read(self).map(Some)
                } else {
                    Ok(None)
                }
            })
            .collect()
    }

    fn digests(&mut self, count: usize) -> Result<Vec<Option<u32>>> {
        if self.has(CRC) {
            self.defined(count, false, |parser| Ok(le32(parser.take(4)?)))
        } else {
            Ok(vec![None; count])
        }
    }

    fn method(&mut self) -> Result<Method> {
        ensure!(
            self.number()? == 1,
            "7z blocks with chained filters are unsupported"
        );
        let flags = self.byte()?;
        ensure!(
            flags & 0xd0 == 0,
            "7z blocks with complex coders are unsupported"
        );
        let id = self.take(usize::from(flags & 0x0f))?;
        let properties = if flags & 0x20 != 0 {
            self.property()?.0
        } else {
            &[]
        };
        let method = match (id, properties) {
            ([0], []) => Method::Copy,
            ([0x21], [prop]) if *prop < 40 => {
                let dictionary = (2 + u32::from(*prop & 1)) << (u32::from(*prop) / 2 + 11);
                ensure!(
                    dictionary <= MAX_DICTIONARY,
                    "7z dictionary exceeds 128 MiB"
                );
                Method::Lzma2(dictionary)
            }
            ([3, 1, 1], [prop, dict @ ..]) if dict.len() == 4 => {
                let dictionary = le32(dict);
                ensure!(
                    dictionary <= MAX_DICTIONARY,
                    "7z dictionary exceeds 128 MiB"
                );
                Method::Lzma(*prop, dictionary)
            }
            ([6, 0xf1, 7, 1], _) => bail!("Encrypted 7z archives are unsupported"),
            _ => bail!("Unsupported 7z compression method {id:02x?}"),
        };
        Ok(method)
    }

    pub(super) fn streams(&mut self, data_limit: u64) -> Result<Vec<Block>> {
        if self.has(END) {
            return Ok(Vec::new());
        }
        self.expect(PACK)?;
        let mut offset = START
            .checked_add(self.number()?)
            .context("Invalid 7z pack position")?;
        let count = self.count()?;
        self.expect(SIZE)?;
        let sizes = (0..count)
            .map(|_| self.number())
            .collect::<Result<Vec<_>>>()?;
        let packed_crcs = self.digests(count)?;
        self.expect(END)?;

        self.expect(UNPACK)?;
        self.expect(FOLDER)?;
        ensure!(
            self.count()? == count,
            "7z blocks with multiple packed streams are unsupported"
        );
        self.expect(0)
            .context("External 7z folders are unsupported")?;
        let methods = (0..count)
            .map(|_| self.method())
            .collect::<Result<Vec<_>>>()?;
        self.expect(UNPACK_SIZE)?;
        let unpacked = (0..count)
            .map(|_| self.number())
            .collect::<Result<Vec<_>>>()?;
        let crcs = self.digests(count)?;
        self.expect(END)?;

        let mut blocks = Vec::with_capacity(count);
        for (((method, packed_size), size), (packed_crc, crc)) in methods
            .into_iter()
            .zip(sizes)
            .zip(unpacked)
            .zip(packed_crcs.into_iter().zip(crcs))
        {
            let end = offset
                .checked_add(packed_size)
                .context("Invalid 7z packed block size")?;
            ensure!(
                end <= data_limit,
                "7z packed block extends beyond archive data"
            );
            blocks.push(Block {
                offset,
                packed_size,
                packed_crc,
                size,
                crc,
                method,
                streams: Vec::new(),
            });
            offset = end;
        }

        if self.has(SUBSTREAMS) {
            self.substreams(&mut blocks)?;
        } else {
            for block in &mut blocks {
                block.streams.push((block.size, None));
            }
        }
        self.expect(END)?;
        Ok(blocks)
    }

    fn substreams(&mut self, blocks: &mut [Block]) -> Result<()> {
        let counts = if self.has(NUM_STREAMS) {
            (0..blocks.len())
                .map(|_| self.count())
                .collect::<Result<Vec<_>>>()?
        } else {
            vec![1; blocks.len()]
        };
        ensure!(
            counts.iter().sum::<usize>() <= MAX_ENTRIES,
            "Too many 7z substreams"
        );
        let explicit_sizes = self.has(SIZE);
        for (block, &count) in blocks.iter_mut().zip(&counts) {
            ensure!(
                count != 0 || block.size == 0,
                "Nonempty 7z block has no substreams"
            );
            ensure!(
                count < 2 || explicit_sizes,
                "7z solid block is missing stream sizes"
            );
            let mut remaining = block.size;
            for _ in 1..count {
                let size = self.number()?;
                remaining = remaining
                    .checked_sub(size)
                    .context("Invalid 7z substream size")?;
                block.streams.push((size, None));
            }
            if count > 0 {
                block.streams.push((remaining, None));
            }
        }
        let count = blocks
            .iter()
            .zip(&counts)
            .map(|(block, &count)| {
                if count == 1 && block.crc.is_some() {
                    0
                } else {
                    count
                }
            })
            .sum();
        let mut digests = self.digests(count)?.into_iter();
        for block in blocks {
            if block.streams.len() != 1 || block.crc.is_none() {
                for stream in &mut block.streams {
                    stream.1 = digests.next().flatten();
                }
            }
        }
        self.expect(END)
    }

    pub(super) fn archive(mut self, data_limit: u64) -> Result<(Vec<Entry>, Vec<Block>)> {
        self.expect(HEADER)?;
        if self.has(ARCHIVE_PROPERTIES) {
            while self.byte()? != END {
                self.property()?;
            }
        }
        let blocks = if self.has(MAIN_STREAMS) {
            self.streams(data_limit)?
        } else {
            Vec::new()
        };
        let entries = if self.has(FILES) {
            self.entries(&blocks)?
        } else {
            Vec::new()
        };
        self.expect(END)?;
        ensure!(self.is_empty(), "Unexpected trailing 7z metadata");
        Ok((entries, blocks))
    }

    fn entries(&mut self, blocks: &[Block]) -> Result<Vec<Entry>> {
        let count = self.count()?;
        let mut empty = vec![false; count];
        let mut empty_files = Vec::new();
        let mut names = Vec::new();
        let mut attributes = vec![None; count];
        loop {
            let kind = self.byte()?;
            if kind == END {
                break;
            }
            let mut property = self.property()?;
            match kind {
                NAME => {
                    property
                        .expect(0)
                        .context("External 7z names are unsupported")?;
                    names = (0..count)
                        .map(|_| property.name())
                        .collect::<Result<Vec<_>>>()?;
                }
                EMPTY_STREAM => empty = property.bits(count)?,
                EMPTY_FILE => {
                    empty_files = property.bits(empty.iter().filter(|&&bit| bit).count())?
                }
                ANTI => ensure!(
                    property
                        .bits(empty.iter().filter(|&&bit| bit).count())?
                        .into_iter()
                        .all(|bit| !bit),
                    "7z deletion entries are unsupported"
                ),
                ATTRIBUTES => {
                    attributes =
                        property.defined(count, true, |parser| Ok(le32(parser.take(4)?)))?
                }
                _ => continue,
            }
            ensure!(property.is_empty(), "Trailing 7z file property data");
        }

        ensure!(names.len() == count, "7z archive is missing file names");
        let mut streams = blocks.iter().flat_map(|block| &block.streams);
        let mut empty_files = empty_files.into_iter();
        let mut entries = Vec::with_capacity(count);
        for ((name, empty), attributes) in names.into_iter().zip(empty).zip(attributes) {
            let attributes = attributes.unwrap_or_default();
            let is_dir = empty && !empty_files.next().unwrap_or(false);
            let kind = match ((attributes >> 16) & 0o170000, attributes & 0x400, is_dir) {
                (0 | 0o040000 | 0o100000, 0, true) => EntryKind::Directory,
                (0 | 0o100000, 0, false) => EntryKind::File,
                _ => EntryKind::Special,
            };
            let size = if empty {
                0
            } else {
                streams.next().context("Missing 7z file stream")?.0
            };
            entries.push(Entry {
                name,
                kind,
                size,
                has_stream: !empty,
            });
        }
        ensure!(
            streams.next().is_none() && empty_files.next().is_none(),
            "Unused 7z file streams"
        );
        Ok(entries)
    }

    fn name(&mut self) -> Result<String> {
        let mut name = Vec::new();
        loop {
            let bytes = self.take(2)?;
            let code = u16::from_le_bytes([bytes[0], bytes[1]]);
            if code == 0 {
                break;
            }
            name.push(code);
        }
        String::from_utf16(&name).context("Invalid UTF-16 7z filename")
    }
}
