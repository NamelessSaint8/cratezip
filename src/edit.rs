use crate::{
    ArchiveSource, CreateEncryption, EntryKind, Format, InputEntry, InputPaths, Selection,
    WimCaptureOptions, WimImageOptions,
    edit_time::{UpdateTime, zip_update_time, zip_write_options},
    require_new_path, safe_path,
    selection::slash_path,
    seven,
    split::parent_dir,
    stage_archive_entries,
    wim_image::{MAX_WRITE_IMAGES, WimArchive, numbered_member},
    wim_write::{WimWriter, empty_image},
};
use anyhow::{Context, Result, ensure};
use sevenz_rust2::{ArchiveEntry, ArchiveWriter};
use sha2::{Digest, Sha256};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
    fs::{File, OpenOptions},
    io::{self, BufWriter, Read, Seek, Write},
    num::NonZeroUsize,
    path::{Path, PathBuf},
};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

#[derive(Clone, Copy)]
pub enum ArchiveEdit<'a> {
    Add(&'a [std::path::PathBuf]),
    AddOrReplace(&'a [std::path::PathBuf]),
    AddNewer(&'a [std::path::PathBuf]),
    ApplyUpdate {
        sources: &'a [std::path::PathBuf],
        scope: &'a Selection,
        policy: UpdatePolicy,
    },
    Update {
        member: &'a str,
        input: &'a Path,
    },
    Delete {
        member: &'a str,
        recursive: bool,
    },
    DeleteSelected(&'a Selection),
    Rename {
        from: &'a str,
        to: &'a str,
    },
    DeleteWimImage(NonZeroUsize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum UpdateAction {
    Omit,
    Retain,
    Compress,
}

/// 7-Zip update actions for ordinary ZIP and 7z archives.
#[derive(Clone, Copy)]
pub struct UpdatePolicy([UpdateAction; 7]);

const UPDATE_STATES: &[u8; 7] = b"pqrxyzw";

impl UpdatePolicy {
    pub fn new(only_newer: bool) -> Self {
        use UpdateAction::{Compress, Retain};
        let unchanged = if only_newer { Retain } else { Compress };
        Self([
            Retain, Retain, Compress, unchanged, Compress, unchanged, Compress,
        ])
    }

    /// Override one or more state/action pairs, preserving defaults for the rest.
    pub fn apply(&mut self, actions: &str) -> Result<()> {
        use UpdateAction::{Compress, Omit, Retain};
        ensure!(
            !actions.is_empty() && actions.len() % 2 == 0,
            "Expected update state/action pairs"
        );
        for pair in actions.as_bytes().chunks_exact(2) {
            let state = UPDATE_STATES
                .iter()
                .position(|&key| key == pair[0])
                .context("Unknown update state")?;
            self.0[state] = match (pair[0], pair[1]) {
                (_, b'0') => Omit,
                (b'r', b'2') => Compress,
                (b'r', _) => anyhow::bail!("A disk-only file can only be omitted or compressed"),
                (_, b'1') => Retain,
                (b'p' | b'q', b'2') => anyhow::bail!("An archive-only file has no disk source"),
                (_, b'2') => Compress,
                _ => anyhow::bail!("Choose update actions 0, 1 or 2"),
            };
        }
        Ok(())
    }

    pub fn adds_new_files(self) -> bool {
        self.0[2] == UpdateAction::Compress
    }

    pub fn needs_scope(self) -> bool {
        self.0[0] != self.0[1]
    }

    fn matching(self, member: &ExistingMember, source: &InputEntry) -> UpdateAction {
        let state = match member.compare_source(source) {
            Some(Ordering::Less) => 3,
            Some(Ordering::Greater) => 4,
            Some(Ordering::Equal) if member.directory || member.size == source.size => 5,
            _ => 6,
        };
        self.0[state]
    }
}

#[derive(Debug)]
pub struct ArchiveMemberNotFound(pub(crate) String);

impl std::fmt::Display for ArchiveMemberNotFound {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(&self.0)
    }
}

impl std::error::Error for ArchiveMemberNotFound {}

/// Apply an explicit edit to a supported single-file ZIP, 7z or WIM archive.
pub fn edit_archive(path: &Path, edit: ArchiveEdit<'_>) -> Result<()> {
    edit_before_publish(path, edit, None, WimCaptureOptions::default(), || Ok(()))
}

/// Write and return the actual path of a separate update archive.
pub fn write_update_archive(
    base: &Path,
    output: &Path,
    sources: &[PathBuf],
    scope: &Selection,
    policy: UpdatePolicy,
) -> Result<PathBuf> {
    let format = Format::from_output_path(base)
        .filter(|format| matches!(format, Format::Zip | Format::SevenZip))
        .context("Alternate update outputs require a ZIP or 7z base archive name")?;
    let destination = if output.extension().is_none() {
        output.with_added_extension(format.extension())
    } else {
        output.to_owned()
    };
    require_new_path(&destination)?;
    let mut original = match base.symlink_metadata() {
        Ok(metadata) => {
            ensure!(metadata.is_file(), "Choose a regular archive file");
            let mut file = File::open(base)?;
            file.try_lock_shared()
                .context("Archive is already being edited or cannot be locked")?;
            check_identity(&file, base)?;
            let digest = fingerprint(&mut file)?;
            Some((file, digest))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error).with_context(|| format!("Read {}", base.display())),
    };
    let staged = if let Some((file, _)) = &mut original {
        let output_folder = parent_dir(&destination);
        let mut staged = None;
        let slot = &mut staged;
        let new_stage = || {
            tempfile::Builder::new()
                .prefix(".seven-edit-")
                .tempfile_in(output_folder)
        };
        // Scan the inputs before creating a temporary archive inside a source directory.
        let target = move || {
            let slot = slot;
            Ok(slot.insert(new_stage()?).as_file_mut())
        };
        let edit = ArchiveEdit::ApplyUpdate {
            sources,
            scope,
            policy,
        };
        let changed = match format {
            Format::Zip => rewrite_zip(file, target, edit)?,
            Format::SevenZip => rewrite_seven(file, target, edit)?,
            _ => unreachable!("validated update format"),
        };
        if changed {
            staged.context("Missing staged update archive")?
        } else {
            let mut staged = new_stage()?;
            file.rewind()?;
            io::copy(file, staged.as_file_mut())?;
            staged
        }
    } else {
        let entries = if sources.is_empty() || !policy.adds_new_files() {
            Vec::new()
        } else {
            InputPaths::Relative(sources).entries(false)?
        };
        stage_archive_entries(
            &entries,
            &destination,
            format,
            CreateEncryption::None,
            Default::default(),
        )?
    };
    crate::test(staged.path()).context("Verify the alternate update archive")?;
    staged.as_file().sync_all()?;
    if let Some((file, digest)) = &mut original {
        check_identity(file, base)?;
        ensure!(
            fingerprint(file)? == *digest,
            "Archive changed during editing"
        );
        check_identity(file, base)?;
    } else {
        require_new_path(base).context("Base archive appeared during update")?;
    }
    staged
        .persist_noclobber(&destination)
        .with_context(|| format!("Save archive to {}", destination.display()))?;
    Ok(destination)
}

/// Apply an edit in the numbered or image-relative view of an existing WIM.
pub fn edit_wim_archive(
    path: &Path,
    edit: ArchiveEdit<'_>,
    options: WimImageOptions,
) -> Result<()> {
    edit_wim_with_capture(path, edit, options, WimCaptureOptions::default())
}

/// Apply a WIM edit with metadata capture enabled for new inputs.
pub fn edit_wim_with_capture(
    path: &Path,
    edit: ArchiveEdit<'_>,
    options: WimImageOptions,
    capture: WimCaptureOptions,
) -> Result<()> {
    edit_before_publish(path, edit, Some(options), capture, || Ok(()))
}

fn edit_before_publish(
    path: &Path,
    edit: ArchiveEdit<'_>,
    wim_options: Option<WimImageOptions>,
    capture: WimCaptureOptions,
    before_publish: impl FnOnce() -> Result<()>,
) -> Result<()> {
    ensure!(
        path.symlink_metadata()?.is_file(),
        "Choose a regular archive file"
    );
    let extension = path
        .extension()
        .and_then(|part| part.to_str())
        .unwrap_or_default();
    let mut original = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .with_context(|| format!("Open {} for editing", path.display()))?;
    original
        .try_lock()
        .context("Archive is already being edited or cannot be locked")?;
    check_identity(&original, path)?;
    let permissions = original.metadata()?.permissions();
    let mut magic = [0u8; 6];
    original.read_exact(&mut magic)?;
    let zip = extension.eq_ignore_ascii_case("zip")
        && (magic.starts_with(b"PK\x03\x04") || magic.starts_with(b"PK\x05\x06"));
    let seven_zip = extension.eq_ignore_ascii_case("7z") && &magic == seven::MAGIC;
    let wim = extension.eq_ignore_ascii_case("wim") && &magic == b"MSWIM\0";
    capture.validate(wim)?;
    ensure!(
        (wim_options.is_none() && !matches!(edit, ArchiveEdit::DeleteWimImage(_))) || wim,
        "Image selection requires a WIM archive"
    );
    ensure!(
        zip || seven_zip || wim,
        "Editing requires a single-file ZIP, 7z or WIM archive"
    );
    ensure!(
        !wim || !matches!(edit, ArchiveEdit::ApplyUpdate { .. }),
        "Custom update actions require a ZIP or 7z archive"
    );
    let snapshot = fingerprint(&mut original)?;
    let mut staged = tempfile::Builder::new()
        .prefix(".seven-edit-")
        .tempfile_in(parent_dir(path))?;
    let changed = if zip {
        rewrite_zip(&mut original, || Ok(staged.as_file_mut()), edit)?
    } else if seven_zip {
        rewrite_seven(&mut original, || Ok(staged.as_file_mut()), edit)?
    } else {
        rewrite_wim(
            &original,
            path,
            staged.as_file_mut(),
            edit,
            wim_options,
            capture,
        )?
    };
    if !changed {
        return Ok(());
    }
    crate::test(staged.path()).context("Verify the replacement archive")?;
    staged.as_file().set_permissions(permissions)?;
    staged.as_file().sync_all()?;
    before_publish()?;
    check_identity(&original, path)?;
    ensure!(
        fingerprint(&mut original)? == snapshot,
        "Archive changed during editing"
    );
    check_identity(&original, path)?;
    publish(staged, path).with_context(|| format!("Replace {}", path.display()))?;
    Ok(())
}

#[cfg(not(windows))]
fn publish(staged: tempfile::NamedTempFile, path: &Path) -> Result<()> {
    staged.persist(path)?;
    Ok(())
}

#[cfg(windows)]
fn publish(mut staged: tempfile::NamedTempFile, path: &Path) -> Result<()> {
    use std::mem::{offset_of, size_of};
    use std::os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Wdk::Storage::FileSystem::{
        FILE_RENAME_POSIX_SEMANTICS, FILE_RENAME_REPLACE_IF_EXISTS,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        DELETE, FILE_RENAME_INFO, FileRenameInfoEx, SetFileInformationByHandle,
    };

    let replacement = OpenOptions::new().access_mode(DELETE).open(staged.path())?;
    let absolute = std::path::absolute(path)?;
    let name: Vec<u16> = absolute.as_os_str().encode_wide().chain([0]).collect();
    let name_bytes = size_of::<u16>() * name.len();
    let name_offset = offset_of!(FILE_RENAME_INFO, FileName);
    let buffer_size = (name_offset + name_bytes).max(size_of::<FILE_RENAME_INFO>());
    let mut buffer = vec![0usize; buffer_size.div_ceil(size_of::<usize>())];
    let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();

    // The aligned buffer holds the header and its trailing UTF-16 name. The
    // flags let Windows replace the archive while its edit lock is still held.
    let result = unsafe {
        (*info).Anonymous.Flags = FILE_RENAME_REPLACE_IF_EXISTS | FILE_RENAME_POSIX_SEMANTICS;
        (*info).FileNameLength = (name_bytes - size_of::<u16>()).try_into()?;
        info.cast::<u8>()
            .add(name_offset)
            .cast::<u16>()
            .copy_from_nonoverlapping(name.as_ptr(), name.len());
        SetFileInformationByHandle(
            replacement.as_raw_handle(),
            FileRenameInfoEx,
            info.cast(),
            buffer_size.try_into()?,
        )
    };
    if result == 0 {
        return Err(io::Error::last_os_error().into());
    }
    staged.disable_cleanup(true);
    Ok(())
}

fn fingerprint(file: &mut File) -> Result<[u8; 32]> {
    file.rewind()?;
    let mut hash = Sha256::new();
    io::copy(file, &mut hash)?;
    file.rewind()?;
    Ok(hash.finalize().into())
}

fn check_identity(file: &File, path: &Path) -> Result<()> {
    ensure!(
        path.symlink_metadata()?.is_file(),
        "Archive path changed during editing"
    );
    let current = File::open(path)?;
    ensure!(
        identity(file)? == identity(&current)?,
        "Archive was replaced during editing"
    );
    Ok(())
}

#[cfg(unix)]
fn identity(file: &File) -> io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let metadata = file.metadata()?;
    Ok((metadata.dev(), metadata.ino()))
}

#[cfg(windows)]
fn identity(file: &File) -> io::Result<(u64, u64)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // The handle remains owned by the open File for the duration of the call.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((
        u64::from(info.dwVolumeSerialNumber),
        (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
    ))
}

#[cfg(not(any(unix, windows)))]
fn identity(_file: &File) -> io::Result<(u64, u64)> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "File identity is unavailable on this platform",
    ))
}

