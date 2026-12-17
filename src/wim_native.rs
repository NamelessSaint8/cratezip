use anyhow::{Context, Result, ensure};
use std::{
    fs::{File, OpenOptions},
    io,
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::{Component, Path, PathBuf, Prefix},
};
use windows_sys::Win32::{
    Foundation::{ERROR_HANDLE_EOF, ERROR_INSUFFICIENT_BUFFER, HANDLE, INVALID_HANDLE_VALUE},
    Security::{
        Authorization::{SE_FILE_OBJECT, SetSecurityInfo},
        DACL_SECURITY_INFORMATION, GROUP_SECURITY_INFORMATION, GetKernelObjectSecurity, IsValidAcl,
        OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, SACL_SECURITY_INFORMATION,
        SE_DACL_AUTO_INHERIT_REQ, SE_DACL_AUTO_INHERITED, SE_SACL_AUTO_INHERIT_REQ,
        SE_SACL_AUTO_INHERITED, SE_SACL_PRESENT, SetKernelObjectSecurity,
        TOKEN_ACCESS_SYSTEM_SECURITY, UNPROTECTED_DACL_SECURITY_INFORMATION,
    },
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_WRITE_ATTRIBUTES, FindClose, FindFirstStreamW, FindNextStreamW,
        GetFileInformationByHandle, READ_CONTROL, WIN32_FIND_STREAM_DATA, WRITE_DAC, WRITE_OWNER,
    },
    System::{IO::DeviceIoControl, Ioctl::FSCTL_SET_REPARSE_POINT},
};

pub(crate) fn create_junction(target: &Path, path: &Path) -> Result<()> {
    let Some(Component::Prefix(prefix)) = target.components().next() else {
        anyhow::bail!("WIM junction target must use a local drive");
    };
    let skip = match prefix.kind() {
        Prefix::Disk(_) => 0,
        Prefix::VerbatimDisk(_) => 4,
        _ => anyhow::bail!("WIM junction target must use a local drive"),
    };
    let name: Vec<_> = target.as_os_str().encode_wide().skip(skip).collect();
    let substitute: Vec<_> = "\\??\\"
        .encode_utf16()
        .chain(name.iter().copied())
        .collect();
    let substitute_length = u16::try_from(substitute.len() * 2)?;
    let name_length = u16::try_from(name.len() * 2)?;
    let data_length = 12 + usize::from(substitute_length) + usize::from(name_length);
    ensure!(
        data_length <= crate::wim_links::MAX_REPARSE_DATA as usize,
        "WIM junction target is too long"
    );
    let mut buffer = crate::wim_links::JUNCTION_TAG.to_le_bytes().to_vec();
    for field in [
        data_length as u16,
        0,
        0,
        substitute_length,
        substitute_length + 2,
        name_length,
    ] {
        buffer.extend_from_slice(&field.to_le_bytes());
    }
    for unit in substitute.into_iter().chain([0]).chain(name).chain([0]) {
        buffer.extend_from_slice(&unit.to_le_bytes());
    }
    std::fs::create_dir(path)?;
    let file = open_acl_file(path, FILE_WRITE_ATTRIBUTES)?;
    let mut returned = 0;
    // The handle is for the new directory, opened with reparse-point access.
    // The complete, bounded reparse buffer stays live for this call.
    if unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            FSCTL_SET_REPARSE_POINT,
            buffer.as_ptr().cast(),
            buffer.len() as u32,
            std::ptr::null_mut(),
            0,
            &mut returned,
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}

pub(crate) fn open_source(path: &Path, directory: bool, security: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options
        .read(!directory)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
    if directory {
        options.access_mode(if security { READ_CONTROL } else { 0 });
    }
    options.open(path)
}

pub(crate) fn source_identity(file: &File) -> Result<((u64, u64), u64)> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // The handle stays open and the buffer has the layout required by Win32.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    Ok((
        (u64::from(info.dwVolumeSerialNumber), index),
        u64::from(info.nNumberOfLinks),
    ))
}

pub(crate) fn capture_security(file: &File) -> Result<Vec<u8>> {
    security_descriptor(
        file,
        OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
    )
}

