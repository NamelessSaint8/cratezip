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
    fixed_link: bool,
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
        fixed_link: bool,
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
            fixed_link,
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
    published_root: Option<&Path>,
    selection: &Selection,
    flat: bool,
    options: ArchiveReadOptions<'_>,
    control: &ExtractionControl,
) -> Result<()> {
    let mut restore = Restoration {
        root: staging.path().to_owned(),
        published_root,
        absolute_root: None,
        selection,
        flat,
        options,
        control,
        links: HashMap::new(),
        symlinks: Vec::new(),
        times: Vec::new(),
    };
    restore.collect(archive)?;
    restore.create_links()?;
    restore.restore_times()?;
    #[cfg(windows)]
    restore.apply_security(staging)?;
    Ok(())
}

struct LinkGroup {
    target: PathBuf,
    hash: Option<Digest>,
    streams: Vec<ExtraStream>,
    descriptor: Option<Arc<[u8]>>,
}

struct SelectedPath {
    relative: PathBuf,
    destination: PathBuf,
}

struct PreparedLink {
    destination: PathBuf,
    target: PathBuf,
    directory: bool,
    tag: u32,
    #[cfg(windows)]
    descriptor: Option<Arc<[u8]>>,
}

struct Restoration<'a, 'options> {
    root: PathBuf,
    published_root: Option<&'a Path>,
    absolute_root: Option<PathBuf>,
    selection: &'a Selection,
    flat: bool,
    options: ArchiveReadOptions<'options>,
    control: &'a ExtractionControl,
    links: HashMap<(usize, u64), LinkGroup>,
    symlinks: Vec<PreparedLink>,
    times: Vec<(PathBuf, RestoreEntry)>,
}

impl Restoration<'_, '_> {
    fn collect(&mut self, archive: &mut WimArchive) -> Result<()> {
        for record in std::mem::take(&mut archive.restore) {
            self.control.check_cancelled()?;
            let entry = &archive.entries[record.index];
            let relative = safe_path(&entry.name)?;
            let kind = entry.kind;
            let Some(path) = self.destination(relative, kind)? else {
                continue;
            };
            if kind == EntryKind::Special {
                self.prepare_link(archive, record, path)?;
            } else {
                self.restore_regular(archive, record, path.destination)?;
            }
        }
        Ok(())
    }

    fn destination(&self, relative: PathBuf, kind: EntryKind) -> Result<Option<SelectedPath>> {
        match (self.flat, kind, self.selection.matches(&relative)) {
            (_, _, false) | (true, EntryKind::Directory, _) => return Ok(None),
            _ => {}
        }
        let member = if self.flat {
            Path::new(
                relative
                    .file_name()
                    .context("Missing WIM member filename")?,
            )
        } else {
            &relative
        };
        Ok(Some(SelectedPath {
            destination: self.root.join(member),
            relative,
        }))
    }

    fn prepare_link(
        &mut self,
        archive: &mut WimArchive,
        record: RestoreEntry,
        path: SelectedPath,
    ) -> Result<()> {
        let SelectedPath {
            relative,
            destination,
        } = path;
        let tag = record
            .reparse_tag
            .filter(|_| self.options.wim_links)
            .with_context(|| {
                format!("Unsupported WIM reparse point at {}", destination.display())
            })?;
        let (image_root, member) = if record.numbered {
            let image = record.image.to_string();
            (self.root.join(&image), relative.strip_prefix(image)?)
        } else {
            (self.root.clone(), relative.as_path())
        };
        let hash = record.hash.context("Missing WIM symbolic link content")?;
        ensure!(
            archive.edit_blob_size(&hash)? <= wim_links::MAX_REPARSE_DATA,
            "WIM symbolic link data exceeds its limit"
        );
        let mut data = Vec::new();
        archive.copy_edit_blob(&hash, &mut data)?;
        require_new_path(&destination)?;
        let decoded = wim_links::decode(member, tag, record.fixed_link, &data)?;
        let (target, staged_target) = self.link_target(decoded, &destination, &image_root)?;
        // All targets must already resolve within the staged image before
        // any links are created. This also rules out link chains.
        let resolved = fs::canonicalize(staged_target).with_context(|| {
            format!(
                "WIM symbolic link target is absent for {}",
                destination.display()
            )
        })?;
        ensure!(
            resolved.starts_with(fs::canonicalize(image_root)?),
            "WIM symbolic link target leaves its image"
        );
        self.symlinks.push(PreparedLink {
            destination,
            target,
            directory: resolved.is_dir(),
            tag,
            #[cfg(windows)]
            descriptor: record.descriptor,
        });
        Ok(())
    }

    fn link_target(
        &mut self,
        decoded: wim_links::LinkTarget,
        destination: &Path,
        image_root: &Path,
    ) -> Result<(PathBuf, PathBuf)> {
        match decoded {
            wim_links::LinkTarget::Relative(target) => {
                let staged = parent_dir(destination).join(&target);
                Ok((target, staged))
            }
            wim_links::LinkTarget::ImageRelative(target) => {
                let staged = image_root.join(target);
                let relative = staged.strip_prefix(&self.root)?;
                let published = self.published_image_root()?.join(relative);
                Ok((published, staged))
            }
        }
    }

    fn published_image_root(&mut self) -> Result<&Path> {
        if self.absolute_root.is_none() {
            let output = self
                .published_root
                .context("Absolute WIM links require an explicit extraction directory")?;
            let leaf = output
                .file_name()
                .context("Missing extraction directory name")?;
            self.absolute_root = Some(fs::canonicalize(parent_dir(output))?.join(leaf));
        }
        Ok(self.absolute_root.as_deref().unwrap())
    }