struct EditMembers {
    retained: Vec<Option<String>>,
    additions: Vec<InputEntry>,
}

#[derive(Clone)]
struct ExistingMember {
    name: String,
    directory: bool,
    size: u64,
    modified: Option<UpdateTime>,
}

impl ExistingMember {
    fn compare_source(&self, source: &InputEntry) -> Option<Ordering> {
        self.modified
            .zip(source.modified)
            .and_then(|(old, new)| old.compare(new))
    }

    fn accepts_update(&self, source: &InputEntry) -> bool {
        match self.compare_source(source) {
            Some(Ordering::Equal) => !self.directory && self.size != source.size,
            Some(Ordering::Less) => false,
            Some(Ordering::Greater) | None => true,
        }
    }
}

fn apply_update(
    entries: &[ExistingMember],
    retained: &mut [Option<String>],
    sources: &[std::path::PathBuf],
    scope: &Selection,
    policy: UpdatePolicy,
) -> Result<Vec<InputEntry>> {
    use UpdateAction::{Compress, Omit, Retain};
    let mut existing: BTreeMap<_, _> = entries
        .iter()
        .enumerate()
        .map(|(index, entry)| (entry.name.as_str(), (index, entry)))
        .collect();
    let inputs = if sources.is_empty() {
        Vec::new()
    } else {
        InputPaths::Relative(sources).entries(false)?
    };
    let mut additions = Vec::new();
    for source in inputs {
        if let Some((index, member)) = existing.remove(source.name.as_str()) {
            ensure!(
                source.directory == member.directory,
                "Archive member type changed: {}",
                member.name
            );
            match policy.matching(member, &source) {
                Retain => continue,
                Omit => retained[index] = None,
                Compress => {
                    retained[index] = None;
                    additions.push(source);
                }
            }
        } else if policy.adds_new_files() {
            additions.push(source);
        }
    }
    for (name, (index, _)) in existing {
        let path = Path::new(name);
        let selected = policy.needs_scope()
            && path
                .ancestors()
                .take_while(|parent| !parent.as_os_str().is_empty())
                .any(|parent| scope.matches(parent));
        let action = policy.0[usize::from(selected)];
        if action == Omit {
            if selected {
                match path.symlink_metadata() {
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => {
                        return Err(error).with_context(|| format!("Check update source {name:?}"));
                    }
                    Ok(_) => anyhow::bail!("Update did not scan an existing source: {name:?}"),
                }
            }
            retained[index] = None;
        }
    }
    Ok(additions)
}