fn security_descriptor(file: &File, flags: u32) -> Result<Vec<u8>> {
    let mut size = 0;
    // A zero-sized buffer asks Windows for the required descriptor size.
    if unsafe {
        GetKernelObjectSecurity(
            file.as_raw_handle(),
            flags,
            std::ptr::null_mut(),
            0,
            &mut size,
        )
    } == 0
    {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_INSUFFICIENT_BUFFER as i32) {
            return Err(error.into());
        }
    }
    ensure!(
        (20..=128 * 1024).contains(&size),
        "Invalid Windows security descriptor size"
    );
    let mut storage = vec![0u32; (size as usize).div_ceil(4)];
    let capacity = size;
    // Storage is DWORD-aligned and spans the requested byte count.
    if unsafe {
        GetKernelObjectSecurity(
            file.as_raw_handle(),
            flags,
            storage.as_mut_ptr().cast(),
            capacity,
            &mut size,
        )
    } == 0
    {
        return Err(io::Error::last_os_error().into());
    }
    ensure!(
        size <= capacity,
        "Windows security descriptor exceeds its buffer"
    );
    let mut bytes: Vec<_> = storage.into_iter().flat_map(u32::to_le_bytes).collect();
    bytes.truncate(size as usize);
    Ok(bytes)
}

pub(crate) fn named_streams(path: &Path) -> Result<Vec<(String, u64)>> {
    let filename: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut data = WIN32_FIND_STREAM_DATA::default();
    // Both pointers refer to live buffers of the required types.
    let handle = unsafe {
        FindFirstStreamW(
            filename.as_ptr(),
            0,
            (&mut data as *mut WIN32_FIND_STREAM_DATA).cast(),
            0,
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_HANDLE_EOF as i32) {
            return Ok(Vec::new());
        }
        return Err(error.into());
    }
    struct Streams(HANDLE);
    impl Drop for Streams {
        fn drop(&mut self) {
            // This is the enumeration handle returned by FindFirstStreamW.
            unsafe { FindClose(self.0) };
        }
    }
    let streams = Streams(handle);
    let mut names = Vec::new();
    loop {
        let end = data
            .cStreamName
            .iter()
            .position(|&unit| unit == 0)
            .context("Invalid Windows stream name length")?;
        let full = String::from_utf16(&data.cStreamName[..end])?;
        if let Some(name) = full
            .strip_prefix(':')
            .and_then(|name| name.strip_suffix(":$DATA"))
            && !name.is_empty()
        {
            crate::wim_restore::validate_stream_name(name)?;
            names.push((name.to_owned(), u64::try_from(data.StreamSize)?));
        }
        // The enumeration handle and stream data buffer are both live.
        if unsafe { FindNextStreamW(streams.0, (&mut data as *mut WIN32_FIND_STREAM_DATA).cast()) }
            == 0
        {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_HANDLE_EOF as i32) {
                return Err(error.into());
            }
            names.sort_unstable();
            return Ok(names);
        }
    }
}

struct Dacl {
    acl: Vec<u32>,
    flags: u32,
}

impl Dacl {
    fn from_descriptor(bytes: &[u8]) -> Result<Option<Self>> {
        const SELF_RELATIVE: u16 = 0x8000;
        const DACL_PRESENT: u16 = 0x0004;
        const DACL_PROTECTED: u16 = 0x1000;
        ensure!(
            bytes.len() >= 20 && bytes[0] == 1,
            "Invalid WIM security descriptor"
        );
        let control = u16::from_le_bytes([bytes[2], bytes[3]]);
        ensure!(
            control & SELF_RELATIVE != 0,
            "WIM security descriptor must be self-relative"
        );
        if control & DACL_PRESENT == 0 {
            return Ok(None);
        }

        let acl = read_acl(bytes, 16, false)?;
        let protection = if control & DACL_PROTECTED != 0 {
            PROTECTED_DACL_SECURITY_INFORMATION
        } else {
            UNPROTECTED_DACL_SECURITY_INFORMATION
        };
        Ok(Some(Self {
            acl,
            flags: DACL_SECURITY_INFORMATION | protection,
        }))
    }

