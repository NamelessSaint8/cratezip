use super::{
    BLOCK_LIMIT, BOTH, FRAME, FROM_PREVIOUS, MEMBER_LIMIT, PACKED_LIMIT, TO_NEXT,
    stream::validate_method,
};
use crate::{ArchiveSource, Entry, EntryKind};
use anyhow::{Context, Result, bail, ensure};
use std::io::{self, Read, Seek, SeekFrom};

pub(super) struct Part {
    pub(super) source: ArchiveSource,
    pub(super) id: u16,
    pub(super) index: u16,
    pub(super) previous: Option<String>,
    pub(super) next: Option<String>,
    pub(super) folders: Vec<Folder>,
}

#[derive(Default)]
pub(super) struct Tables {
    folders: usize,
    members: usize,
    blocks: usize,
}

pub(super) struct Folder {
    pub(super) method: u16,
    pub(super) blocks: Vec<Block>,
    pub(super) members: Vec<Member>,
}

#[derive(Clone, Copy)]
pub(super) struct Block {
    pub(super) part: usize,
    pub(super) offset: u64,
    pub(super) packed: usize,
    pub(super) plain: usize,
    pub(super) reserved: usize,
    pub(super) checksum: u32,
}

#[derive(PartialEq, Eq)]
pub(super) struct Member {
    pub(super) name: String,
    pub(super) size: u64,
    pub(super) offset: u64,
    date: u16,
    time: u16,
    attributes: u16,
    pub(super) continuation: u16,
}

impl Member {
    pub(super) fn continues(&self, marker: u16) -> bool {
        [marker, BOTH].contains(&self.continuation)
    }

    pub(super) fn entry(&self) -> Entry {
        Entry {
            name: self.name.clone(),
            kind: EntryKind::File,
            size: self.size,
            has_stream: true,
            metadata: Default::default(),
        }
    }
}

struct Header {
    id: u16,
    index: u16,
    table: u64,
    folder_count: usize,
    member_count: usize,
    folder_reserve: i64,
    data_reserve: usize,
    previous: Option<String>,
    next: Option<String>,
}

impl Header {
    fn read(source: &mut ArchiveSource, tables: &mut Tables) -> Result<Self> {
        let length = source.length();
        source.rewind()?;
        let header = read::<36>(source)?;
        ensure!(
            &header[..4] == b"MSCF" && u64::from(u32_at(&header, 8)) == length,
            "Invalid CAB header or size"
        );
        ensure!(header[24..26] == [3, 1], "Unsupported CAB version");
        let flags = u16_at(&header, 30);
        ensure!(flags & !7 == 0, "Unknown CAB header flags");
        let table = u64::from(u32_at(&header, 16));
        let folder_count = usize::from(u16_at(&header, 26));
        let member_count = usize::from(u16_at(&header, 28));
        tables.folders += folder_count;
        tables.members += member_count;
        ensure!(
            tables.folders <= MEMBER_LIMIT && tables.members <= MEMBER_LIMIT,
            "CAB set exceeds the folder or member limit"
        );
        let (folder_reserve, data_reserve) = if flags & 4 != 0 {
            let reserve = read::<4>(source)?;
            source.seek(SeekFrom::Current(i64::from(u16_at(&reserve, 0))))?;
            (i64::from(reserve[2]), usize::from(reserve[3]))
        } else {
            (0, 0)
        };
        let previous = read_link(source, table, flags & 1 != 0)?;
        let next = read_link(source, table, flags & 2 != 0)?;
        ensure!(
            source.stream_position()? + folder_count as u64 * (8 + folder_reserve as u64) <= table
                && table <= length,
            "Invalid CAB file table offset"
        );
        Ok(Self {
            id: u16_at(&header, 32),
            index: u16_at(&header, 34),
            table,
            folder_count,
            member_count,
            folder_reserve,
            data_reserve,
            previous,
            next,
        })
    }

    fn read_folders(
        &self,
        source: &mut ArchiveSource,
        tables: &mut Tables,
    ) -> Result<(Vec<Folder>, Vec<(u64, usize, usize)>)> {
        let mut folders = Vec::with_capacity(self.folder_count);
        let mut locations = Vec::new();
        for index in 0..self.folder_count {
            let record = read::<8>(source)?;
            source.seek(SeekFrom::Current(self.folder_reserve))?;
            let method = u16_at(&record, 6);
            validate_method(method)?;
            let blocks = usize::from(u16_at(&record, 4));
            tables.blocks += blocks;
            ensure!(tables.blocks <= BLOCK_LIMIT, "CAB block limit exceeded");
            if blocks != 0 {
                locations.push((u64::from(u32_at(&record, 0)), blocks, index));
            }
            folders.push(Folder {
                method,
                blocks: Vec::new(),
                members: Vec::new(),
            });
        }
        locations.sort_unstable();
        Ok((folders, locations))
    }

    fn read_members(
        &self,
        source: &mut ArchiveSource,
        folders: &mut [Folder],
        file_end: u64,
    ) -> Result<()> {
        ensure!(
            (self.table..=source.length()).contains(&file_end),
            "Invalid CAB data offset"
        );
        source.seek(SeekFrom::Start(self.table))?;
        for _ in 0..self.member_count {
            let (folder, member) = Member::read(source, file_end, self.folder_count)?;
            folders
                .get_mut(folder)
                .context("Invalid CAB folder index")?
                .members
                .push(member);
        }
        Ok(())
    }