fn canonical_member(value: &str) -> Result<String> {
    let canonical = slash_path(&safe_path(value)?);
    ensure!(
        !canonical.is_empty() && canonical == value.trim_end_matches('/'),
        "Unsupported archive member name: {value:?}"
    );
    Ok(canonical)
}

fn file_input(path: &Path, name: String) -> Result<InputEntry> {
    let metadata = path.symlink_metadata()?;
    ensure!(metadata.is_file(), "Choose a regular replacement file");
    Ok(InputEntry {
        path: path.to_owned(),
        name,
        directory: false,
        symlink: false,
        size: metadata.len(),
        modified: metadata.modified().ok(),
    })
}

fn member_plan(
    entries: &[ExistingMember],
    edit: ArchiveEdit<'_>,
    allow_symlinks: bool,
) -> Result<EditMembers> {
    let mut retained: Vec<_> = entries
        .iter()
        .map(|entry| Some(entry.name.clone()))
        .collect();
    let mut additions = Vec::new();
    match edit {
        ArchiveEdit::Add(paths)
        | ArchiveEdit::AddOrReplace(paths)
        | ArchiveEdit::AddNewer(paths) => {
            additions = match edit {
                ArchiveEdit::Add(_) => InputPaths::Basenames(paths),
                _ => InputPaths::Relative(paths),
            }
            .entries(allow_symlinks)?;
            if !matches!(edit, ArchiveEdit::Add(_)) {
                let existing: BTreeMap<_, _> = entries
                    .iter()
                    .enumerate()
                    .map(|(index, entry)| (entry.name.as_str(), (index, entry)))
                    .collect();
                let mut selected = Vec::with_capacity(additions.len());
                for item in additions {
                    if let Some(&(index, entry)) = existing.get(item.name.as_str()) {
                        ensure!(
                            item.directory == entry.directory,
                            "Archive member type changed: {}",
                            item.name
                        );
                        if matches!(edit, ArchiveEdit::AddNewer(_)) && !entry.accepts_update(&item)
                        {
                            continue;
                        }
                        retained[index] = None;
                    }
                    selected.push(item);
                }
                additions = selected;
            }
        }
        ArchiveEdit::ApplyUpdate {
            sources,
            scope,
            policy,
        } => {
            additions = apply_update(entries, &mut retained, sources, scope, policy)?;
        }
        ArchiveEdit::Update { member, input } => {
            let name = canonical_member(member)?;
            let (index, entry) = entries
                .iter()
                .enumerate()
                .find(|(_, entry)| entry.name == name)
                .context("Update requires an existing archive member")?;
            ensure!(!entry.directory, "Update requires a regular file member");
            retained[index] = None;
            additions.push(file_input(input, name)?);
        }
        ArchiveEdit::Delete { member, recursive } => {
            let member = canonical_member(member)?;
            let mut found = false;
            for (index, entry) in entries.iter().enumerate() {
                let name = &entry.name;
                if name == &member || descendant(name, &member) {
                    ensure!(
                        recursive || (name == &member && !entry.directory),
                        "Deleting a directory requires --recursive"
                    );
                    retained[index] = None;
                    found = true;
                }
            }
            ensure!(found, "No archive member matches {member:?}");
        }
        ArchiveEdit::DeleteSelected(selection) => {
            ensure!(
                !selection.is_empty(),
                "Choose at least one member to delete"
            );
            let mut found = false;
            for (index, entry) in entries.iter().enumerate() {
                if selection.matches(Path::new(&entry.name)) {
                    retained[index] = None;
                    found = true;
                }
            }
            if !found {
                return Err(
                    ArchiveMemberNotFound("No archive members match the selection".into()).into(),
                );
            }
        }
        ArchiveEdit::Rename { from, to } => {
            let from = canonical_member(from)?;
            let to = canonical_member(to)?;
            if !entries
                .iter()
                .any(|entry| entry.name == from || descendant(&entry.name, &from))
            {
                return Err(
                    ArchiveMemberNotFound(format!("No archive member matches {from:?}")).into(),
                );
            }
            ensure!(
                from != to && !descendant(&to, &from),
                "Choose a different member destination"
            );
            let destination = to.to_ascii_lowercase();
            for (index, entry) in entries.iter().enumerate() {
                let name = &entry.name;
                if name == &from || descendant(name, &from) {
                    retained[index] = Some(format!("{to}{}", &name[from.len()..]));
                } else {
                    let name = name.to_ascii_lowercase();
                    ensure!(
                        name != destination && !descendant(&name, &destination),
                        "Archive member collision: {to}"
                    );
                }
            }
        }
        ArchiveEdit::DeleteWimImage(_) => anyhow::bail!("Image deletion requires a WIM archive"),
    }
    validate_layout(
        entries
            .iter()
            .map(|entry| (entry.name.as_str(), entry.directory)),
    )?;
    validate_layout(
        retained
            .iter()
            .zip(entries)
            .filter_map(|(name, entry)| name.as_deref().map(|name| (name, entry.directory)))
            .chain(
                additions
                    .iter()
                    .map(|entry| (entry.name.as_str(), entry.directory)),
            ),
    )?;
    Ok(EditMembers {
        retained,
        additions,
    })
}

