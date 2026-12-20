use crate::{
    ArchiveSource, CreateEncryption, Format, InputPaths, Selection, WimCaptureOptions,
    WimImageOptions,
    archive_write::CreationOptions,
    edit_time::UpdateTime,
    require_new_path, seven,
    split::parent_dir,
    wim_image::{EditDentry, EditMetadata, MAX_WRITE_IMAGES, WimArchive, numbered_member},
    wim_write::{MemberMove, MemberPath, WimWriter, empty_image},
};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{File, OpenOptions, Permissions},
    io::{self, Read, Seek},
    num::NonZeroUsize,
    path::{Path, PathBuf},
};
#[path = "edit_members.rs"]
mod edit_members;
#[path = "edit_seven.rs"]
mod edit_seven;
#[path = "edit_zip.rs"]
mod edit_zip;

pub use edit_members::UpdatePolicy;
use edit_members::{EditMembers, ExistingMember, canonical_member, member_plan};
use edit_seven::rewrite_seven;
use edit_zip::rewrite_zip;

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
    edit_before_publish(path, EditRequest::ordinary(edit), || Ok(()))
}

/// Write and return the actual path of a separate update archive.
pub fn write_update_archive(
    base: &Path,
    output: &Path,
    sources: &[PathBuf],
    scope: &Selection,
    policy: UpdatePolicy,
) -> Result<PathBuf> {
    UpdateRequest {
        sources,
        scope,
        policy,
    }
    .write_archive(base, output)
}

/// Source selection and update rules for a separate output archive.
pub struct UpdateRequest<'a> {
    pub sources: &'a [PathBuf],
    pub scope: &'a Selection,
    pub policy: UpdatePolicy,
}

impl UpdateRequest<'_> {
    /// Write a separate update archive and return its actual output path.
    pub fn write_archive(self, base: &Path, output: &Path) -> Result<PathBuf> {
        let format = Format::from_output_path(base)
            .filter(|format| matches!(format, Format::Zip | Format::SevenZip))
            .context("Alternate update outputs require a ZIP or 7z base archive name")?;
        let destination = if output.extension().is_none() {
            output.with_added_extension(format.extension())
        } else {
            output.to_owned()
        };
        require_new_path(&destination)?;
        let mut original = open_update_base(base)?;
        let edit = ArchiveEdit::ApplyUpdate {
            sources: self.sources,
            scope: self.scope,
            policy: self.policy,
        };
        let staged = if let Some((file, _)) = &mut original {
            stage_update(file, &destination, format, edit)?
        } else {
            self.stage_new_update(&destination, format)?
        };
        verify_staged(&staged, None, "Verify the alternate update archive")?;
        if let Some((file, digest)) = &mut original {
            verify_snapshot(file, base, *digest)?;
        } else {
            require_new_path(base).context("Base archive appeared during update")?;
        }
        staged
            .persist_noclobber(&destination)
            .with_context(|| format!("Save archive to {}", destination.display()))?;
        Ok(destination)
    }
    fn stage_new_update(
        self,
        destination: &Path,
        format: Format,
    ) -> Result<tempfile::NamedTempFile> {
        let entries = if self.sources.is_empty() || !self.policy.adds_new_files() {
            Vec::new()
        } else {
            InputPaths::Relative(self.sources).entries(false)?
        };
        CreationOptions::new(CreateEncryption::None, Default::default()).stage(
            &entries,
            destination,
            format,
        )
    }
}

fn open_update_base(base: &Path) -> Result<Option<(File, [u8; 32])>> {
    match base.symlink_metadata() {
        Ok(metadata) => {
            ensure!(metadata.is_file(), "Choose a regular archive file");
            let mut file = File::open(base)?;
            file.try_lock_shared()
                .context("Archive is already being edited or cannot be locked")?;
            check_identity(&file, base)?;
            let digest = fingerprint(&mut file)?;
            Ok(Some((file, digest)))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("Read {}", base.display())),
    }
}

