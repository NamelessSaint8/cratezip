use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    fs,
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

use crate::{ArchiveSource, Entry, EntryKind, split::parent_dir};
use anyhow::{Context, Result, bail, ensure};
use compcol::Decoder as _;
use lzxd::WindowSize;
use miniz_oxide::inflate::{
    TINFLStatus,
    core::{DecompressorOxide, decompress, inflate_flags},
};

const FRAME: usize = 32 * 1024;
const PACKED_LIMIT: usize = FRAME + 6144;
const WORK_LIMIT: u64 = 32 << 30;
const BLOCK_LIMIT: usize = 1_000_000;
const MEMBER_LIMIT: usize = 262_144;
const PART_LIMIT: usize = 256;
const FROM_PREVIOUS: u16 = 0xfffd;
const TO_NEXT: u16 = 0xfffe;
const BOTH: u16 = 0xffff;

pub(super) struct CabinetArchive {
    parts: Vec<ArchiveSource>,
    folders: Vec<Folder>,
    pub(super) entries: Vec<Entry>,
}

struct Part {
    source: ArchiveSource,
    id: u16,
    index: u16,
    previous: Option<String>,
    next: Option<String>,
    folders: Vec<Folder>,
}

#[derive(Default)]
struct Tables {
    folders: usize,
    members: usize,
    blocks: usize,
}

struct Folder {
    method: u16,
    blocks: Vec<Block>,
    members: Vec<Member>,
}

#[derive(Clone, Copy)]
struct Block {
    part: usize,
    offset: u64,
    packed: usize,
    plain: usize,
    reserved: usize,
    checksum: u32,
}

#[derive(PartialEq, Eq)]
struct Member {
    name: String,
    size: u64,
    offset: u64,
    date: u16,
    time: u16,
    attributes: u16,
    continuation: u16,
}

impl Member {
    fn entry(&self) -> Entry {
        Entry {
            name: self.name.clone(),
            kind: EntryKind::File,
            size: self.size,
            has_stream: true,
            metadata: Default::default(),
        }
    }
}

impl CabinetArchive {
    pub(super) fn open(source: ArchiveSource, path: &Path) -> Result<(Self, usize, u64)> {
        let physical = source.volume_count();
        let mut tables = Tables::default();
        let selected = Part::read(source, &mut tables).context("Validate CAB layout")?;
        let mut parts = VecDeque::from([(path.to_owned(), selected)]);
        let mut paths = HashSet::from([fs::canonicalize(path)?]);
        for previous in [true, false] {
            loop {
                let (current_path, part) = if previous {
                    &parts[0]
                } else {
                    &parts[parts.len() - 1]
                };
                let link = if previous { &part.previous } else { &part.next };
                let Some(link) = link else { break };
                ensure!(
                    physical == 1,
                    "Cannot combine native CAB and byte-split volumes"
                );
                ensure!(parts.len() < PART_LIMIT, "CAB set exceeds the volume limit");
                let neighbor_path = neighbor(parent_dir(current_path), link)?;
                ensure!(
                    paths.insert(fs::canonicalize(&neighbor_path)?),
                    "Cyclic CAB set"
                );
                let neighbor = Part::read(ArchiveSource::open(&neighbor_path)?, &mut tables)?;
                let (left_path, left, right_path, right) = if previous {
                    (&neighbor_path, &neighbor, current_path, part)
                } else {
                    (current_path, part, &neighbor_path, &neighbor)
                };
                ensure!(
                    left.id == right.id
                        && left.index.checked_add(1) == Some(right.index)
                        && names_file(left.next.as_deref(), right_path)
                        && names_file(right.previous.as_deref(), left_path),
                    "CAB neighbor does not belong to the selected set"
                );
                if previous {
                    parts.push_front((neighbor_path, neighbor));
                } else {
                    parts.push_back((neighbor_path, neighbor));
                }
            }
        }
        ensure!(parts[0].1.index == 0, "Missing initial CAB volume");

        let volume_count = parts.len().max(physical);
        let packed = parts.iter().map(|(_, part)| part.source.length()).sum();
        let mut readers = Vec::with_capacity(parts.len());
        let mut folders: Vec<Folder> = Vec::new();
        for (_, mut part) in parts {
            let source_index = readers.len();
            for block in part
                .folders
                .iter_mut()
                .flat_map(|folder| &mut folder.blocks)
            {
                block.part = source_index;
            }
            let left = folders.last_mut();
            let continued = left.as_ref().is_some_and(|folder| to_next(folder));
            ensure!(
                continued == part.folders.first().is_some_and(from_previous),
                "CAB folder continuation does not match"
            );
            if continued {
                merge(
                    left.context("Missing preceding CAB folder")?,
                    part.folders.remove(0),
                )?;
            }
            folders.extend(part.folders);
            readers.push(part.source);
        }

        let mut names = HashSet::new();
        let mut entries = Vec::new();
        let mut work = 0;
        for folder in &mut folders {
            ensure!(
                !from_previous(folder) && !to_next(folder),
                "Incomplete CAB folder"
            );
            let capacity = folder.validate_frames()?;
            work += capacity;
            folder.members.sort_by_key(|member| member.offset);
            let mut position = 0;
            for member in &folder.members {
                let end = member.offset + member.size;
                ensure!(end <= capacity, "CAB member extends past its folder");
                if member.offset < position && member.size != 0 {
                    work += position;
                }
                position = end;
                ensure!(work <= WORK_LIMIT, "CAB decode-work limit exceeded");
                ensure!(
                    names.insert(member.name.replace('\\', "/").to_ascii_lowercase()),
                    "Duplicate CAB entry: {:?}",
                    member.name
                );
                entries.push(member.entry());
            }
        }
        Ok((
            Self {
                parts: readers,
                folders,
                entries,
            },
            volume_count,
            packed,
        ))
    }