fn no_update_changes(edit: ArchiveEdit<'_>, plan: &EditMembers) -> bool {
    matches!(
        edit,
        ArchiveEdit::AddNewer(_) | ArchiveEdit::ApplyUpdate { .. }
    ) && plan.additions.is_empty()
        && plan.retained.iter().all(Option::is_some)
}

fn descendant(name: &str, parent: &str) -> bool {
    name.strip_prefix(parent)
        .is_some_and(|tail| tail.starts_with('/'))
}

pub(crate) fn validate_layout<'a>(entries: impl Iterator<Item = (&'a str, bool)>) -> Result<()> {
    let mut names = BTreeMap::new();
    for (name, directory) in entries {
        ensure!(
            names.insert(name.to_ascii_lowercase(), directory).is_none(),
            "Archive member collision: {name}"
        );
    }
    for name in names.keys() {
        for (position, _) in name.match_indices('/') {
            ensure!(
                names.get(&name[..position]) != Some(&false),
                "File blocks a member path: {name}"
            );
        }
    }
    Ok(())
}

fn zip_metadata_fields(mut extra: &[u8]) -> Result<Vec<(u16, &[u8])>> {
    let mut fields = Vec::new();
    while let [id1, id2, len1, len2, ..] = extra {
        let id = u16::from_le_bytes([*id1, *id2]);
        let end = 4 + usize::from(u16::from_le_bytes([*len1, *len2]));
        let data = extra.get(4..end).context("Truncated ZIP extra field")?;
        match id {
            0x0001 => {} // Offsets and lengths are recomputed by the writer.
            0x000a | 0x5455 | 0x5855 | 0x7855 | 0x7875 => fields.push((id, data)),
            _ => anyhow::bail!("Cannot preserve ZIP extra field {id:#06x}"),
        }
        extra = &extra[end..];
    }
    ensure!(extra.is_empty(), "Truncated ZIP extra field header");
    Ok(fields)
}