fn stage_update(
    file: &mut File,
    destination: &Path,
    format: Format,
    edit: ArchiveEdit<'_>,
) -> Result<tempfile::NamedTempFile> {
    let new_stage = || {
        tempfile::Builder::new()
            .prefix(".seven-edit-")
            .tempfile_in(parent_dir(destination))
    };
    let mut staged = None;
    // Scan the inputs before creating a temporary archive inside a source directory.
    let slot = &mut staged;
    let target = move || {
        let slot = slot;
        Ok(slot.insert(new_stage()?).as_file_mut())
    };
    let changed = match format {
        Format::Zip => rewrite_zip(file, target, edit)?,
        Format::SevenZip => rewrite_seven(file, target, edit)?,
        _ => unreachable!("validated update format"),
    };
    if changed {
        return staged.context("Missing staged update archive");
    }
    let mut staged = new_stage()?;
    file.rewind()?;
    io::copy(file, staged.as_file_mut())?;
    Ok(staged)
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
    edit_before_publish(path, EditRequest::wim(edit, options, capture), || Ok(()))
}

#[derive(Clone, Copy)]
struct EditRequest<'a> {
    edit: ArchiveEdit<'a>,
    wim_options: Option<WimImageOptions>,
    capture: WimCaptureOptions,
}

impl<'a> EditRequest<'a> {
    fn ordinary(edit: ArchiveEdit<'a>) -> Self {
        Self {
            edit,
            wim_options: None,
            capture: WimCaptureOptions::default(),
        }
    }

    fn wim(edit: ArchiveEdit<'a>, options: WimImageOptions, capture: WimCaptureOptions) -> Self {
        Self {
            edit,
            wim_options: Some(options),
            capture,
        }
    }
}

#[derive(Clone, Copy)]
enum EditFormat {
    Zip,
    SevenZip,
    Wim,
}

fn edit_before_publish(
    path: &Path,
    request: EditRequest<'_>,
    before_publish: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let mut original = open_edit_source(path)?;
    let permissions = original.metadata()?.permissions();
    let format = edit_format(&mut original, path, request)?;
    let snapshot = fingerprint(&mut original)?;
    let mut staged = tempfile::Builder::new()
        .prefix(".seven-edit-")
        .tempfile_in(parent_dir(path))?;
    let changed = match format {
        EditFormat::Zip => rewrite_zip(&mut original, || Ok(staged.as_file_mut()), request.edit),
        EditFormat::SevenZip => {
            rewrite_seven(&mut original, || Ok(staged.as_file_mut()), request.edit)
        }
        EditFormat::Wim => rewrite_wim(WimRewriteRequest {
            original: &mut original,
            path,
            target: staged.as_file_mut(),
            operation: request,
        }),
    }?;
    if !changed {
        return Ok(());
    }
    verify_staged(&staged, Some(permissions), "Verify the replacement archive")?;
    before_publish()?;
    verify_snapshot(&mut original, path, snapshot)?;
    publish(staged, path).with_context(|| format!("Replace {}", path.display()))
}

fn verify_staged(
    staged: &tempfile::NamedTempFile,
    permissions: Option<Permissions>,
    context: &'static str,
) -> Result<()> {
    crate::test(staged.path()).context(context)?;
    if let Some(permissions) = permissions {
        staged.as_file().set_permissions(permissions)?;
    }
    staged.as_file().sync_all().map_err(Into::into)
}

fn open_edit_source(path: &Path) -> Result<File> {
    ensure!(
        path.symlink_metadata()?.is_file(),
        "Choose a regular archive file"
    );
    let original = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .with_context(|| format!("Open {} for editing", path.display()))?;
    original
        .try_lock()
        .context("Archive is already being edited or cannot be locked")?;
    check_identity(&original, path)?;
    Ok(original)
}