    fn make_aces_explicit(&mut self) {
        if self.acl.is_empty() {
            return;
        }
        let count = self.acl[1] as u16;
        let mut cursor = 2;
        for _ in 0..count {
            let mut header = self.acl[cursor].to_le_bytes();
            let length = usize::from(u16::from_le_bytes([header[2], header[3]]));
            // Windows removes inherited ACEs when protecting an ACL unless
            // the saved entries are made explicit first.
            header[1] &= !0x10;
            self.acl[cursor] = u32::from_le_bytes(header);
            cursor += length / 4;
        }
    }

    fn restore_access(&self, file: &File) -> Result<()> {
        // Restore access without recalculating permissions through a parent.
        let offset = if self.acl.is_empty() { 0 } else { 20 };
        let control = u32::from_le_bytes([1, 0, 4, 0x90]);
        let mut descriptor = vec![control, 0, 0, 0, offset];
        descriptor.extend_from_slice(&self.acl);
        restore_descriptor(file, DACL_SECURITY_INFORMATION, &mut descriptor)
    }
}

fn relative_offset(bytes: &[u8], field: usize) -> usize {
    u32::from_le_bytes(bytes[field..field + 4].try_into().unwrap()) as usize
}

fn aligned_words(bytes: &[u8]) -> Vec<u32> {
    bytes
        .chunks(4)
        .map(|chunk| {
            let mut word = [0; 4];
            word[..chunk.len()].copy_from_slice(chunk);
            u32::from_le_bytes(word)
        })
        .collect()
}

fn read_acl(bytes: &[u8], field: usize, audit: bool) -> Result<Vec<u32>> {
    let offset = relative_offset(bytes, field);
    if offset != 0 {
        ensure!(
            offset >= 20 && offset < bytes.len() && offset.is_multiple_of(4),
            "Invalid WIM ACL offset"
        );
        let header = bytes
            .get(offset..offset + 8)
            .context("Incomplete WIM ACL header")?;
        let size = usize::from(u16::from_le_bytes([header[2], header[3]]));
        let acl = bytes
            .get(offset..offset + size)
            .filter(|acl| acl.len() >= 8)
            .context("Invalid WIM ACL size")?;
        let mut cursor = 8usize;
        for _ in 0..u16::from_le_bytes([header[4], header[5]]) {
            let ace = acl
                .get(cursor..cursor + 4)
                .context("Incomplete WIM ACE header")?;
            let size = usize::from(u16::from_le_bytes([ace[2], ace[3]]));
            ensure!(
                size >= 4 && size.is_multiple_of(4) && cursor + size <= acl.len(),
                "Invalid WIM ACE bounds"
            );
            ensure!(
                !audit || matches!(ace[0], 2 | 7 | 13 | 15),
                "Unsupported ACE type in WIM audit ACL"
            );
            cursor += size;
        }
        ensure!(acl.len().is_multiple_of(4), "Invalid WIM ACL alignment");
        let aligned = aligned_words(acl);
        // The allocation is DWORD-aligned and all ACEs fit its ACL header.
        ensure!(
            unsafe { IsValidAcl(aligned.as_ptr().cast()) } != 0,
            "Windows rejected the WIM ACL"
        );
        Ok(aligned)
    } else {
        Ok(Vec::new())
    }
}

fn read_sid(bytes: &[u8], field: usize) -> Result<Vec<u32>> {
    let offset = relative_offset(bytes, field);
    if offset == 0 {
        return Ok(Vec::new());
    }
    ensure!(
        offset >= 20 && offset < bytes.len() && offset.is_multiple_of(4),
        "Invalid WIM SID offset"
    );
    let header = bytes
        .get(offset..offset + 8)
        .context("Incomplete WIM SID")?;
    ensure!(header[0] == 1 && header[1] <= 15, "Invalid WIM SID");
    let end = offset + 8 + 4 * usize::from(header[1]);
    Ok(aligned_words(
        bytes.get(offset..end).context("Incomplete WIM SID")?,
    ))
}

struct Security {
    dacl: Option<Dacl>,
    full: Vec<u32>,
    flags: u32,
}