fn rewrite_zip<'a>(
    source: &mut File,
    target: impl FnOnce() -> Result<&'a mut File>,
    edit: ArchiveEdit<'_>,
) -> Result<bool> {
    let mut archive = ZipArchive::new(source)?;
    ensure!(
        archive.offset() == 0,
        "Cannot edit a ZIP with a leading stub"
    );
    let mut entries = Vec::with_capacity(archive.len());
    for i in 0..archive.len() {
        let member = archive.by_index_raw(i)?;
        ensure!(
            !member.encrypted(),
            "Protected ZIP archives are read-only for editing"
        );
        let directory = member.is_dir();
        ensure!(
            crate::archive_member_kind(member.unix_mode().unwrap_or(0), directory, member.size())
                != EntryKind::Special,
            "Cannot edit a ZIP containing links or special files"
        );
        let name = member.name().context("Read ZIP member name")?;
        zip_metadata_fields(&member.extra_data().unwrap_or_default())
            .with_context(|| format!("Preserve ZIP metadata for {name}"))?;
        entries.push(ExistingMember {
            name: canonical_member(&name)?,
            directory,
            size: member.size(),
            modified: zip_update_time(member.last_modified(), member.extra_data_fields()),
        });
    }
    let plan = member_plan(&entries, edit, false)?;
    if no_update_changes(edit, &plan) {
        return Ok(false);
    }
    let mut writer = ZipWriter::new(BufWriter::new(target()?));
    writer.set_raw_comment(archive.comment().into())?;
    for (i, name) in plan.retained.iter().enumerate() {
        let mut input = archive.by_index(i)?;
        let expected = input.size();
        let count = io::copy(
            &mut (&mut input).take(expected.saturating_add(1)),
            &mut io::sink(),
        )?;
        ensure!(count == expected, "ZIP entry length changed during editing");
        drop(input);
        if let Some(name) = name {
            let member = archive.by_index_raw(i)?;
            let extra = member.extra_data().unwrap_or_default();
            let fields = zip_metadata_fields(&extra)?;
            if !member.is_dir() && fields.is_empty() {
                writer.raw_copy_file_rename(member, name)?;
                continue;
            }
            let mode = if member.is_dir() { 0o755 } else { 0o644 };
            let mut options = member
                .options()
                .unix_permissions(member.unix_mode().unwrap_or(mode))
                .into_full_options()
                .with_file_comment(member.comment());
            for (id, data) in fields {
                options.add_extra_field(id, data, false)?;
            }
            if member.is_dir() {
                writer.add_directory(name, options)?;
            } else {
                drop(member);
                writer.start_file(name, options)?;
                let mut decoded = archive.by_index(i)?;
                ensure!(
                    io::copy(&mut decoded, &mut writer)? == expected,
                    "ZIP entry length changed during editing"
                );
            }
        }
    }
    for item in plan.additions {
        let options = zip_write_options(SimpleFileOptions::default(), item.modified)?;
        if item.directory {
            writer.add_directory(item.name, options)?;
        } else {
            writer.start_file(
                item.name,
                options
                    .compression_method(CompressionMethod::Deflated)
                    .large_file(true),
            )?;
            ensure!(
                io::copy(&mut File::open(item.path)?, &mut writer)? == item.size,
                "Edit input changed size"
            );
        }
    }
    writer.finish()?.flush()?;
    Ok(true)
}