    fn read_blocks(
        &self,
        source: &mut ArchiveSource,
        location: (u64, usize, usize),
        limit: u64,
    ) -> Result<Vec<Block>> {
        let (mut offset, count, _) = location;
        ensure!(
            offset + count as u64 * (9 + self.data_reserve as u64) <= limit,
            "Overlapping or truncated CAB blocks"
        );
        let mut blocks = Vec::new();
        for index in 0..count {
            source.seek(SeekFrom::Start(offset))?;
            let header = read::<8>(&mut (&mut *source).take(limit - offset))
                .context("Truncated CAB block")?;
            let packed = usize::from(u16_at(&header, 4));
            let plain = usize::from(u16_at(&header, 6));
            ensure!(
                (1..=PACKED_LIMIT).contains(&packed)
                    && plain <= FRAME
                    && (plain != 0 || (self.next.is_some() && index + 1 == count)),
                "Invalid CAB block size"
            );
            let data = offset + 8;
            offset = data + (self.data_reserve + packed) as u64;
            ensure!(offset <= limit, "Truncated CAB block payload");
            blocks.push(Block {
                part: 0,
                offset: data,
                packed,
                plain,
                reserved: self.data_reserve,
                checksum: u32_at(&header, 0),
            });
        }
        Ok(blocks)
    }
}

impl Part {
    pub(super) fn read(mut source: ArchiveSource, tables: &mut Tables) -> Result<Self> {
        let header = Header::read(&mut source, tables)?;
        let (mut folders, locations) = header.read_folders(&mut source, tables)?;
        let length = source.length();
        header.read_members(
            &mut source,
            &mut folders,
            locations.first().map_or(length, |&(start, _, _)| start),
        )?;
        for (index, &location) in locations.iter().enumerate() {
            let limit = locations
                .get(index + 1)
                .map_or(length, |&(start, _, _)| start.min(length));
            folders[location.2].blocks = header.read_blocks(&mut source, location, limit)?;
        }
        Ok(Self {
            source,
            id: header.id,
            index: header.index,
            previous: header.previous,
            next: header.next,
            folders,
        })
    }
}

impl Member {
    fn read(source: &mut ArchiveSource, file_end: u64, count: usize) -> Result<(usize, Self)> {
        ensure!(
            source.stream_position()? + 17 <= file_end,
            "Truncated CAB member table"
        );
        let record = read::<16>(source)?;
        let continuation = u16_at(&record, 8);
        let (folder, continuation) = match continuation {
            BOTH if count != 1 => {
                bail!("CAB member continues in both directions across multiple folders")
            }
            FROM_PREVIOUS | BOTH => (0, continuation),
            TO_NEXT => (count.checked_sub(1).context("Missing CAB folder")?, TO_NEXT),
            index => (usize::from(index), 0),
        };
        let attributes = u16_at(&record, 14);
        ensure!(
            attributes & 0x10 == 0,
            "CAB directory records are unsupported"
        );
        let name = read_name(source, file_end)?;
        ensure!(!name.is_empty(), "Empty CAB member name");
        let name = if attributes & 0x80 != 0 {
            String::from_utf8(name)?
        } else {
            name.into_iter().map(char::from).collect()
        };
        Ok((
            folder,
            Self {
                name,
                size: u64::from(u32_at(&record, 0)),
                offset: u64::from(u32_at(&record, 4)),
                date: u16_at(&record, 10),
                time: u16_at(&record, 12),
                attributes,
                continuation,
            },
        ))
    }
}

fn read_link(source: &mut ArchiveSource, table: u64, present: bool) -> Result<Option<String>> {
    if !present {
        return Ok(None);
    }
    let bytes = read_name(source, table)?;
    read_name(source, table)?;
    let name = String::from_utf8(bytes)?;
    ensure!(
        !["", ".", ".."].contains(&name.as_str())
            && !name.contains(['/', '\\', ':'])
            && !name.chars().any(char::is_control),
        "Invalid CAB neighbor filename"
    );
    Ok(Some(name))
}

impl Folder {
    pub(super) fn continues(&self, marker: u16) -> bool {
        self.members.iter().any(|member| member.continues(marker))
    }

    pub(super) fn validate_frames(&self) -> Result<u64> {
        let mut packed = 0;
        let mut plain = 0;
        for (index, block) in self.blocks.iter().enumerate() {
            packed += block.packed;
            ensure!(packed <= PACKED_LIMIT, "CAB frame exceeds the packed limit");
            if block.plain == 0 {
                ensure!(
                    self.blocks
                        .get(index + 1)
                        .is_some_and(|next| next.part == block.part + 1),
                    "Incomplete split CAB block"
                );
                continue;
            }
            ensure!(
                self.method != 0 || packed == block.plain,
                "Invalid stored CAB block size"
            );
            ensure!(
                self.method & 15 != 2 || block.plain == FRAME || index + 1 == self.blocks.len(),
                "Unexpected short Quantum frame"
            );
            plain += block.plain as u64;
            packed = 0;
        }
        Ok(plain)
    }
}

fn read_name(source: &mut ArchiveSource, end: u64) -> Result<Vec<u8>> {
    let limit = end.saturating_sub(source.stream_position()?).min(256);
    let mut name = Vec::new();
    for _ in 0..limit {
        let [byte] = read(source)?;
        if byte == 0 {
            return Ok(name);
        }
        name.push(byte);
    }
    bail!("CAB name is too long or truncated");
}

fn read<const N: usize>(source: &mut impl Read) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    source.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn u16_at(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes(b[i..i + 2].try_into().unwrap())
}

pub(super) fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}
