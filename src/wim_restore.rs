use crate::{
    EntryKind, ExtractionControl, ExtractionWriter, Selection, safe_path, wim_image::WimArchive,
};
use anyhow::{Context, Result, ensure};
use burnout_wim::{Dentry, ExtraStream, sha1::Digest};
use std::{
    cmp::Reverse,
    collections::HashMap,
    fs::{self, FileTimes, OpenOptions},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub(crate) struct RestoreEntry {
    index: usize,
    image: usize,
    link_group: u64,
    hash: Option<Digest>,
    streams: Vec<ExtraStream>,
    #[cfg(windows)]
    created: u64,
    accessed: u64,
    modified: u64,
}

impl RestoreEntry {
    pub(crate) fn new(index: usize, image: usize, entry: &Dentry) -> Self {
        Self {
            index,
            image,
            link_group: entry.hard_link_group,
            hash: entry.data_hash().copied(),
            streams: entry
                .streams
                .iter()
                .filter(|stream| !stream.name.is_empty())
                .cloned()
                .collect(),
            #[cfg(windows)]
            created: entry.creation_time,
            accessed: entry.last_access_time,
            modified: entry.last_write_time,
        }
    }
}

pub(crate) fn restore(
    archive: &mut WimArchive,
    staging: &Path,
    selection: &Selection,
    flat: bool,
    named_streams: bool,
    control: &ExtractionControl,
) -> Result<()> {
    let mut links = HashMap::<(usize, u64), (PathBuf, Option<Digest>, Vec<ExtraStream>)>::new();
    let mut times = Vec::new();
    for mut record in std::mem::take(&mut archive.restore) {
        control.check_cancelled()?;
        let entry = &archive.entries[record.index];
        let relative = safe_path(&entry.name)?;
        if !selection.matches(&relative) || (flat && entry.kind == EntryKind::Directory) {
            continue;
        }
        let destination = if flat {
            staging.join(
                relative
                    .file_name()
                    .context("Missing WIM member filename")?,
            )
        } else {
            staging.join(relative)
        };

        let hard_link = entry.kind == EntryKind::File && record.link_group != 0;
        let group = (record.image, record.link_group);
        if hard_link && let Some((target, hash, streams)) = links.get(&group) {
            ensure!(
                record.hash == *hash && record.streams == *streams,
                "Conflicting WIM hard-link data for {}",
                destination.display()
            );
            let scratch = tempfile::tempdir_in(staging)?;
            let link = scratch.path().join("link");
            fs::hard_link(target, &link)
                .with_context(|| format!("Restore WIM hard link {}", destination.display()))?;
            fs::rename(link, &destination)?;
            continue;
        }

        if named_streams {
            for stream in &record.streams {
                control.check_cancelled()?;
                ensure!(
                    stream.name.encode_utf16().count() <= 255
                        && !stream.name.ends_with(['.', ' '])
                        && !stream
                            .name
                            .chars()
                            .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c)),
                    "Invalid NTFS stream name"
                );
                let mut stream_path = destination.as_os_str().to_owned();
                stream_path.push(":");
                stream_path.push(&stream.name);
                stream_path.push(":$DATA");
                let file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(stream_path)
                    .with_context(|| format!("Restore NTFS stream on {}", destination.display()))?;
                if stream.hash != [0; 20] {
                    let mut output = ExtractionWriter {
                        file: BufWriter::new(file),
                        control: control.clone(),
                    };
                    archive.copy_edit_blob(&stream.hash, &mut output)?;
                    output.flush()?;
                }
            }
        }
        if hard_link {
            links.insert(
                group,
                (
                    destination.clone(),
                    record.hash,
                    std::mem::take(&mut record.streams),
                ),
            );
        }
        times.push((destination, record));
    }
    times.sort_by_key(|(path, _)| Reverse(path.components().count()));
    for (path, record) in times {
        control.check_cancelled()?;
        restore_times(&path, &record)
            .with_context(|| format!("Restore WIM timestamps for {}", path.display()))?;
    }
    Ok(())
}

fn restore_times(path: &Path, record: &RestoreEntry) -> Result<()> {
    let mut times = FileTimes::new();
    if let Some(time) = system_time(record.accessed) {
        times = times.set_accessed(time);
    }
    if let Some(time) = system_time(record.modified) {
        times = times.set_modified(time);
    }
    #[cfg(windows)]
    let file = {
        use std::os::windows::fs::{FileTimesExt, OpenOptionsExt};
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_WRITE_ATTRIBUTES,
        };
        if let Some(time) = system_time(record.created) {
            times = times.set_created(time);
        }
        OpenOptions::new()
            .access_mode(FILE_WRITE_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?
    };
    #[cfg(not(windows))]
    let file = fs::File::open(path)?;
    file.set_times(times)?;
    Ok(())
}

fn system_time(ticks: u64) -> Option<SystemTime> {
    const EPOCH: u64 = 116_444_736_000_000_000;
    const SECOND: u64 = 10_000_000;
    if ticks == 0 {
        return None;
    }
    let offset = ticks.abs_diff(EPOCH);
    let duration = Duration::new(offset / SECOND, (offset % SECOND) as u32 * 100);
    if ticks >= EPOCH {
        UNIX_EPOCH.checked_add(duration)
    } else {
        UNIX_EPOCH.checked_sub(duration)
    }
}