fn rewrite_seven<'a>(
    source: &mut File,
    target: impl FnOnce() -> Result<&'a mut File>,
    edit: ArchiveEdit<'_>,
) -> Result<bool> {
    let mut original = seven::SevenArchive::open(source, None)?;
    ensure!(
        !original.protected,
        "Protected 7z archives are read-only for editing"
    );
    let mut entries = Vec::with_capacity(original.entries.len());
    for (entry, member) in original.entries.iter().zip(original.members()) {
        ensure!(
            entry.kind != EntryKind::Special,
            "Cannot edit a 7z containing links or special files"
        );
        entries.push(ExistingMember {
            name: canonical_member(&entry.name)?,
            directory: entry.kind == EntryKind::Directory,
            size: entry.size,
            modified: member
                .has_last_modified_date
                .then_some(UpdateTime::FileTime(member.last_modified_date)),
        });
    }
    let plan = member_plan(&entries, edit, false)?;
    if no_update_changes(edit, &plan) {
        return Ok(false);
    }
    let mut writer = ArchiveWriter::new(BufWriter::new(target()?))?;
    writer.set_content_methods(vec![seven::compression(None)]);
    let mut names: BTreeMap<_, _> = entries
        .into_iter()
        .map(|entry| entry.name)
        .zip(plan.retained)
        .collect();
    original.visit_members(|member, mut data| {
        let original_name = canonical_member(&member.name)?;
        let name = names
            .remove(&original_name)
            .context("Unexpected 7z member during edit")?;
        if let Some(name) = name {
            let mut entry = member.clone();
            entry.name = name;
            let expected = entry.size;
            let reader = entry
                .has_stream
                .then(|| (&mut data).take(expected.saturating_add(1)));
            ensure!(
                writer.push_archive_entry(entry, reader)?.size == expected,
                "7z entry length changed during editing"
            );
        } else {
            ensure!(
                io::copy(&mut data, &mut io::sink())? == member.size,
                "Truncated deleted 7z entry"
            );
        }
        Ok(())
    })?;
    ensure!(names.is_empty(), "Missing 7z member during edit");
    for item in plan.additions {
        let entry = ArchiveEntry::from_path(&item.path, item.name);
        let input = if !item.directory && item.size > 0 {
            Some(File::open(&item.path)?)
        } else {
            None
        };
        ensure!(
            writer.push_archive_entry(entry, input)?.size == item.size || item.directory,
            "Edit input changed size"
        );
    }
    writer.finish()?.flush()?;
    Ok(true)
}

