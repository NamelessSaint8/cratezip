use super::abi::*;
use std::{
    ffi::OsString,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::PathBuf,
    ptr::NonNull,
};

pub(super) const MAX_WIDE: usize = 32_768;
pub(super) const OPEN_COMMAND_LINE: i32 = 4;
pub(super) const OPEN_ANALYSE: i32 = 9;

impl AnalyseInfo {
    pub(super) fn path(&self) -> Option<PathBuf> {
        unsafe { text(self.file_name) }.map(PathBuf::from)
    }
}

impl OpenInfo {
    pub(super) fn path(&self) -> Option<PathBuf> {
        match self.origin {
            OPEN_COMMAND_LINE => {
                let command = unsafe { info(self.data as *mut OpenCommandLineInfo)? };
                let input = unsafe { text(command.command_line)? };
                let text = input.to_str()?.trim();
                Some(PathBuf::from(
                    text.strip_prefix('"')
                        .and_then(|s| s.strip_suffix('"'))
                        .unwrap_or(text),
                ))
            }
            OPEN_ANALYSE => {
                let analyse = unsafe { info(self.data as *mut OpenAnalyseInfo)? };
                unsafe { info(analyse.info) }?.path()
            }
            _ => None,
        }
    }
}

impl GetFilesInfo {
    pub(super) fn copy_inputs(&self) -> Option<(PathBuf, &[PanelItem])> {
        if self.move_files != 0 {
            return None;
        }
        if !(1..=128).contains(&self.count) || self.rows.is_null() {
            return None;
        }
        let destination = unsafe { text(self.dest_path) }.map(PathBuf::from)?;
        // FAR owns all selected rows until this call returns.
        let rows = unsafe { std::slice::from_raw_parts(self.rows, self.count) };
        Some((destination, rows))
    }
}

pub(super) fn callback<T, R: Copy>(
    pointer: *mut T,
    fallback: R,
    f: impl FnOnce(&mut T) -> Option<R>,
) -> R {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        unsafe { info(pointer) }.and_then(f)
    }))
    .ok()
    .flatten()
    .unwrap_or(fallback)
}

pub(super) fn wide(value: &std::ffi::OsStr) -> Vec<u16> {
    value.encode_wide().chain([0]).collect()
}

pub(super) unsafe fn text(pointer: *const u16) -> Option<OsString> {
    let pointer = NonNull::new(pointer.cast_mut())?.as_ptr();
    // FAR owns the NUL-terminated input for this callback.
    let end = (0..MAX_WIDE).find(|&n| unsafe { *pointer.add(n) } == 0)?;
    Some(OsString::from_wide(unsafe {
        std::slice::from_raw_parts(pointer, end)
    }))
}

pub(super) unsafe fn info<'a, T>(pointer: *mut T) -> Option<&'a mut T> {
    if pointer.is_null() {
        return None;
    }
    // The first field of every supported FAR callback is its ABI size.
    let bytes = unsafe { *pointer.cast::<usize>() };
    (bytes >= size_of::<T>()).then(|| unsafe { &mut *pointer })
}