fn edit_format(original: &mut File, path: &Path, request: EditRequest<'_>) -> Result<EditFormat> {
    let extension = path
        .extension()
        .and_then(|part| part.to_str())
        .unwrap_or_default();
    let mut magic = [0u8; 6];
    original.read_exact(&mut magic)?;
    let format = match (extension.to_ascii_lowercase().as_str(), &magic) {
        ("zip", [b'P', b'K', 3, 4, ..] | [b'P', b'K', 5, 6, ..]) => EditFormat::Zip,
        ("7z", magic) if magic == seven::MAGIC => EditFormat::SevenZip,
        ("wim", b"MSWIM\0") => EditFormat::Wim,
        _ => anyhow::bail!("Editing requires a single-file ZIP, 7z or WIM archive"),
    };
    let is_wim = matches!(format, EditFormat::Wim);
    request.capture.validate(is_wim)?;
    if is_wim {
        ensure!(
            !matches!(request.edit, ArchiveEdit::ApplyUpdate { .. }),
            "Custom update actions require a ZIP or 7z archive"
        );
    } else {
        ensure!(
            request.wim_options.is_none()
                && !matches!(request.edit, ArchiveEdit::DeleteWimImage(_)),
            "Image selection requires a WIM archive"
        );
    }
    Ok(format)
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

fn verify_snapshot(file: &mut File, path: &Path, snapshot: [u8; 32]) -> Result<()> {
    check_identity(file, path)?;
    ensure!(
        fingerprint(file)? == snapshot,
        "Archive changed during editing"
    );
    check_identity(file, path)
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

struct WimRewriteRequest<'a> {
    original: &'a File,
    path: &'a Path,
    target: &'a mut File,
    operation: EditRequest<'a>,
}

fn rewrite_wim(request: WimRewriteRequest<'_>) -> Result<bool> {
    let operation = request.operation;
    let source = ArchiveSource::from_file(request.original.try_clone()?, request.path)?;
    let (mut archive, mut metadata) = WimArchive::open_for_edit(source, request.path)?;
    let attributes = take_wim_attributes(&mut metadata);
    let entries = wim_entries(&archive, &attributes)?;
    let compact = deleted_wim_image(operation.edit, metadata.images.len())?;
    let plan = wim_plan(&entries, operation, metadata.images.len(), compact)?;
    if matches!(operation.edit, ArchiveEdit::AddNewer(_)) && plan.additions.is_empty() {
        return Ok(false);
    }
    let mut state = WimEditState {
        entries,
        plan,
        attributes,
        compact,
        capture: operation.capture,
        deletes_members: WimEditState::deletes_wim_members(operation.edit),
    };
    state.apply_metadata(&mut metadata)?;
    let mut writer = WimWriter::new(request.target, metadata, operation.capture)?;
    writer.retain_roots(&mut archive, &state.replacing_root_streams()?)?;
    state.write_members(&mut writer, &mut archive)?;
    writer.finish()?;
    Ok(true)
}

struct WimEditState {
    entries: Vec<ExistingMember>,
    plan: EditMembers,
    attributes: BTreeMap<String, EditDentry>,
    compact: Option<usize>,
    capture: WimCaptureOptions,
    deletes_members: bool,
}

fn take_wim_attributes(metadata: &mut EditMetadata) -> BTreeMap<String, EditDentry> {
    metadata
        .images
        .iter_mut()
        .enumerate()
        .flat_map(|(index, image)| {
            std::mem::take(&mut image.items)
                .into_iter()
                .map(move |item| (format!("{}/{}", index + 1, item.entry.path), item))
        })
        .collect()
}

fn wim_entries(
    archive: &WimArchive,
    attributes: &BTreeMap<String, EditDentry>,
) -> Result<Vec<ExistingMember>> {
    archive
        .entries
        .iter()
        .map(|entry| {
            let item = attributes.get(&entry.name).map(|item| &item.entry);
            Ok(ExistingMember {
                name: canonical_member(&entry.name)?,
                directory: item.map_or(true, |item| item.is_directory()),
                size: entry.size,
                modified: item
                    .filter(|item| item.last_write_time != 0)
                    .map(|item| UpdateTime::FileTime(item.last_write_time.into())),
            })
        })
        .collect()
}

fn deleted_wim_image(edit: ArchiveEdit<'_>, image_count: usize) -> Result<Option<usize>> {
    let ArchiveEdit::DeleteWimImage(number) = edit else {
        return Ok(None);
    };
    ensure!(
        number.get() <= image_count,
        "Choose an existing WIM image number"
    );
    Ok(Some(number.get() - 1))
}

fn wim_plan(
    entries: &[ExistingMember],
    request: EditRequest<'_>,
    image_count: usize,
    compact: Option<usize>,
) -> Result<EditMembers> {
    match compact {
        Some(deleted) => compacted_wim_plan(entries, deleted),
        None => wim_edit_plan(entries, request, image_count),
    }
}

fn compacted_wim_plan(entries: &[ExistingMember], deleted: usize) -> Result<EditMembers> {
    let retained = entries
        .iter()
        .map(|entry| {
            let (image, _) = numbered_member(&entry.name)?;
            Ok((image != deleted).then(|| entry.name.clone()))
        })
        .collect::<Result<_>>()?;
    Ok(EditMembers {
        retained,
        additions: Vec::new(),
    })
}

impl WimEditState {
    fn apply_metadata(&self, metadata: &mut EditMetadata) -> Result<()> {
        let (last_image, removed_boot) = Self::wim_destinations(
            &self.entries,
            &self.plan,
            self.deletes_members,
            metadata.boot_index,
        )?;
        match self.compact {
            Some(deleted) => Self::remove_wim_image(metadata, deleted),
            None => metadata.images.resize_with(last_image, empty_image),
        }
        if removed_boot || metadata.boot_index as usize > metadata.images.len() {
            metadata.boot_index = 0;
        }
        Ok(())
    }

    fn wim_destinations(
        entries: &[ExistingMember],
        plan: &EditMembers,
        deletes_members: bool,
        boot_index: u32,
    ) -> Result<(usize, bool)> {
        let mut last_image = 0;
        let mut removed_boot = false;
        for (entry, destination) in entries.iter().zip(&plan.retained) {
            let (source_image, source_path) = numbered_member(&entry.name)?;
            match destination {
                Some(name) => {
                    last_image = last_image.max(Self::validate_wim_destination(
                        source_image,
                        source_path,
                        name,
                    )?)
                }
                None if deletes_members && source_path.is_empty() => {
                    removed_boot |= source_image + 1 == boot_index as usize;
                }
                None => {}
            }
        }
        for item in &plan.additions {
            last_image = last_image.max(Self::validate_wim_addition(item)?);
        }
        Ok((last_image, removed_boot))
    }

    fn validate_wim_destination(
        source_image: usize,
        source_path: &str,
        name: &str,
    ) -> Result<usize> {
        let (image, member) = numbered_member(name)?;
        ensure!(
            source_path.is_empty() == member.is_empty()
                && (!source_path.is_empty() || source_image == image),
            "Renaming a WIM image root is unsupported"
        );
        Ok(image + 1)
    }

    fn deletes_wim_members(edit: ArchiveEdit<'_>) -> bool {
        matches!(
            edit,
            ArchiveEdit::Delete { .. }
                | ArchiveEdit::DeleteSelected(_)
                | ArchiveEdit::DeleteWimImage(_)
        )
    }

    fn validate_wim_addition(item: &crate::InputEntry) -> Result<usize> {
        let (image, name) = numbered_member(&item.name)?;
        ensure!(
            !name.is_empty() || item.directory,
            "A numbered WIM image root must be a directory"
        );
        Ok(image + 1)
    }

    fn remove_wim_image(metadata: &mut EditMetadata, deleted: usize) {
        metadata.images.remove(deleted);
        if deleted + 1 < metadata.boot_index as usize {
            metadata.boot_index -= 1;
        }
    }

    fn replacing_root_streams(&self) -> Result<BTreeSet<usize>> {
        if !self.capture.streams {
            return Ok(BTreeSet::new());
        }
        let mut roots = BTreeSet::new();
        for item in &self.plan.additions {
            let (image, name) = numbered_member(&item.name)?;
            if name.is_empty() {
                roots.insert(image);
            }
        }
        Ok(roots)
    }

    fn write_members(
        &mut self,
        writer: &mut WimWriter<'_>,
        archive: &mut WimArchive,
    ) -> Result<()> {
        for movement in self.retain_members(writer, archive)? {
            writer.move_member(archive, movement)?;
        }
        self.plan.retained = Vec::new();
        self.retain_resources(writer, archive)?;
        add_wim_members(
            writer,
            std::mem::take(&mut self.plan.additions),
            &mut self.attributes,
        )
    }

    fn retain_members(
        &mut self,
        writer: &mut WimWriter<'_>,
        archive: &mut WimArchive,
    ) -> Result<Vec<MemberMove<'_>>> {
        let mut moves = Vec::new();
        for (entry, name) in self.entries.drain(..).zip(&self.plan.retained) {
            let Some(name) = name.as_deref() else {
                continue;
            };
            let Some(item) = self.attributes.remove(&entry.name) else {
                continue;
            };
            let (image, member) = numbered_member(name)?;
            let (source, _) = numbered_member(&entry.name)?;
            if image != source {
                moves.push(MemberMove {
                    source,
                    destination: MemberPath {
                        image,
                        name: member,
                    },
                    entry: item,
                });
                continue;
            }
            let image = image - usize::from(self.compact.is_some_and(|deleted| image > deleted));
            writer.retain_member(
                archive,
                MemberPath {
                    image,
                    name: member,
                },
                item,
            )?;
        }
        Ok(moves)
    }

    fn retain_resources(&self, writer: &mut WimWriter<'_>, archive: &mut WimArchive) -> Result<()> {
        if self.capture.streams {
            return Ok(());
        }
        for item in self.plan.additions.iter().filter(|item| !item.symlink) {
            if let Some(previous) = self.attributes.get(&item.name) {
                writer.retain_resources(archive, &previous.entry, true)?;
            }
        }
        Ok(())
    }
}

