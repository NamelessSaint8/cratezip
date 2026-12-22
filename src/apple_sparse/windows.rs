use std::{
    fs::{File, OpenOptions},
    io,
    mem::{size_of, zeroed},
    os::windows::{
        fs::{FileExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle},
    },
    path::Path,
    ptr::{null, null_mut},
};
use windows_sys::{
    Wdk::{
        Foundation::OBJECT_ATTRIBUTES,
        Storage::FileSystem::{
            FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_REPARSE_POINT,
            FILE_SYNCHRONOUS_IO_NONALERT, NtCreateFile,
        },
    },
    Win32::{
        Foundation::{
            OBJ_CASE_INSENSITIVE, OBJ_DONT_REPARSE, RtlNtStatusToDosError,
            STATUS_OBJECT_NAME_NOT_FOUND, UNICODE_STRING,
        },
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DEVICE, FILE_ATTRIBUTE_DIRECTORY,
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_GENERIC_READ, FILE_SHARE_READ, FILE_TYPE_DISK, GetFileInformationByHandle,
            GetFileType,
        },
        System::IO::IO_STATUS_BLOCK,
    },
};

fn validate(file: &File, directory: bool) -> io::Result<()> {
    let handle = file.as_raw_handle();
    // SAFETY: File owns this live handle; the initialized output fits the Win32 API.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { zeroed() };
    if unsafe { GetFileType(handle) } != FILE_TYPE_DISK {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Sparse-bundle member is not a disk file",
        ));
    }
    if unsafe { GetFileInformationByHandle(handle, &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let attributes = info.dwFileAttributes;
    let type_mask = FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DEVICE | FILE_ATTRIBUTE_DIRECTORY;
    match (directory, attributes & type_mask, info.nNumberOfLinks) {
        (true, FILE_ATTRIBUTE_DIRECTORY, _) | (false, 0, 1) => Ok(()),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Sparse-bundle member is a reparse point, hard link, or unexpected file type",
        )),
    }
}

pub(super) fn root(path: &Path) -> io::Result<File> {
    // Remove trailing separators before opening the final component itself.
    let path = path
        .parent()
        .zip(path.file_name())
        .map(|(parent, name)| parent.join(name))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Invalid sparse-bundle root"))?;
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    validate(&file, true)?;
    Ok(file)
}

fn child(parent: &File, component: &str, directory: bool) -> io::Result<Option<File>> {
    // Internal callers only use fixed ASCII names or lowercase hexadecimal
    // numbers. Enforce a single component, never an absolute or ADS path.
    let valid = match component {
        "" | "." | ".." => false,
        _ => component
            .bytes()
            .all(|b| matches!(b, b'.' | b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z')),
    };
    if !valid {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid sparse-bundle child name",
        ));
    }
    let mut wide: Vec<u16> = component.encode_utf16().collect();
    let len: u16 = (wide.len() * size_of::<u16>()).try_into().map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Sparse-bundle child name too long",
        )
    })?;
    let name = UNICODE_STRING {
        Length: len,
        MaximumLength: len,
        Buffer: wide.as_mut_ptr(),
    };
    let attrs = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.as_raw_handle(),
        ObjectName: &name,
        Attributes: OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE,
        SecurityDescriptor: null(),
        SecurityQualityOfService: null(),
    };
    let mut handle = null_mut();
    // SAFETY: All buffers and parent handle remain live for this synchronous
    // call. ObjectName points at exactly Length initialized UTF-16 bytes.
    let mut status_block: IO_STATUS_BLOCK = unsafe { zeroed() };
    let status = unsafe {
        NtCreateFile(
            &mut handle,
            FILE_GENERIC_READ,
            &attrs,
            &mut status_block,
            null(),
            0,
            FILE_SHARE_READ,
            FILE_OPEN,
            FILE_OPEN_REPARSE_POINT
                | FILE_SYNCHRONOUS_IO_NONALERT
                | if directory {
                    FILE_DIRECTORY_FILE
                } else {
                    FILE_NON_DIRECTORY_FILE
                },
            null(),
            0,
        )
    };
    finish_child(status, handle, directory)
}

fn finish_child(
    status: i32,
    handle: windows_sys::Win32::Foundation::HANDLE,
    directory: bool,
) -> io::Result<Option<File>> {
    if status == STATUS_OBJECT_NAME_NOT_FOUND {
        return Ok(None);
    }
    if status < 0 {
        // SAFETY: The conversion function accepts any NTSTATUS.
        return Err(io::Error::from_raw_os_error(
            unsafe { RtlNtStatusToDosError(status) } as i32,
        ));
    }
    if handle.is_null() {
        return Err(io::Error::other("Sparse-bundle open returned no handle"));
    }
    // SAFETY: An NT-success call creates one owned handle; File closes it.
    let file = unsafe { File::from_raw_handle(handle) };
    validate(&file, directory)?;
    Ok(Some(file))
}

pub(super) fn directory(parent: &File, name: &str) -> io::Result<File> {
    child(parent, name, true)?.ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
}

pub(super) fn regular(parent: &File, name: &str) -> io::Result<Option<File>> {
    child(parent, name, false)
}

pub(super) fn read_exact_at(file: &File, mut out: &mut [u8], mut offset: u64) -> io::Result<()> {
    while !out.is_empty() {
        match file.seek_read(out, offset) {
            Ok(0) => return Err(io::Error::from(io::ErrorKind::UnexpectedEof)),
            Ok(n) => {
                out = &mut out[n..];
                offset += n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn child_requires_a_single_ascii_component() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("A9.bZ"), b"band").unwrap();
        let parent = root(folder.path()).unwrap();
        assert!(regular(&parent, "A9.bZ").unwrap().is_some());
        for name in ["", ".", "..", "/file", "a\\b", "a:b", "a\0b", "é"] {
            assert_eq!(
                regular(&parent, name).unwrap_err().kind(),
                io::ErrorKind::InvalidInput,
                "{name:?}"
            );
        }
    }
}
