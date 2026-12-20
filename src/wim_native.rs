use anyhow::{Context, Result, ensure};
use std::{
    fs::{File, OpenOptions},
    io,
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::{Component, Path, Prefix},
};
use windows_sys::Win32::{
    Foundation::{ERROR_HANDLE_EOF, HANDLE, INVALID_HANDLE_VALUE},
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_WRITE_ATTRIBUTES, FindClose, FindFirstStreamW, FindNextStreamW,
        GetFileInformationByHandle, READ_CONTROL, WIN32_FIND_STREAM_DATA,
    },
    System::{IO::DeviceIoControl, Ioctl::FSCTL_SET_REPARSE_POINT},
};

mod security;
pub(crate) use security::{RestoreAcls, capture_security};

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
        check_stream_end()?;
        return Ok(Vec::new());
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
        if let Some(stream) = stream_record(&data)? {
            names.push(stream);
        }
        // The enumeration handle and stream data buffer are both live.
        if unsafe { FindNextStreamW(streams.0, (&mut data as *mut WIN32_FIND_STREAM_DATA).cast()) }
            == 0
        {
            check_stream_end()?;
            break;
        }
    }
    names.sort_unstable();
    Ok(names)
}

fn check_stream_end() -> Result<()> {
    let error = io::Error::last_os_error();
    if error.raw_os_error() != Some(ERROR_HANDLE_EOF as i32) {
        return Err(error.into());
    }
    Ok(())
}

fn stream_record(data: &WIN32_FIND_STREAM_DATA) -> Result<Option<(String, u64)>> {
    let end = data
        .cStreamName
        .iter()
        .position(|&unit| unit == 0)
        .context("Invalid Windows stream name length")?;
    let full = String::from_utf16(&data.cStreamName[..end])?;
    let Some(name) = full
        .strip_prefix(':')
        .and_then(|name| name.strip_suffix(":$DATA"))
        .filter(|name| !name.is_empty())
    else {
        return Ok(None);
    };
    crate::archive_paths::validate_stream_name(name)?;
    Ok(Some((name.to_owned(), u64::try_from(data.StreamSize)?)))
}

fn open_acl_file(path: &Path, access: u32) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(access)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

#[cfg(test)]
mod tests;
