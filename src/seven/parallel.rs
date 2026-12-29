use super::{compression, write_independent};
use crate::{InputEntry, archive_inputs::ArchiveSources};
use anyhow::{Result, anyhow};
use sevenz_rust2::{
    Archive, ArchiveWriter, EncoderConfiguration, EncoderMethod, Password,
    encoder_options::{EncoderOptions, Lzma2Options},
};
use std::io::{self, Cursor, Seek, Write};
use std::thread;

const MIB: u64 = 1024 * 1024;
const BATCH_BYTES: u64 = 128 * MIB;
const LARGE_MEMBER: u64 = 32 * MIB;
// shortcut: cap loose-file workers at eight, revisit with a worker sweep on higher-core hardware.
const LOOSE_FILE_WORKER_CAP: usize = 8;
const ENCODER_BUDGET_KIB: usize = 512 * 1024;

#[derive(Clone, Copy)]
struct Workers {
    count: usize,
    chunk_bytes: u64,
}

impl Workers {
    fn for_cpu(level: u32, logical_cpus: usize) -> Self {
        let model = Lzma2Options::from_level(level);
        let encoder_kib = model.encoder_memory_kib() as usize;
        let chunk_bytes =
            (4 * MIB).max(u64::from(EncoderOptions::Lzma2(model).get_lzma_dict_size()));
        // Budget the codec model and queued input/output chunks per worker.
        let worker_kib = encoder_kib + 4 * (chunk_bytes / 1024) as usize;
        let count = logical_cpus
            .saturating_sub(2)
            .min(ENCODER_BUDGET_KIB / worker_kib)
            .max(1);
        Self { count, chunk_bytes }
    }

    fn method(self, level: u32, size: u64) -> EncoderConfiguration {
        let threads = size.div_ceil(self.chunk_bytes).min(self.count as u64) as u32;
        if threads <= 1 {
            return compression(Some(level));
        }
        EncoderConfiguration::new(EncoderMethod::LZMA2).with_options(EncoderOptions::Lzma2(
            Lzma2Options::from_level_mt(level, threads, self.chunk_bytes),
        ))
    }
}

pub(super) fn write(
    sources: ArchiveSources<'_>,
    writer: &mut ArchiveWriter<impl Write + Seek>,
    level: u32,
) -> Result<()> {
    let workers = Workers::for_cpu(
        level,
        thread::available_parallelism().map_or(1, usize::from),
    );
    if workers.count == 1 || cfg!(any(target_os = "ios", target_os = "android")) {
        return write_independent(sources, writer, None, Some(level));
    }
    let file_workers = workers.count.min(LOOSE_FILE_WORKER_CAP);
    let mut remaining = sources.entries;
    while let Some(first) = remaining.first() {
        let (count, bytes) = batch_size(remaining, file_workers);
        let (entries, next) = remaining.split_at(count.max(1));
        let inputs = ArchiveSources { entries, ..sources };
        if count > 1 && bytes >= MIB {
            write_batch(inputs, writer, level, file_workers)?;
        } else {
            let method = workers.method(level, if count == 0 { first.size } else { 0 });
            writer.set_content_methods(vec![method]);
            write_independent(inputs, writer, None, Some(level))?;
        }
        remaining = next;
    }
    Ok(())
}

fn batch_size(items: &[InputEntry], workers: usize) -> (usize, u64) {
    let mut bytes = 0;
    for (count, item) in items.iter().take(workers * 24).enumerate() {
        let size = if item.directory { 0 } else { item.size };
        if size >= LARGE_MEMBER || size > BATCH_BYTES - bytes {
            return (count, bytes);
        }
        bytes += size;
    }
    (items.len().min(workers * 24), bytes)
}

fn write_batch(
    sources: ArchiveSources<'_>,
    writer: &mut ArchiveWriter<impl Write + Seek>,
    level: u32,
    workers: usize,
) -> Result<()> {
    thread::scope(|scope| {
        let jobs = worker_groups(sources.entries, workers)
            .map(|entries| {
                scope.spawn(move || encode_batch(ArchiveSources { entries, ..sources }, level))
            })
            .collect::<Vec<_>>();
        jobs.into_iter().fold(Ok(()), |result, job| {
            let encoded = job
                .join()
                .map_err(|_| anyhow!("7z compression worker stopped"));
            result.and_then(|()| append_batch(writer, encoded??))
        })
    })
}