fn rewrite_wim(
    original: &File,
    path: &Path,
    target: &mut File,
    edit: ArchiveEdit<'_>,
    options: Option<WimImageOptions>,
    capture: WimCaptureOptions,
) -> Result<bool> {
    let source = ArchiveSource::from_file(original.try_clone()?, path)?;
    let (mut archive, mut metadata) = WimArchive::open_for_edit(source, path)?;
    let image_count = metadata.images.len();
    let mut attributes = BTreeMap::new();
    for (index, image) in metadata.images.iter_mut().enumerate() {
        for item in std::mem::take(&mut image.items) {
            attributes.insert(format!("{}/{}", index + 1, item.entry.path), item);
        }
    }
    let entries: Vec<_> = archive
        .entries
        .iter()
        .map(|entry| {
            let item = attributes.get(&entry.name).map(|item| &item.entry);
            let modified = item
                .filter(|item| item.last_write_time != 0)
                .map(|item| UpdateTime::FileTime(item.last_write_time.into()));
            Ok(ExistingMember {
                name: canonical_member(&entry.name)?,
                directory: item.map_or(true, |item| item.is_directory()),
                size: entry.size,
                modified,
            })
        })
        .collect::<Result<_>>()?;
    let compact = match edit {
        ArchiveEdit::DeleteWimImage(number) => {
            ensure!(
                number.get() <= image_count,
                "Choose an existing WIM image number"
            );
            Some(number.get() - 1)
        }
        _ => None,
    };
    let plan = if let Some(deleted) = compact {
        let retained = entries
            .iter()
            .map(|entry| {
                let (image, _) = numbered_member(&entry.name)?;
                Ok((image != deleted).then(|| entry.name.clone()))
            })
            .collect::<Result<_>>()?;
        EditMembers {
            retained,
            additions: Vec::new(),
        }
    } else {
        wim_edit_plan(
            &entries,
            edit,
            options.unwrap_or_default(),
            image_count,
            capture.symlinks,
        )?
    };
    if matches!(edit, ArchiveEdit::AddNewer(_)) && plan.additions.is_empty() {
        return Ok(false);
    }

    let mut last_image = 0usize;
    let mut removed_boot = false;
    for (entry, destination) in entries.iter().zip(&plan.retained) {
        let (source_image, source_path) = numbered_member(&entry.name)?;
        if let Some(name) = destination {
            let (image, member) = numbered_member(name)?;
            ensure!(
                source_path.is_empty() == member.is_empty()
                    && (!source_path.is_empty() || source_image == image),
                "Renaming a WIM image root is unsupported"
            );
            last_image = last_image.max(image + 1);
        } else if matches!(
            edit,
            ArchiveEdit::Delete { .. }
                | ArchiveEdit::DeleteSelected(_)
                | ArchiveEdit::DeleteWimImage(_)
        ) && source_path.is_empty()
            && source_image + 1 == metadata.boot_index as usize
        {
            removed_boot = true;
        }
    }
    for item in &plan.additions {
        let (image, name) = numbered_member(&item.name)?;
        ensure!(
            !name.is_empty() || item.directory,
            "A numbered WIM image root must be a directory"
        );
        last_image = last_image.max(image + 1);
    }
    if let Some(deleted) = compact {
        metadata.images.remove(deleted);
        if deleted + 1 < metadata.boot_index as usize {
            metadata.boot_index -= 1;
        }
    } else {
        metadata.images.resize_with(last_image, empty_image);
    }
    if removed_boot || metadata.boot_index as usize > metadata.images.len() {
        metadata.boot_index = 0;
    }

    let mut writer = WimWriter::new(target, metadata, capture)?;
    let mut replacing_root_streams = BTreeSet::new();
    if capture.streams {
        for item in &plan.additions {
            let (image, name) = numbered_member(&item.name)?;
            if name.is_empty() {
                replacing_root_streams.insert(image);
            }
        }
    }
    writer.retain_roots(&mut archive, &replacing_root_streams)?;
    let mut moves = Vec::new();
    for (entry, name) in entries.into_iter().zip(plan.retained) {
        if let Some(name) = name
            && let Some(item) = attributes.remove(&entry.name)
        {
            let (image, member) = numbered_member(&name)?;
            let (source, _) = numbered_member(&entry.name)?;
            if image != source {
                moves.push((source, item, name));
                continue;
            }
            let image = image - usize::from(compact.is_some_and(|deleted| image > deleted));
            writer.retain_member(&mut archive, image, item, member)?;
        }
    }
    for (source, item, name) in moves {
        let (image, member) = numbered_member(&name)?;
        writer.move_member(&mut archive, source, image, item, member)?;
    }
    for item in &plan.additions {
        if !item.symlink
            && !capture.streams
            && let Some(previous) = attributes.get(&item.name)
        {
            writer.retain_resources(&mut archive, &previous.entry, true)?;
        }
    }
    for item in plan.additions {
        let (image, member) = numbered_member(&item.name)?;
        let previous = attributes.remove(&item.name);
        writer.add(image, &item, member, previous)?;
    }
    writer.finish()?;
    Ok(true)
}

