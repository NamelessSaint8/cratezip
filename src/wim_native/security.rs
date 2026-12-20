use super::open_acl_file;
use anyhow::{Context, Result, ensure};
use std::{
    fs::File,
    io,
    os::windows::io::AsRawHandle,
    path::{Path, PathBuf},
};
use windows_sys::Win32::{
    Foundation::ERROR_INSUFFICIENT_BUFFER,
    Security::{
        Authorization::{SE_FILE_OBJECT, SetSecurityInfo},
        DACL_SECURITY_INFORMATION, GROUP_SECURITY_INFORMATION, GetKernelObjectSecurity, IsValidAcl,
        OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, SACL_SECURITY_INFORMATION,
        SE_DACL_AUTO_INHERIT_REQ, SE_DACL_AUTO_INHERITED, SE_SACL_AUTO_INHERIT_REQ,
        SE_SACL_AUTO_INHERITED, SE_SACL_PRESENT, SetKernelObjectSecurity,
        TOKEN_ACCESS_SYSTEM_SECURITY, UNPROTECTED_DACL_SECURITY_INFORMATION,
    },
    Storage::FileSystem::{READ_CONTROL, WRITE_DAC, WRITE_OWNER},
};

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

fn relative_data<'a>(bytes: &'a [u8], field: usize, kind: &str) -> Result<Option<&'a [u8]>> {
    let offset = u32::from_le_bytes(bytes[field..field + 4].try_into().unwrap()) as usize;
    if offset == 0 {
        return Ok(None);
    }
    ensure!(
        offset >= 20 && offset < bytes.len() && offset.is_multiple_of(4),
        "Invalid WIM {kind} offset"
    );
    Ok(Some(&bytes[offset..]))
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
    let Some(data) = relative_data(bytes, field, "ACL")? else {
        return Ok(Vec::new());
    };
    let header = data.get(..8).context("Incomplete WIM ACL header")?;
    let size = usize::from(u16::from_le_bytes([header[2], header[3]]));
    let acl = data
        .get(..size)
        .filter(|acl| acl.len() >= 8)
        .context("Invalid WIM ACL size")?;
    validate_aces(acl, u16::from_le_bytes([header[4], header[5]]), audit)?;
    ensure!(acl.len().is_multiple_of(4), "Invalid WIM ACL alignment");
    let aligned = aligned_words(acl);
    // The allocation is DWORD-aligned and all ACEs fit its ACL header.
    ensure!(
        unsafe { IsValidAcl(aligned.as_ptr().cast()) } != 0,
        "Windows rejected the WIM ACL"
    );
    Ok(aligned)
}

fn validate_aces(acl: &[u8], count: u16, audit: bool) -> Result<()> {
    let mut cursor = 8usize;
    for _ in 0..count {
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
    Ok(())
}

fn read_sid(bytes: &[u8], field: usize) -> Result<Vec<u32>> {
    let Some(data) = relative_data(bytes, field, "SID")? else {
        return Ok(Vec::new());
    };
    let header = data.get(..8).context("Incomplete WIM SID")?;
    ensure!(header[0] == 1 && header[1] <= 15, "Invalid WIM SID");
    let end = 8 + 4 * usize::from(header[1]);
    Ok(aligned_words(
        data.get(..end).context("Incomplete WIM SID")?,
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
        let flags = dacl.as_ref().map_or(0, |_| DACL_SECURITY_INFORMATION);
        let mut security = Self {
            dacl,
            full: Vec::new(),
            flags,
        };
        if full {
            security.build_full_descriptor(bytes)?;
        }
        Ok(security)
    }

    fn build_full_descriptor(&mut self, bytes: &[u8]) -> Result<()> {
        let owner = read_sid(bytes, 4)?;
        let group = read_sid(bytes, 8)?;
        let control = u16::from_le_bytes([bytes[2], bytes[3]]);
        let audit = if control & SE_SACL_PRESENT != 0 {
            self.flags |= SACL_SECURITY_INFORMATION;
            read_acl(bytes, 12, true)?
        } else {
            Vec::new()
        };

        let [low, high] = preserve_inheritance(control).to_le_bytes();
        self.full
            .extend_from_slice(&[u32::from_le_bytes([1, 0, low, high]), 0, 0, 0, 0]);
        let dacl = self.dacl.as_ref().map_or(&[][..], |d| d.acl.as_slice());
        // DACL and SACL flags are determined by presence bits, including null ACLs.
        for (index, (words, flag)) in [
            (owner.as_slice(), OWNER_SECURITY_INFORMATION),
            (group.as_slice(), GROUP_SECURITY_INFORMATION),
            (audit.as_slice(), 0),
            (dacl, 0),
        ]
        .into_iter()
        .enumerate()
        {
            if !words.is_empty() {
                self.flags |= flag;
                self.full[index + 1] = u32::try_from(self.full.len() * 4)?;
                self.full.extend_from_slice(words);
            }
        }
        Ok(())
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

fn preserve_inheritance(mut control: u16) -> u16 {
    // Request the kernel to preserve the recorded inheritance bits.
    // Applying a backup descriptor must not synthesize child ACEs
    // from the destination's current inheritance.
    if control & SE_DACL_AUTO_INHERITED != 0 {
        control |= SE_DACL_AUTO_INHERIT_REQ;
    }
    if control & SE_SACL_AUTO_INHERITED != 0 {
        control |= SE_SACL_AUTO_INHERIT_REQ;
    }
    control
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
    fn full_descriptor_preserves_null_acls_and_requests_recorded_inheritance() {
        let control = 0x8004 | SE_SACL_PRESENT | SE_DACL_AUTO_INHERITED | SE_SACL_AUTO_INHERITED;
        let [low, high] = control.to_le_bytes();
        let mut source = vec![1, 0, low, high];
        for offset in [20u32, 32, 0, 0] {
            source.extend_from_slice(&offset.to_le_bytes());
        }
        source.extend_from_slice(&[1, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0]); // Everyone.
        source.extend_from_slice(&[1, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0]); // Local system.

        let security = Security::from_descriptor(&source, true).unwrap();
        assert_eq!(
            security.flags,
            OWNER_SECURITY_INFORMATION
                | GROUP_SECURITY_INFORMATION
                | DACL_SECURITY_INFORMATION
                | SACL_SECURITY_INFORMATION
        );
        let mut expected = source.clone();
        expected[2..4].copy_from_slice(
            &(control | SE_DACL_AUTO_INHERIT_REQ | SE_SACL_AUTO_INHERIT_REQ).to_le_bytes(),
        );
        assert_eq!(security.full, aligned_words(&expected));
        assert!(security.dacl.unwrap().acl.is_empty());

        source[4..8].copy_from_slice(&21u32.to_le_bytes());
        assert!(Security::from_descriptor(&source, true).is_err());
    }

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