fn worker_groups(entries: &[InputEntry], workers: usize) -> impl Iterator<Item = &[InputEntry]> {
    let weight = |entry: &InputEntry| entry.size.max(64 * 1024) * u64::from(!entry.directory);
    let target = entries
        .iter()
        .map(weight)
        .sum::<u64>()
        .div_ceil(workers as u64)
        .max(1);
    let mut offset = 0;
    // Assign each member by its midpoint in the batch's cumulative weight.
    let lane = move |midpoint: u64| midpoint.saturating_sub(1) / target;
    entries.chunk_by(move |left, right| {
        let left_midpoint = offset + weight(left) / 2;
        offset += weight(left);
        lane(left_midpoint) == lane(offset + weight(right) / 2)
    })
}

fn encode_batch(sources: ArchiveSources<'_>, level: u32) -> Result<Cursor<Vec<u8>>> {
    let mut writer = ArchiveWriter::new(Cursor::new(Vec::new()))?;
    writer.set_content_methods(vec![compression(Some(level))]);
    write_independent(sources, &mut writer, None, Some(level))?;
    Ok(writer.finish()?)
}

fn append_batch(
    writer: &mut ArchiveWriter<impl Write + Seek>,
    mut source: Cursor<Vec<u8>>,
) -> Result<()> {
    let archive = Archive::read(&mut source, &Password::empty())?;
    for (entry, block) in archive
        .files
        .iter()
        .zip(&archive.stream_map.file_block_index)
    {
        if let Some(index) = block.filter(|_| entry.has_stream) {
            writer.push_raw_block(&archive, index, &mut source, |entry| entry.name.clone())?;
        } else {
            writer.push_archive_entry::<io::Empty>(entry.clone(), None)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{InputPaths, seven::SevenArchive};
    use std::fs;

    #[test]
    fn default_encoder_uses_multiple_workers_with_cpu_headroom() {
        let workers = Workers::for_cpu(3, 16);
        assert!((2..=14).contains(&workers.count));
        assert_eq!(Workers::for_cpu(3, 2).count, 1);
        assert!(Workers::for_cpu(9, 16).count <= workers.count);
    }

    #[test]
    fn groups_keep_uneven_members_in_order_within_worker_cap() {
        let entries = [6, 6, 0, 16, 16, 0].map(|mib| InputEntry {
            size: mib * MIB,
            directory: mib == 0,
            name: String::new(),
            path: Default::default(),
            symlink: false,
            modified: None,
        });
        let groups: Vec<_> = worker_groups(&entries, 3).map(<[_]>::len).collect();
        assert_eq!(groups, [3, 1, 2]);
        assert_eq!(worker_groups(&entries, 1).count(), 1);
        assert_eq!(worker_groups(&entries[..0], 3).count(), 0);
    }

    #[test]
    fn parallel_batch_preserves_members() -> Result<()> {
        let root = tempfile::tempdir()?;
        let input = root.path().join("input");
        fs::create_dir_all(input.join("folder"))?;
        fs::write(input.join("Ünicode"), vec![7; MIB as usize])?;
        fs::write(input.join("folder").join("data"), vec![19; MIB as usize])?;
        fs::write(input.join("empty"), [])?;

        let entries = InputPaths::Basenames(&[input]).entries(false)?;
        let sources = ArchiveSources {
            entries: &entries,
            progress: None,
        };
        let mut writer = ArchiveWriter::new(Cursor::new(Vec::new()))?;
        write_batch(sources, &mut writer, 3, 3)?;
        let mut reader = SevenArchive::open(writer.finish()?, None)?;
        let names: Vec<_> = reader.members().iter().map(|entry| entry.name()).collect();
        assert_eq!(
            names,
            entries
                .iter()
                .map(|entry| entry.name.as_str())
                .collect::<Vec<_>>()
        );
        let count = reader.visit_members(|entry, data| {
            let original = entries
                .iter()
                .find(|item| item.name == entry.name())
                .unwrap();
            assert_eq!(entry.is_directory, original.directory);
            assert_eq!(
                entry.last_modified_date,
                super::super::entry_for_input(original).last_modified_date
            );
            let mut actual = Vec::new();
            data.read_to_end(&mut actual)?;
            if original.directory {
                assert!(actual.is_empty());
            } else {
                assert_eq!(actual, fs::read(&original.path)?);
            }
            Ok(())
        })?;
        assert_eq!(count, entries.len());
        Ok(())
    }
}