    fn restore_regular(
        &mut self,
        archive: &mut WimArchive,
        mut record: RestoreEntry,
        destination: PathBuf,
    ) -> Result<()> {
        let kind = archive.entries[record.index].kind;
        let group = (kind == EntryKind::File && record.link_group != 0)
            .then_some((record.image, record.link_group));
        if let Some(existing) = group.and_then(|group| self.links.get(&group)) {
            return existing.restore(&self.root, &destination, &record);
        }
        if self.options.wim_streams {
            self.restore_streams(archive, &record, &destination)?;
        }
        if let Some(group) = group {
            self.links.insert(
                group,
                LinkGroup {
                    target: destination.clone(),
                    hash: record.hash,
                    streams: std::mem::take(&mut record.streams),
                    descriptor: record.descriptor.clone(),
                },
            );
        }
        self.times.push((destination, record));
        Ok(())
    }

    fn restore_streams(
        &self,
        archive: &mut WimArchive,
        record: &RestoreEntry,
        destination: &Path,
    ) -> Result<()> {
        for stream in &record.streams {
            self.control.check_cancelled()?;
            let file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(stream_path(destination, &stream.name)?)
                .with_context(|| format!("Restore NTFS stream on {}", destination.display()))?;
            if stream.hash != [0; 20] {
                let mut output = ExtractionWriter {
                    file: BufWriter::new(file),
                    control: self.control.clone(),
                };
                archive.copy_edit_blob(&stream.hash, &mut output)?;
                output.flush()?;
            }
        }
        Ok(())
    }

    fn create_links(&self) -> Result<()> {
        for link in &self.symlinks {
            self.control.check_cancelled()?;
            link.create()?;
        }
        Ok(())
    }

    fn restore_times(&mut self) -> Result<()> {
        self.times
            .sort_by_key(|(path, _)| Reverse(path.components().count()));
        for (path, record) in &self.times {
            self.control.check_cancelled()?;
            restore_times(path, record)
                .with_context(|| format!("Restore WIM timestamps for {}", path.display()))?;
        }
        Ok(())
    }

    #[cfg(windows)]
    fn apply_security(self, staging: &mut StagedExtraction) -> Result<()> {
        if !self.options.wim_security_enabled() {
            return Ok(());
        }
        for (path, descriptor) in self
            .times
            .into_iter()
            .map(|(path, record)| (path, record.descriptor))
            .chain(
                self.symlinks
                    .into_iter()
                    .map(|link| (link.destination, link.descriptor)),
            )
        {
            self.control.check_cancelled()?;
            if let Some(descriptor) = descriptor {
                staging
                    .acls
                    .prepare(&path, &descriptor, self.options.wim_full_security)
                    .with_context(|| format!("Prepare WIM permissions for {}", path.display()))?;
            }
        }
        staging
            .acls
            .apply(|| self.control.check_cancelled())
            .context("Restore WIM permissions")
    }
}

impl LinkGroup {
    fn restore(&self, root: &Path, destination: &Path, record: &RestoreEntry) -> Result<()> {
        ensure!(
            record.hash == self.hash
                && record.streams == self.streams
                && record.descriptor == self.descriptor,
            "Conflicting WIM hard-link data for {}",
            destination.display()
        );
        let scratch = tempfile::tempdir_in(root)?;
        let link = scratch.path().join("link");
        fs::hard_link(&self.target, &link)
            .with_context(|| format!("Restore WIM hard link {}", destination.display()))?;
        fs::rename(link, destination)?;
        Ok(())
    }
}

impl PreparedLink {
    fn create(&self) -> Result<()> {
        if self.tag == wim_links::JUNCTION_TAG {
            ensure!(self.directory, "WIM junction target must be a directory");
            #[cfg(windows)]
            crate::wim_native::create_junction(&self.target, &self.destination)
                .with_context(|| format!("Restore WIM junction {}", self.destination.display()))?;
            #[cfg(not(windows))]
            anyhow::bail!("WIM junction restoration requires Windows");
        } else {
            create_symlink(&self.target, &self.destination, self.directory).with_context(|| {
                format!("Restore WIM symbolic link {}", self.destination.display())
            })?;
        }
        Ok(())
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_names_reject_path_and_device_syntax() {
        for name in [
            "",
            "stream.",
            "stream ",
            "stream:$DATA",
            "../stream",
            "sub\\stream",
            "bad\nname",
            &"x".repeat(256),
        ] {
            assert!(validate_stream_name(name).is_err(), "{name:?}");
        }
        assert!(validate_stream_name(&"x".repeat(255)).is_ok());
        assert_eq!(
            stream_path(Path::new("file.txt"), "détails").unwrap(),
            OsString::from("file.txt:détails:$DATA"),
        );
    }
    #[test]
    fn prepared_link_creation_preserves_an_occupied_path() {
        let temp = tempfile::tempdir().unwrap();
        let destination = temp.path().join("occupied");
        fs::write(&destination, b"keep this data").unwrap();
        for directory in [false, true] {
            let link = PreparedLink {
                destination: destination.clone(),
                target: PathBuf::from("existing-target"),
                directory,
                tag: wim_links::SYMLINK_TAG,
                #[cfg(windows)]
                descriptor: None,
            };
            let error = link.create().unwrap_err();
            assert!(format!("{error:#}").contains("Restore WIM symbolic link"));
            assert_eq!(fs::read(&destination).unwrap(), b"keep this data");
        }
    }
}