impl Security {
    fn from_descriptor(bytes: &[u8], full: bool) -> Result<Self> {
        let dacl = Dacl::from_descriptor(bytes)?;
        let mut flags = if dacl.is_some() {
            DACL_SECURITY_INFORMATION
        } else {
            0
        };
        let mut descriptor = Vec::new();
        if full {
            let owner = read_sid(bytes, 4)?;
            let group = read_sid(bytes, 8)?;
            let mut control = u16::from_le_bytes([bytes[2], bytes[3]]);
            let audit = if control & SE_SACL_PRESENT != 0 {
                flags |= SACL_SECURITY_INFORMATION;
                read_acl(bytes, 12, true)?
            } else {
                Vec::new()
            };
            if !owner.is_empty() {
                flags |= OWNER_SECURITY_INFORMATION;
            }
            if !group.is_empty() {
                flags |= GROUP_SECURITY_INFORMATION;
            }

            // Request the kernel to preserve the recorded inheritance bits.
            // Applying a backup descriptor must not synthesize child ACEs
            // from the destination's current inheritance.
            if control & SE_DACL_AUTO_INHERITED != 0 {
                control |= SE_DACL_AUTO_INHERIT_REQ;
            }
            if control & SE_SACL_AUTO_INHERITED != 0 {
                control |= SE_SACL_AUTO_INHERIT_REQ;
            }
            let [low, high] = control.to_le_bytes();
            descriptor.extend_from_slice(&[u32::from_le_bytes([1, 0, low, high]), 0, 0, 0, 0]);
            let dacl_words = dacl.as_ref().map_or(&[][..], |d| d.acl.as_slice());
            for (index, words) in [&owner, &group, &audit, dacl_words].into_iter().enumerate() {
                if !words.is_empty() {
                    descriptor[index + 1] = u32::try_from(descriptor.len() * 4)?;
                    descriptor.extend_from_slice(words);
                }
            }
        }
        Ok(Self {
            dacl,
            full: descriptor,
            flags,
        })
    }

    fn access(&self) -> u32 {
        let mut access = WRITE_DAC;
        if self.flags & (OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION) != 0 {
            access |= WRITE_OWNER;
        }
        if self.flags & SACL_SECURITY_INFORMATION != 0 {
            access |= TOKEN_ACCESS_SYSTEM_SECURITY;
        }
        access
    }

    fn snapshot_flags(&self) -> u32 {
        self.flags & !DACL_SECURITY_INFORMATION
    }

    fn apply(&mut self, file: &File) -> Result<()> {
        if !self.full.is_empty() {
            return restore_descriptor(file, self.flags, &mut self.full);
        }
        let dacl = self
            .dacl
            .as_ref()
            .context("Missing staged discretionary ACL")?;
        let acl = if dacl.acl.is_empty() {
            std::ptr::null()
        } else {
            dacl.acl.as_ptr().cast()
        };
        // The handle refers to a staged file and the validated ACL lives
        // through the call. Owner, group and audit permissions are untouched.
        let status = unsafe {
            SetSecurityInfo(
                file.as_raw_handle(),
                SE_FILE_OBJECT,
                dacl.flags,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                acl,
                std::ptr::null(),
            )
        };
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status as i32).into());
        }
        Ok(())
    }
}

