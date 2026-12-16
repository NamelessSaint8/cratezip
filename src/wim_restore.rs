use crate::{
    ArchiveReadOptions, EntryKind, ExtractionControl, ExtractionWriter, Selection,
    StagedExtraction, parent_dir, require_new_path, safe_path, wim_image::WimArchive, wim_links,
};
use anyhow::{Context, Result, ensure};
use burnout_wim::{Dentry, ExtraStream, sha1::Digest};
use std::{
    cmp::Reverse,
    collections::HashMap,
    ffi::OsString,
    fs::{self, FileTimes, OpenOptions},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub(crate) struct RestoreEntry {
    index: usize,
    image: usize,
    numbered: bool,
    link_group: u64,
    hash: Option<Digest>,
    streams: Vec<ExtraStream>,
    reparse_tag: Option<u32>,
    descriptor: Option<Arc<[u8]>>,
    #[cfg(windows)]
    created: u64,
    accessed: u64,
    modified: u64,
}

impl RestoreEntry {
    pub(crate) fn new(
        index: usize,
        image: usize,
        numbered: bool,
        entry: &Dentry,
        descriptor: Option<Arc<[u8]>>,
    ) -> Self {
        Self {
            index,
            image,
            numbered,
            link_group: entry.hard_link_group,
            hash: entry.data_hash().copied(),
            streams: entry
                .streams
                .iter()
                .filter(|stream| !stream.name.is_empty())
                .cloned()
                .collect(),
            reparse_tag: entry.reparse_tag,
            descriptor,
            #[cfg(windows)]
            created: entry.creation_time,
            accessed: entry.last_access_time,
            modified: entry.last_write_time,
        }
    }
}

pub(crate) fn restore(
    archive: &mut WimArchive,
    staging: &mut StagedExtraction,
    selection: &Selection,
    flat: bool,
    options: ArchiveReadOptions<'_>,
    control: &ExtractionControl,
) -> Result<()> {
    struct LinkGroup {
        target: PathBuf,
        hash: Option<Digest>,
        streams: Vec<ExtraStream>,
        descriptor: Option<Arc<[u8]>>,
    }
    let mut links = HashMap::<(usize, u64), LinkGroup>::new();
    let mut symlinks = Vec::new();
    let mut times = Vec::new();
    let root = staging.path();
    for mut record in std::mem::take(&mut archive.restore) {
        control.check_cancelled()?;
        let entry = &archive.entries[record.index];
        let relative = safe_path(&entry.name)?;
        if !selection.matches(&relative) || (flat && entry.kind == EntryKind::Directory) {
            continue;
        }
        let destination = if flat {
            root.join(
                relative
                    .file_name()
                    .context("Missing WIM member filename")?,
            )
        } else {
            root.join(&relative)
        };
        if entry.kind == EntryKind::Special {
            ensure!(
                options.wim_links && record.reparse_tag == Some(wim_links::SYMLINK_TAG),
                "Unsupported WIM reparse point at {}",
                destination.display()
            );
            let (image_root, member) = if record.numbered {
                let image = record.image.to_string();
                (root.join(&image), relative.strip_prefix(image)?)
            } else {
                (root.to_owned(), relative.as_path())
            };
            let hash = record.hash.context("Missing WIM symbolic link content")?;
            ensure!(
                archive.edit_blob_size(&hash)? <= wim_links::MAX_REPARSE_DATA,
                "WIM symbolic link data exceeds its limit"
            );
            let mut data = Vec::new();
            archive.copy_edit_blob(&hash, &mut data)?;
            let target = wim_links::decode(member, &data)?;
            require_new_path(&destination)?;
            // All targets must already resolve within the staged image before
            // any links are created. This also rules out link chains.
            let resolved =
                fs::canonicalize(parent_dir(&destination).join(&target)).with_context(|| {
                    format!(
                        "WIM symbolic link target is absent for {}",
                        destination.display()
                    )
                })?;
            ensure!(
                resolved.starts_with(fs::canonicalize(image_root)?),
                "WIM symbolic link target leaves its image"
            );
            symlinks.push((destination, target, resolved.is_dir(), record.descriptor));
            continue;
        }

        let hard_link = entry.kind == EntryKind::File && record.link_group != 0;
        let group = (record.image, record.link_group);
        if hard_link && let Some(existing) = links.get(&group) {
            ensure!(
                record.hash == existing.hash
                    && record.streams == existing.streams
                    && record.descriptor == existing.descriptor,
                "Conflicting WIM hard-link data for {}",
                destination.display()
            );
            let scratch = tempfile::tempdir_in(root)?;
            let link = scratch.path().join("link");
            fs::hard_link(&existing.target, &link)
                .with_context(|| format!("Restore WIM hard link {}", destination.display()))?;
            fs::rename(link, &destination)?;
            continue;
        }

        if options.wim_streams {
            for stream in &record.streams {
                control.check_cancelled()?;
                let stream_path = stream_path(&destination, &stream.name)?;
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
                LinkGroup {
                    target: destination.clone(),
                    hash: record.hash,
                    streams: std::mem::take(&mut record.streams),
                    descriptor: record.descriptor.clone(),
                },
            );
        }
        times.push((destination, record));
    }
    for (path, target, directory, _) in &symlinks {
        control.check_cancelled()?;
        create_symlink(target, path, *directory)
            .with_context(|| format!("Restore WIM symbolic link {}", path.display()))?;
    }
    times.sort_by_key(|(path, _)| Reverse(path.components().count()));
    for (path, record) in &times {
        control.check_cancelled()?;
        restore_times(path, record)
            .with_context(|| format!("Restore WIM timestamps for {}", path.display()))?;
    }
    #[cfg(windows)]
    if options.wim_security {
        for (path, descriptor) in times
            .into_iter()
            .map(|(path, record)| (path, record.descriptor))
            .chain(
                symlinks
                    .into_iter()
                    .map(|(path, _, _, descriptor)| (path, descriptor)),
            )
        {
            control.check_cancelled()?;
            if let Some(descriptor) = descriptor {
                staging.acls.prepare(&path, &descriptor).with_context(|| {
                    format!("Prepare WIM discretionary ACL for {}", path.display())
                })?;
            }
        }
        staging
            .acls
            .apply(|| control.check_cancelled())
            .context("Restore WIM discretionary ACLs")?;
    }
    Ok(())
}

pub(crate) fn validate_stream_name(name: &str) -> Result<()> {
    ensure!(
        !name.is_empty()
            && name.encode_utf16().count() <= 255
            && !name.ends_with(['.', ' '])
            && !name
                .chars()
                .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c)),
        "Invalid NTFS stream name"
    );
    Ok(())
}

pub(crate) fn stream_path(path: &Path, name: &str) -> Result<OsString> {
    validate_stream_name(name)?;
    let mut output = path.as_os_str().to_owned();
    output.push(":");
    output.push(name);
    output.push(":$DATA");
    Ok(output)
}

fn create_symlink(target: &Path, path: &Path, _directory: bool) -> Result<()> {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, path)?;
    #[cfg(windows)]
    if _directory {
        std::os::windows::fs::symlink_dir(target, path)?;
    } else {
        std::os::windows::fs::symlink_file(target, path)?;
    }
    #[cfg(not(any(unix, windows)))]
    anyhow::bail!("WIM symbolic link restoration is unavailable on this platform");
    #[cfg(any(unix, windows))]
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