    pub(super) fn process(
        &mut self,
        mut visit: impl FnMut(&Entry, &mut dyn Read) -> Result<()>,
    ) -> Result<usize> {
        for folder in &self.folders {
            let mut stream = FolderStream::new(&mut self.parts, folder)?;
            for member in &folder.members {
                let entry = member.entry();
                if member.size == 0 {
                    visit(&entry, &mut io::empty())?;
                    continue;
                }
                if stream.position > member.offset {
                    stream = FolderStream::new(stream.parts, folder)?;
                }
                let skip = member.offset - stream.position;
                ensure!(
                    io::copy(&mut (&mut stream).take(skip), &mut io::sink())? == skip,
                    "Truncated CAB folder"
                );
                let mut limited = (&mut stream).take(member.size);
                visit(&entry, &mut limited)?;
                ensure!(
                    limited.limit() == 0,
                    "Truncated CAB entry: {:?}",
                    member.name
                );
            }
            io::copy(&mut stream, &mut io::sink())?;
        }
        Ok(self.entries.len())
    }
}

impl Part {
    fn read(mut source: ArchiveSource, tables: &mut Tables) -> Result<Self> {
        let length = source.length();
        source.rewind()?;
        let header = read::<36>(&mut source)?;
        ensure!(
            &header[..4] == b"MSCF" && u64::from(u32_at(&header, 8)) == length,
            "Invalid CAB header or size"
        );
        ensure!(header[24..26] == [3, 1], "Unsupported CAB version");
        let flags = u16_at(&header, 30);
        ensure!(flags & !7 == 0, "Unknown CAB header flags");
        let table = u64::from(u32_at(&header, 16));
        let count = usize::from(u16_at(&header, 26));
        let members = usize::from(u16_at(&header, 28));
        tables.folders += count;
        tables.members += members;
        ensure!(
            tables.folders <= MEMBER_LIMIT && tables.members <= MEMBER_LIMIT,
            "CAB set exceeds the folder or member limit"
        );
        let (folder_reserve, data_reserve) = if flags & 4 != 0 {
            let reserve = read::<4>(&mut source)?;
            source.seek(SeekFrom::Current(i64::from(u16_at(&reserve, 0))))?;
            (i64::from(reserve[2]), usize::from(reserve[3]))
        } else {
            (0, 0)
        };
        let mut link = |flag| -> Result<Option<String>> {
            if flags & flag == 0 {
                return Ok(None);
            }
            let bytes = read_name(&mut source, table)?;
            read_name(&mut source, table)?;
            let name = String::from_utf8(bytes)?;
            ensure!(
                !name.is_empty()
                    && name != "."
                    && name != ".."
                    && !name.contains(['/', '\\', ':'])
                    && !name.chars().any(char::is_control),
                "Invalid CAB neighbor filename"
            );
            Ok(Some(name))
        };
        let previous = link(1)?;
        let next = link(2)?;
        ensure!(
            source.stream_position()? + count as u64 * (8 + folder_reserve as u64) <= table
                && table <= length,
            "Invalid CAB file table offset"
        );
        let mut folders = Vec::with_capacity(count);
        let mut locations = Vec::new();
        for index in 0..count {
            let record = read::<8>(&mut source)?;
            source.seek(SeekFrom::Current(folder_reserve))?;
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
        let file_end = locations.first().map_or(length, |&(start, _, _)| start);
        ensure!(
            table <= file_end && file_end <= length,
            "Invalid CAB data offset"
        );
        source.seek(SeekFrom::Start(table))?;
        for _ in 0..members {
            ensure!(
                source.stream_position()? + 17 <= file_end,
                "Truncated CAB member table"
            );
            let record = read::<16>(&mut source)?;
            let continuation = u16_at(&record, 8);
            let folder = match continuation {
                BOTH if count != 1 => {
                    bail!("CAB member continues in both directions across multiple folders")
                }
                FROM_PREVIOUS | BOTH => 0,
                TO_NEXT => count.checked_sub(1).context("Missing CAB folder")?,
                index => usize::from(index),
            };
            let attributes = u16_at(&record, 14);
            ensure!(
                attributes & 0x10 == 0,
                "CAB directory records are unsupported"
            );
            let name = read_name(&mut source, file_end)?;
            ensure!(!name.is_empty(), "Empty CAB member name");
            let name = if attributes & 0x80 != 0 {
                String::from_utf8(name)?
            } else {
                name.into_iter().map(char::from).collect()
            };
            folders
                .get_mut(folder)
                .context("Invalid CAB folder index")?
                .members
                .push(Member {
                    name,
                    size: u64::from(u32_at(&record, 0)),
                    offset: u64::from(u32_at(&record, 4)),
                    date: u16_at(&record, 10),
                    time: u16_at(&record, 12),
                    attributes,
                    continuation: if continuation >= FROM_PREVIOUS {
                        continuation
                    } else {
                        0
                    },
                });
        }

        for (index, &(offset, count, folder)) in locations.iter().enumerate() {
            let limit = locations
                .get(index + 1)
                .map_or(length, |&(start, _, _)| start.min(length));
            let mut offset = offset;
            ensure!(
                offset + count as u64 * (9 + data_reserve as u64) <= limit,
                "Overlapping or truncated CAB blocks"
            );
            for block in 0..count {
                ensure!(
                    offset + 8 + data_reserve as u64 <= limit,
                    "Truncated CAB block"
                );
                source.seek(SeekFrom::Start(offset))?;
                let header = read::<8>(&mut source)?;
                let packed = usize::from(u16_at(&header, 4));
                let plain = usize::from(u16_at(&header, 6));
                ensure!(
                    (1..=PACKED_LIMIT).contains(&packed)
                        && plain <= FRAME
                        && (plain != 0 || (next.is_some() && block + 1 == count)),
                    "Invalid CAB block size"
                );
                let data = offset + 8;
                offset = data + (data_reserve + packed) as u64;
                ensure!(offset <= limit, "Truncated CAB block payload");
                folders[folder].blocks.push(Block {
                    part: 0,
                    offset: data,
                    packed,
                    plain,
                    reserved: data_reserve,
                    checksum: u32_at(&header, 0),
                });
            }
        }
        Ok(Self {
            source,
            id: u16_at(&header, 32),
            index: u16_at(&header, 34),
            previous,
            next,
            folders,
        })
    }
}

fn from_previous(folder: &Folder) -> bool {
    folder
        .members
        .iter()
        .any(|member| matches!(member.continuation, FROM_PREVIOUS | BOTH))
}

fn to_next(folder: &Folder) -> bool {
    folder
        .members
        .iter()
        .any(|member| matches!(member.continuation, TO_NEXT | BOTH))
}

fn merge(left: &mut Folder, right: Folder) -> Result<()> {
    ensure!(
        left.method == right.method,
        "CAB folder compression changed between volumes"
    );
    let pending: BTreeMap<_, _> = left
        .members
        .iter_mut()
        .filter(|member| matches!(member.continuation, TO_NEXT | BOTH))
        .map(|member| (member.name.clone(), member))
        .collect();
    let mut pending = pending;
    let mut new_members = Vec::new();
    for mut member in right.members {
        if matches!(member.continuation, FROM_PREVIOUS | BOTH) {
            let left = pending
                .remove(&member.name)
                .context("Missing continued CAB member")?;
            let continuation = if member.continuation == BOTH {
                TO_NEXT
            } else {
                0
            };
            member.continuation = left.continuation;
            ensure!(
                *left == member,
                "Continued CAB member metadata does not match"
            );
            left.continuation = continuation;
        } else {
            new_members.push(member);
        }
    }
    ensure!(pending.is_empty(), "Incomplete CAB member continuation");
    left.members.extend(new_members);
    left.blocks.extend(right.blocks);
    Ok(())
}

impl Folder {
    fn validate_frames(&self) -> Result<u64> {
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

fn validate_method(method: u16) -> Result<()> {
    match method & 15 {
        0 | 1 if method <= 1 => Ok(()),
        2 if (1..=7).contains(&((method >> 4) & 15)) && (10..=21).contains(&(method >> 8)) => {
            Ok(())
        }
        3 if lzx_window(method >> 8).is_some() => Ok(()),
        _ => bail!("Unsupported CAB compression method {method:#06x}"),
    }
}

fn lzx_window(bits: u16) -> Option<WindowSize> {
    [
        WindowSize::KB32,
        WindowSize::KB64,
        WindowSize::KB128,
        WindowSize::KB256,
        WindowSize::KB512,
        WindowSize::MB1,
        WindowSize::MB2,
        WindowSize::MB4,
        WindowSize::MB8,
        WindowSize::MB16,
        WindowSize::MB32,
    ]
    .get(usize::from(bits.checked_sub(15)?))
    .copied()
}

enum FolderDecoder {
    Store,
    MsZip(Vec<u8>),
    Quantum(Box<compcol::quantum::Decoder>),
    Lzx(Box<lzxd::Lzxd>),
}

struct FolderStream<'a> {
    parts: &'a mut [ArchiveSource],
    blocks: std::slice::Iter<'a, Block>,
    decoder: FolderDecoder,
    frame: Vec<u8>,
    cursor: usize,
    position: u64,
}

impl<'a> FolderStream<'a> {
    fn new(parts: &'a mut [ArchiveSource], folder: &'a Folder) -> Result<Self> {
        let decoder = match folder.method & 15 {
            0 => FolderDecoder::Store,
            1 => FolderDecoder::MsZip(Vec::new()),
            2 => FolderDecoder::Quantum(Box::new(
                compcol::quantum::Decoder::with_window_bits(u32::from(folder.method >> 8))
                    .map_err(|error| anyhow::anyhow!("Quantum parameters: {error:?}"))?,
            )),
            3 => FolderDecoder::Lzx(Box::new(lzxd::Lzxd::new(
                lzx_window(folder.method >> 8).context("Invalid LZX window")?,
            ))),
            _ => bail!("Unknown CAB compression"),
        };
        Ok(Self {
            parts,
            blocks: folder.blocks.iter(),
            decoder,
            frame: Vec::new(),
            cursor: 0,
            position: 0,
        })
    }

