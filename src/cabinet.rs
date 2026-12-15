use std::{
    collections::HashSet,
    io::{Read, Seek, SeekFrom},
};

use crate::{ArchiveSource, Entry, EntryKind};
use anyhow::{Context, Result, ensure};

pub(super) struct CabinetArchive {
    reader: cab::Cabinet<ArchiveSource>,
    pub(super) entries: Vec<Entry>,
}

impl CabinetArchive {
    pub(super) fn open(mut source: ArchiveSource) -> Result<Self> {
        let length = source.length();
        preflight(&mut source, length).context("Validate CAB layout")?;
        source.seek(SeekFrom::Start(0))?;
        let reader = cab::Cabinet::new(source).context("Read CAB file table")?;
        let mut entries = Vec::new();
        let mut names = HashSet::new();
        for folder in reader.folder_entries() {
            for item in folder.file_entries() {
                let name = item.name().to_owned();
                ensure!(names.insert(name.clone()), "Duplicate CAB entry: {name:?}");
                entries.push(Entry {
                    name,
                    kind: EntryKind::File,
                    size: u64::from(item.uncompressed_size()),
                    has_stream: true,
                    metadata: Default::default(),
                });
            }
        }
        Ok(Self { reader, entries })
    }

    pub(super) fn process(
        &mut self,
        mut visit: impl FnMut(&Entry, &mut dyn Read) -> Result<()>,
    ) -> Result<usize> {
        for entry in &self.entries {
            if entry.size == 0 {
                visit(entry, &mut std::io::empty())?;
                continue;
            }
            let mut file = self
                .reader
                .read_file(&entry.name)
                .with_context(|| format!("Open CAB entry {:?}", entry.name))?;
            let mut limited = (&mut file).take(entry.size);
            visit(entry, &mut limited)?;
            ensure!(
                limited.limit() == 0,
                "Truncated CAB entry: {:?}",
                entry.name
            );
        }
        Ok(self.entries.len())
    }
}

fn preflight(source: &mut (impl Read + Seek), length: u64) -> Result<()> {
    let mut header = [0; 36];
    source.read_exact(&mut header)?;
    ensure!(&header[..4] == b"MSCF", "Unknown CAB signature");
    ensure!(
        u32_at(&header, 8) == length,
        "CAB length does not match its header"
    );
    let flags = u16_at(&header, 30);
    ensure!(
        flags & 3 == 0 && u16_at(&header, 34) == 0,
        "Native spanned CAB sets are not supported"
    );
    ensure!(flags & !7 == 0, "Unknown CAB header flags");
    let folders = usize::from(u16_at(&header, 26));
    let files = usize::from(u16_at(&header, 28));
    let table = u32_at(&header, 16);
    let (folder_reserve, data_reserve) = if flags & 4 != 0 {
        let mut reserve = [0; 4];
        source.read_exact(&mut reserve)?;
        source.seek(SeekFrom::Current(i64::from(u16_at(&reserve, 0))))?;
        (i64::from(reserve[2]), u64::from(reserve[3]))
    } else {
        (0, 0)
    };
    ensure!(
        source.stream_position()? + folders as u64 * (8 + folder_reserve as u64) <= table
            && table <= length,
        "Invalid CAB file table offset"
    );
    let mut layouts = Vec::with_capacity(folders);
    for _ in 0..folders {
        let mut folder = [0; 8];
        source.read_exact(&mut folder)?;
        source.seek(SeekFrom::Current(folder_reserve))?;
        layouts.push((
            u32_at(&folder, 0),
            u16_at(&folder, 4),
            u16_at(&folder, 6) & 15,
        ));
    }

    let max_total_blocks = 1_000_000;
    let mut num_blocks = 0usize;
    let mut ranges = Vec::with_capacity(folders);
    let mut capacities = Vec::with_capacity(folders);
    for (start, blocks, method) in layouts {
        ensure!(
            matches!(method, 0 | 1 | 3),
            "Unsupported CAB compression method: {method}"
        );
        if blocks == 0 {
            capacities.push((0, false));
            continue;
        }
        num_blocks += usize::from(blocks);
        ensure!(
            num_blocks <= max_total_blocks,
            "CAB data block limit exceeded"
        );
        ensure!(
            start >= table && start < length,
            "Invalid CAB folder data offset"
        );
        let mut end = start;
        let mut capacity = 0;
        for _ in 0..blocks {
            ensure!(end + 8 + data_reserve <= length, "Truncated CAB data block");
            source.seek(SeekFrom::Start(end))?;
            let mut block = [0; 8];
            source.read_exact(&mut block)?;
            let packed = u64::from(u16_at(&block, 4));
            let plain = u64::from(u16_at(&block, 6));
            ensure!(
                plain > 0 && plain <= 32 * 1024 && packed > 0 && (method != 0 || packed == plain),
                "Invalid CAB block size or unsupported split block"
            );
            capacity += plain;
            end += 8 + data_reserve + packed;
            ensure!(end <= length, "Truncated CAB block payload");
        }
        ranges.push((start, end));
        capacities.push((capacity, true));
    }
    ranges.sort_unstable();
    ensure!(
        ranges.windows(2).all(|p| p[0].1 <= p[1].0),
        "Overlapping CAB folder data"
    );
    let file_end = ranges.first().map_or(length, |(start, _)| *start);
    source.seek(SeekFrom::Start(table))?;
    // The library replays earlier blocks for each member in a compressed folder.
    let mut work = 0;
    for _ in 0..files {
        ensure!(
            source.stream_position()? + 17 <= file_end,
            "Truncated CAB member table"
        );
        let mut record = [0; 16];
        source.read_exact(&mut record)?;
        let end = u32_at(&record, 0) + u32_at(&record, 4);
        let index = usize::from(u16_at(&record, 8));
        let (capacity, has_block) = *capacities
            .get(index)
            .context("Invalid or spanned CAB folder index")?;
        ensure!(
            end <= capacity && (has_block || end == 0),
            "CAB member extends past its folder"
        );
        ensure!(
            u16_at(&record, 14) & 0x10 == 0,
            "CAB directory entries are not supported"
        );
        work += end;
        ensure!(work <= 32_u64 << 30, "CAB decode-work limit exceeded");
        let limit = (file_end - source.stream_position()?).min(256);
        let mut terminated = false;
        for _ in 0..limit {
            let mut byte = [0];
            source.read_exact(&mut byte)?;
            if byte[0] == 0 {
                terminated = true;
                break;
            }
        }
        ensure!(terminated, "CAB member name is too long or incomplete");
    }
    Ok(())
}

fn u16_at(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes(b[i..i + 2].try_into().unwrap())
}

fn u32_at(b: &[u8], i: usize) -> u64 {
    u64::from(u32::from_le_bytes(b[i..i + 4].try_into().unwrap()))
}
