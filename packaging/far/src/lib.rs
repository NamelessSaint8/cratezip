#![cfg(windows)]

mod abi;

use abi::*;
use anyhow::{Result, ensure};
use cratezip::{ArchiveReadOptions, EntryKind, Selection};
use std::{
    collections::{BTreeMap, HashMap},
    ffi::{OsString, c_void},
    fs,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::PathBuf,
    sync::{LazyLock, Mutex},
};
use windows_sys::w;

const TITLE: *const u16 = w!("CrateZip");
const OPEN_COMMAND_LINE: i32 = 4;
const OPEN_ANALYSE: i32 = 9;
const DIRECTORY: usize = 0x10;
const NORMAL_FILE: usize = 0x80;
const ADD_DOTS: u64 = 0x08;
const MAX_WIDE: usize = 32_768;

static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| Mutex::new(State::default()));

#[derive(Default)]
struct State {
    next: usize,
    panels: HashMap<usize, Panel>,
    find_data: HashMap<usize, Listing>,
}

struct Panel {
    path: PathBuf,
    host: Vec<u16>,
    current: String,
    current_wide: Vec<u16>,
    items: BTreeMap<String, Item>,
}

#[derive(Clone, Copy)]
struct Item {
    directory: bool,
    size: u64,
}

struct Listing {
    _names: Vec<Vec<u16>>,
    rows: Box<[PanelItem]>,
}

impl Panel {
    fn open(path: PathBuf) -> Result<Self> {
        let path = fs::canonicalize(path)?;
        ensure!(path.is_file(), "Choose an archive file");
        let archive = cratezip::inspect(&path)?;
        ensure!(
            !archive.password_protected,
            "Open password-protected archives in CrateZip"
        );
        let mut items = BTreeMap::new();
        for entry in archive.entries {
            let name = entry.name.replace('\\', "/");
            let name = name.trim_end_matches('/');
            if entry.kind == EntryKind::Special || !name.split('/').all(valid_component) {
                continue;
            }
            items.insert(
                name.to_owned(),
                Item {
                    directory: entry.kind == EntryKind::Directory,
                    size: entry.size,
                },
            );
            insert_parents(&mut items, name);
            ensure!(items.len() <= 262_144, "FAR panel entry limit exceeded");
        }
        Ok(Self {
            host: wide(path.as_os_str()),
            path,
            current: String::new(),
            current_wide: vec![0],
            items,
        })
    }

    fn member(&self, name: &str) -> String {
        if self.current.is_empty() {
            name.to_owned()
        } else {
            format!("{}/{name}", self.current)
        }
    }

    fn listing(&self) -> Listing {
        let mut names = Vec::new();
        let mut rows = Vec::new();
        let prefix = if self.current.is_empty() {
            String::new()
        } else {
            format!("{}/", self.current)
        };
        for (path, item) in self.items.range(prefix.clone()..) {
            let Some(name) = path.strip_prefix(&prefix) else {
                break;
            };
            if name.is_empty() || name.contains('/') {
                continue;
            }
            let name: Vec<_> = name.encode_utf16().chain([0]).collect();
            let mut row = PanelItem::default();
            row.name = name.as_ptr() as usize;
            row.size = item.size;
            row.attributes = if item.directory {
                DIRECTORY
            } else {
                NORMAL_FILE
            };
            rows.push(row);
            names.push(name);
        }
        Listing {
            _names: names,
            rows: rows.into_boxed_slice(),
        }
    }
}

fn valid_component(name: &str) -> bool {
    !name.is_empty()
        && !matches!(name, "." | "..")
        && !name.contains([':', '\\'])
        && !name.chars().any(char::is_control)
}

fn insert_parents(items: &mut BTreeMap<String, Item>, mut child: &str) {
    while let Some((parent, _)) = child.rsplit_once('/') {
        items.entry(parent.to_owned()).or_insert(Item {
            directory: true,
            size: 0,
        });
        child = parent;
    }
}

fn ffi<T: Copy>(fallback: T, f: impl FnOnce() -> Option<T>) -> T {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
        .ok()
        .flatten()
        .unwrap_or(fallback)
}

fn wide(value: &std::ffi::OsStr) -> Vec<u16> {
    value.encode_wide().chain([0]).collect()
}

unsafe fn text(pointer: *const u16) -> Option<OsString> {
    if pointer.is_null() {
        return None;
    }
    for n in 0..MAX_WIDE {
        // FAR owns the NUL-terminated input for this callback.
        if unsafe { *pointer.add(n) } == 0 {
            return Some(OsString::from_wide(unsafe {
                std::slice::from_raw_parts(pointer, n)
            }));
        }
    }
    None
}

unsafe fn info<'a, T>(pointer: *mut T) -> Option<&'a mut T> {
    if pointer.is_null() {
        return None;
    }
    // The first field of every supported FAR callback is its ABI size.
    let bytes = unsafe { *pointer.cast::<usize>() };
    (bytes >= size_of::<T>()).then(|| unsafe { &mut *pointer })
}