    fn load_frame(&mut self) -> Result<()> {
        self.frame.clear();
        self.cursor = 0;
        let mut packed = Vec::new();
        let mut payload = Vec::new();
        for block in self.blocks.by_ref() {
            let source = &mut self.parts[block.part];
            source.seek(SeekFrom::Start(block.offset))?;
            payload.resize(block.packed + block.reserved, 0);
            source.read_exact(&mut payload)?;
            if block.checksum != 0 {
                let size_word = ((block.plain as u32) << 16) | block.packed as u32;
                ensure!(
                    checksum(&payload) ^ size_word == block.checksum,
                    "CAB block checksum mismatch"
                );
            }
            packed.extend_from_slice(&payload[block.reserved..]);
            if block.plain == 0 {
                continue;
            }
            match &mut self.decoder {
                FolderDecoder::Store => self.frame.extend_from_slice(&packed),
                FolderDecoder::Lzx(decoder) => self
                    .frame
                    .extend_from_slice(decoder.decompress_next(&packed, block.plain)?),
                FolderDecoder::MsZip(history) => {
                    let input = packed
                        .strip_prefix(b"CK")
                        .context("Invalid MSZIP signature")?;
                    let prefix = history.len();
                    history.resize(prefix + block.plain, 0);
                    let (status, used, written) = decompress(
                        &mut DecompressorOxide::new(),
                        input,
                        history,
                        prefix,
                        inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF,
                    );
                    ensure!(
                        status == TINFLStatus::Done
                            && used == input.len()
                            && written == block.plain,
                        "Invalid MSZIP frame"
                    );
                    self.frame.extend_from_slice(&history[prefix..]);
                    if history.len() > FRAME {
                        history.drain(..history.len() - FRAME);
                    }
                }
                FolderDecoder::Quantum(decoder) => {
                    // The cabinet framing supplies a sentinel to the continuous Quantum stream.
                    if block.plain == FRAME {
                        packed.push(0xff);
                    }
                    self.frame.resize(block.plain, 0);
                    let (progress, _) = decoder
                        .decode(&packed, &mut self.frame)
                        .map_err(|error| anyhow::anyhow!("Invalid Quantum frame: {error:?}"))?;
                    let mut written = progress.written;
                    if written < block.plain && self.blocks.len() == 0 {
                        let (progress, _) =
                            decoder
                                .finish(&mut self.frame[written..])
                                .map_err(|error| {
                                    anyhow::anyhow!("Invalid final Quantum frame: {error:?}")
                                })?;
                        written += progress.written;
                    }
                    ensure!(
                        written == block.plain,
                        "Truncated Quantum frame at CAB offset {} ({written}/{} bytes)",
                        block.offset,
                        block.plain
                    );
                }
            }
            ensure!(self.frame.len() == block.plain, "CAB frame size mismatch");
            return Ok(());
        }
        ensure!(packed.is_empty(), "Unterminated CAB frame");
        Ok(())
    }
}

impl Read for FolderStream<'_> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if output.is_empty() {
            return Ok(0);
        }
        if self.cursor == self.frame.len() {
            self.load_frame().map_err(io::Error::other)?;
        }
        let count = output.len().min(self.frame.len() - self.cursor);
        output[..count].copy_from_slice(&self.frame[self.cursor..self.cursor + count]);
        self.cursor += count;
        self.position += count as u64;
        Ok(count)
    }
}

fn names_file(name: Option<&str>, path: &Path) -> bool {
    name.zip(path.file_name().and_then(|name| name.to_str()))
        .is_some_and(|(actual, expected)| actual.eq_ignore_ascii_case(expected))
}

fn neighbor(directory: &Path, name: &str) -> Result<PathBuf> {
    let mut found = None;
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if names_file(Some(name), &entry.path()) {
            ensure!(
                entry.file_type()?.is_file() && found.is_none(),
                "Invalid or ambiguous CAB volume {name:?}"
            );
            found = Some(entry.path());
        }
    }
    found.with_context(|| format!("Missing CAB volume {name:?}"))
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

fn checksum(bytes: &[u8]) -> u32 {
    let words = bytes.chunks_exact(4);
    let tail = words
        .remainder()
        .iter()
        .fold(0, |sum, byte| (sum << 8) | u32::from(*byte));
    words.fold(tail, |sum, word| sum ^ u32_at(word, 0))
}

fn read<const N: usize>(source: &mut impl Read) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    source.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn u16_at(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes(b[i..i + 2].try_into().unwrap())
}

fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}