fn add_wim_members(
    writer: &mut WimWriter<'_>,
    additions: Vec<crate::InputEntry>,
    attributes: &mut BTreeMap<String, EditDentry>,
) -> Result<()> {
    for item in additions {
        let (image, member) = numbered_member(&item.name)?;
        let previous = attributes.remove(&item.name);
        writer.add(
            MemberPath {
                image,
                name: member,
            },
            &item,
            previous,
        )?;
    }
    Ok(())
}

fn wim_edit_plan(
    entries: &[ExistingMember],
    request: EditRequest<'_>,
    image_count: usize,
) -> Result<EditMembers> {
    let options = request.wim_options.unwrap_or_default();
    let Some(image) = options
        .number
        .map(|number| number.get())
        .or_else(|| (image_count == 1 && !options.show_number).then_some(1))
    else {
        return member_plan(entries, request.edit, request.capture.symlinks);
    };
    validate_wim_image(image, request.edit, image_count)?;
    let view = WimView::new(entries, image, options.show_number);
    let plan = member_plan(&view.visible, request.edit, request.capture.symlinks)?;
    view.translate(entries, plan)
}

fn validate_wim_image(image: usize, edit: ArchiveEdit<'_>, image_count: usize) -> Result<()> {
    let adds = matches!(
        edit,
        ArchiveEdit::Add(_) | ArchiveEdit::AddOrReplace(_) | ArchiveEdit::AddNewer(_)
    );
    ensure!(
        image <= MAX_WRITE_IMAGES && (adds || image <= image_count),
        "Choose an existing WIM image number for edits or a supported number for additions"
    );
    Ok(())
}