fn wim_edit_plan(
    entries: &[ExistingMember],
    edit: ArchiveEdit<'_>,
    options: WimImageOptions,
    image_count: usize,
    allow_symlinks: bool,
) -> Result<EditMembers> {
    let Some(image) = options
        .number
        .map(|number| number.get())
        .or_else(|| (image_count == 1 && !options.show_number).then_some(1))
    else {
        return member_plan(entries, edit, allow_symlinks);
    };
    let adds = matches!(
        edit,
        ArchiveEdit::Add(_) | ArchiveEdit::AddOrReplace(_) | ArchiveEdit::AddNewer(_)
    );
    ensure!(
        image <= MAX_WRITE_IMAGES && (adds || image <= image_count),
        "Choose an existing WIM image number for edits or a supported number for additions"
    );
    let root = image.to_string();
    let prefix = format!("{root}/");
    let mut indices = Vec::new();
    let mut visible = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let name = if options.show_number && entry.name == root {
            entry.name.clone()
        } else if let Some(relative) = entry.name.strip_prefix(&prefix) {
            if options.show_number {
                entry.name.clone()
            } else {
                relative.to_owned()
            }
        } else {
            continue;
        };
        indices.push(index);
        visible.push(ExistingMember {
            name,
            ..entry.clone()
        });
    }
    let plan = member_plan(&visible, edit, allow_symlinks)?;
    // Check edited paths in the selected view before translating them back.
    let archive_name = |name: String| -> Result<String> {
        if options.show_number {
            ensure!(
                name == root || name.starts_with(&prefix),
                "Edit paths must stay in the selected WIM image"
            );
            Ok(name)
        } else {
            Ok(format!("{prefix}{name}"))
        }
    };
    let mut retained: Vec<_> = entries
        .iter()
        .map(|entry| Some(entry.name.clone()))
        .collect();
    for (index, name) in indices.into_iter().zip(plan.retained) {
        retained[index] = name.map(&archive_name).transpose()?;
    }
    let mut additions = plan.additions;
    for item in &mut additions {
        item.name = archive_name(std::mem::take(&mut item.name))?;
    }
    Ok(EditMembers {
        retained,
        additions,
    })
}

#[cfg(test)]
pub(crate) fn edit_with_test_barrier(
    path: &Path,
    member: &str,
    input: &Path,
    barrier: impl FnOnce() -> Result<()>,
) -> Result<()> {
    edit_before_publish(
        path,
        ArchiveEdit::Update { member, input },
        None,
        WimCaptureOptions::default(),
        barrier,
    )
}