#[unsafe(no_mangle)]
pub extern "system" fn GetGlobalInfoW(pointer: *mut GlobalInfo) {
    ffi((), || {
        let output = unsafe { info(pointer)? };
        output.minimum = Version {
            major: 3,
            build: 6000,
            ..Default::default()
        };
        output.version = Version {
            major: 0,
            minor: 3,
            revision: 9,
            ..Default::default()
        };
        output.guid = windows_sys::core::GUID::from_u128(0xa03ffd9a_a3bf_4924_a5ee_c6ea4072e551);
        output.title = TITLE;
        output.description = w!("Browse and extract archives with CrateZip");
        output.author = TITLE;
        Some(())
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn SetStartupInfoW(_pointer: *const c_void) {}

#[unsafe(no_mangle)]
pub extern "system" fn GetPluginInfoW(pointer: *mut PluginInfo) {
    ffi((), || {
        let output = unsafe { info(pointer)? };
        output.prefix = w!("cratezip");
        Some(())
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn AnalyseW(pointer: *mut AnalyseInfo) -> usize {
    ffi(0, || {
        let input = unsafe { info(pointer)? };
        let path = PathBuf::from(unsafe { text(input.file_name)? });
        let name = path.file_name()?.to_str()?.to_ascii_lowercase();
        let extension = name.rsplit_once('.')?.1;
        matches!(
            extension,
            "7z" | "zip" | "wim" | "esd" | "swm" | "cab" | "tar" | "rar" | "cpio" | "iso"
        )
        .then_some(1)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn OpenW(pointer: *mut OpenInfo) -> usize {
    ffi(0, || {
        let input = unsafe { info(pointer)? };
        let path = match input.origin {
            OPEN_COMMAND_LINE => {
                let command = unsafe { info(input.data as *mut OpenCommandLineInfo)? };
                let input = unsafe { text(command.command_line)? };
                let text = input.to_str()?.trim();
                PathBuf::from(
                    text.strip_prefix('"')
                        .and_then(|s| s.strip_suffix('"'))
                        .unwrap_or(text),
                )
            }
            OPEN_ANALYSE => {
                let analyse = unsafe { info(input.data as *mut OpenAnalyseInfo)? };
                let file = unsafe { info(analyse.info)? };
                PathBuf::from(unsafe { text(file.file_name)? })
            }
            _ => return None,
        };
        let panel = Panel::open(path).ok()?;
        let mut state = STATE.lock().ok()?;
        state.next = state.next.checked_add(1)?;
        let handle = state.next;
        state.panels.insert(handle, panel);
        Some(handle)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn ClosePanelW(pointer: *mut ClosePanelInfo) {
    ffi((), || {
        let input = unsafe { info(pointer)? };
        STATE.lock().ok()?.panels.remove(&input.panel);
        Some(())
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn GetOpenPanelInfoW(pointer: *mut OpenPanelInfo) {
    ffi((), || {
        let output = unsafe { info(pointer)? };
        let state = STATE.lock().ok()?;
        let panel = state.panels.get(&output.panel)?;
        output.flags = ADD_DOTS;
        output.host_file = panel.host.as_ptr();
        output.current_directory = panel.current_wide.as_ptr();
        output.format = TITLE;
        output.title = TITLE;
        Some(())
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn GetFindDataW(pointer: *mut GetFindDataInfo) -> isize {
    ffi(0, || {
        let output = unsafe { info(pointer)? };
        let mut state = STATE.lock().ok()?;
        let listing = state.panels.get(&output.panel)?.listing();
        output.count = listing.rows.len();
        if listing.rows.is_empty() {
            output.rows = std::ptr::null_mut();
        } else {
            output.rows = listing.rows.as_ptr().cast_mut();
            state.find_data.insert(output.rows as usize, listing);
        }
        Some(1)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn FreeFindDataW(pointer: *mut GetFindDataInfo) {
    ffi((), || {
        // FreeFindDataInfo has the same fields, but omits OpMode.
        let input = unsafe { info(pointer.cast::<FreeFindDataInfo>())? };
        STATE.lock().ok()?.find_data.remove(&(input.rows as usize));
        Some(())
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn SetDirectoryW(pointer: *mut SetDirectoryInfo) -> isize {
    ffi(0, || {
        let input = unsafe { info(pointer)? };
        let target = unsafe { text(input.directory)? };
        let target = target.to_str()?;
        let mut state = STATE.lock().ok()?;
        let panel = state.panels.get_mut(&input.panel)?;
        let name = match target {
            ".." => panel
                .current
                .rsplit_once('/')
                .map_or("", |(parent, _)| parent)
                .to_owned(),
            "/" | "\\" | "" => String::new(),
            "." => panel.current.clone(),
            name => panel.member(name),
        };
        if !name.is_empty() && !panel.items.get(&name).is_some_and(|item| item.directory) {
            return None;
        }
        panel.current_wide = name.encode_utf16().chain([0]).collect();
        panel.current = name;
        Some(1)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn GetFilesW(pointer: *mut GetFilesInfo) -> isize {
    ffi(0, || {
        let input = unsafe { info(pointer)? };
        if input.move_files != 0 {
            return None;
        }
        if !(1..=128).contains(&input.count) || input.rows.is_null() {
            return None;
        }
        let destination = PathBuf::from(unsafe { text(input.dest_path)? });
        let state = STATE.lock().ok()?;
        let panel = state.panels.get(&input.panel)?;
        // FAR owns all selected rows until this call returns.
        let rows = unsafe { std::slice::from_raw_parts(input.rows, input.count) };
        let selection = selected_members(panel, rows)?;
        let archive = panel.path.clone();
        let current = panel.current.clone();
        drop(state);
        cratezip::extract_into_directory(
            &archive,
            &destination,
            ArchiveReadOptions::default(),
            &selection,
            false,
            (!current.is_empty()).then_some(current.as_str()),
        )
        .ok()?;
        Some(1)
    })
}

fn selected_members(panel: &Panel, rows: &[PanelItem]) -> Option<Selection> {
    let mut selection = Selection::default();
    for row in rows {
        let name = unsafe { text(row.name as *const u16)? };
        let name = name.to_str()?;
        if !valid_component(name) || name.contains('/') {
            return None;
        }
        let member = panel.member(name);
        panel.items.get(&member)?;
        selection.add("--member", &member).ok()?;
    }
    Some(selection)
}

#[cfg(test)]
mod tests;