struct WimView {
    root: String,
    prefix: String,
    show_number: bool,
    indices: Vec<usize>,
    visible: Vec<ExistingMember>,
}

impl WimView {
    fn new(entries: &[ExistingMember], image: usize, show_number: bool) -> Self {
        let root = image.to_string();
        let prefix = format!("{root}/");
        let mut view = Self {
            root,
            prefix,
            show_number,
            indices: Vec::new(),
            visible: Vec::new(),
        };
        for (index, entry) in entries.iter().enumerate() {
            if let Some(name) = view.member_name(entry) {
                view.indices.push(index);
                view.visible.push(ExistingMember {
                    name,
                    ..entry.clone()
                });
            }
        }
        view
    }

    fn member_name(&self, entry: &ExistingMember) -> Option<String> {
        if self.show_number && entry.name == self.root {
            return Some(entry.name.clone());
        }
        let relative = entry.name.strip_prefix(&self.prefix)?;
        Some(if self.show_number {
            entry.name.clone()
        } else {
            relative.to_owned()
        })
    }

    fn translate(&self, entries: &[ExistingMember], plan: EditMembers) -> Result<EditMembers> {
        let mut retained: Vec<Option<String>> = entries
            .iter()
            .map(|entry| Some(entry.name.clone()))
            .collect();
        for (index, name) in self.indices.iter().copied().zip(plan.retained) {
            retained[index] = name.map(|name| self.archive_name(name)).transpose()?;
        }
        let additions = plan
            .additions
            .into_iter()
            .map(|mut item| {
                item.name = self.archive_name(std::mem::take(&mut item.name))?;
                Ok(item)
            })
            .collect::<Result<_>>()?;
        Ok(EditMembers {
            retained,
            additions,
        })
    }

    fn archive_name(&self, name: String) -> Result<String> {
        if !self.show_number {
            return Ok(format!("{}{name}", self.prefix));
        }
        ensure!(
            name == self.root || name.starts_with(&self.prefix),
            "Edit paths must stay in the selected WIM image"
        );
        Ok(name)
    }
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
        EditRequest::ordinary(ArchiveEdit::Update { member, input }),
        barrier,
    )
}