fn restore_descriptor(file: &File, flags: u32, descriptor: &mut [u32]) -> Result<()> {
    // The caller supplies a self-relative descriptor built from a
    // validated ACL or captured from this staging object by Windows.
    if unsafe {
        SetKernelObjectSecurity(file.as_raw_handle(), flags, descriptor.as_mut_ptr().cast())
    } == 0
    {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}

#[derive(Default)]
pub(crate) struct RestoreAcls {
    changes: Vec<AclChange>,
    applied: bool,
}

struct AclChange {
    file: Option<File>,
    path: PathBuf,
    original: Dacl,
    original_extra: Vec<u32>,
    target: Security,
}

impl AclChange {
    fn rollback(&mut self, file: &File) -> Result<()> {
        let access = self.original.restore_access(file);
        let flags = self.target.snapshot_flags();
        if flags != 0 {
            restore_descriptor(file, flags, &mut self.original_extra)?;
        }
        access
    }
}

fn open_acl_file(path: &Path, access: u32) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(access)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

impl RestoreAcls {
    pub(crate) fn prepare(&mut self, path: &Path, bytes: &[u8], full: bool) -> Result<()> {
        let target = Security::from_descriptor(bytes, full)?;
        if target.flags != 0 {
            let file = open_acl_file(path, READ_CONTROL | target.access())?;
            let flags = target.snapshot_flags();
            let original_extra = if flags == 0 {
                Vec::new()
            } else {
                aligned_words(&security_descriptor(&file, flags)?)
            };
            let mut original =
                Dacl::from_descriptor(&security_descriptor(&file, DACL_SECURITY_INFORMATION)?)?
                    .context("The staged file has no discretionary ACL to restore on failure")?;
            // Cleanup needs the original access immediately, without
            // recalculating inheritance from an already modified parent.
            original.make_aces_explicit();
            self.changes.push(AclChange {
                file: Some(file),
                path: path.to_owned(),
                original,
                original_extra,
                target,
            });
        }
        Ok(())
    }

    pub(crate) fn apply(&mut self, mut check: impl FnMut() -> Result<()>) -> Result<()> {
        self.changes
            .sort_by_key(|change| change.path.components().count());
        self.applied = true;
        for change in &mut self.changes {
            check()?;
            change
                .target
                .apply(change.file.as_ref().context("Missing staged ACL handle")?)
                .with_context(|| {
                    format!("Apply archived permissions to {}", change.path.display())
                })?;
        }
        // NTFS can deny renaming a directory with open descendant handles.
        // Verify rollback access before releasing any of the original handles.
        for change in &self.changes {
            check()?;
            open_acl_file(&change.path, change.target.access())
                .with_context(|| format!("Retain rollback access to {}", change.path.display()))?;
        }
        for change in &mut self.changes {
            change.file = None;
        }
        Ok(())
    }

    pub(crate) fn commit(&mut self) {
        self.applied = false;
        self.changes.clear();
    }
}

impl Drop for RestoreAcls {
    fn drop(&mut self) {
        if self.applied {
            for change in &mut self.changes {
                let result = change
                    .file
                    .take()
                    .map_or_else(|| open_acl_file(&change.path, change.target.access()), Ok)
                    .map_err(anyhow::Error::from)
                    .and_then(|file| change.rollback(&file));
                if let Err(error) = result {
                    eprintln!(
                        "Restore staging access for {}: {error}",
                        change.path.display()
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staged_dacl_is_rolled_back_on_cancellation_or_abandonment() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("file.txt");
        std::fs::write(&path, "staged").unwrap();
        // This protected DACL allows metadata and ACL access to the
        // disposable fixture, while withholding access to the file data.
        let mut target = vec![1, 0, 4, 0x90];
        target.extend_from_slice(&[0; 12]);
        target.extend_from_slice(&20u32.to_le_bytes());
        target.extend_from_slice(&[2, 0, 28, 0, 1, 0, 0, 0]);
        target.extend_from_slice(&[0, 0, 20, 0]);
        use windows_sys::Win32::Storage::FileSystem::{FILE_READ_ATTRIBUTES, SYNCHRONIZE};
        target.extend_from_slice(
            &(WRITE_DAC | READ_CONTROL | FILE_READ_ATTRIBUTES | SYNCHRONIZE).to_le_bytes(),
        );
        target.extend_from_slice(&[1, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0]); // Everyone (S-1-1-0).

        for (full, cancel) in [(false, true), (false, false), (true, true), (true, false)] {
            let mut acls = RestoreAcls::default();
            acls.prepare(&path, &target, full).unwrap();
            let mut checks = 0;
            let result = acls.apply(|| {
                checks += 1;
                ensure!(!cancel || checks == 1, "Synthetic cancellation");
                Ok(())
            });
            assert_eq!(result.is_err(), cancel, "{result:?}");
            assert_eq!(
                std::fs::read(&path).unwrap_err().kind(),
                io::ErrorKind::PermissionDenied
            );
            drop(acls);
            assert_eq!(std::fs::read(&path).unwrap(), b"staged");
        }
    }
}
