#![cfg(windows)]

mod abi;
mod callback;
mod panel;

use abi::*;
use callback::*;
use panel::{Listing, Panel};
use std::{
    collections::HashMap,
    ffi::c_void,
    sync::{LazyLock, Mutex},
};
use windows_sys::w;

const TITLE: *const u16 = w!("CrateZip");
const ADD_DOTS: u64 = 0x08;

static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| Mutex::new(State::default()));

#[derive(Default)]
struct State {
    next: usize,
    panels: HashMap<usize, Panel>,
    find_data: HashMap<usize, Listing>,
}

impl State {
    fn insert_panel(&mut self, panel: Panel) -> Option<usize> {
        self.next = self.next.checked_add(1)?;
        self.panels.insert(self.next, panel);
        Some(self.next)
    }
}

fn with_state<R>(f: impl FnOnce(&mut State) -> Option<R>) -> Option<R> {
    STATE.lock().ok().and_then(|mut state| f(&mut state))
}

fn state_callback<T, R: Copy>(
    pointer: *mut T,
    fallback: R,
    f: impl FnOnce(&mut T, &mut State) -> Option<R>,
) -> R {
    callback(pointer, fallback, |input| {
        with_state(|state| f(input, state))
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn GetGlobalInfoW(pointer: *mut GlobalInfo) {
    callback(pointer, (), |output| {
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
    callback(pointer, (), |output| {
        output.prefix = w!("cratezip");
        Some(())
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn AnalyseW(pointer: *mut AnalyseInfo) -> usize {
    callback(pointer, 0, |input| {
        let path = input.path()?;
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
    callback(pointer, 0, |input| {
        let panel = Panel::open(input.path()?).ok()?;
        with_state(|state| state.insert_panel(panel))
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn ClosePanelW(pointer: *mut ClosePanelInfo) {
    state_callback(pointer, (), |input, state| {
        state.panels.remove(&input.panel);
        Some(())
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn GetOpenPanelInfoW(pointer: *mut OpenPanelInfo) {
    state_callback(pointer, (), |output, state| {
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
    state_callback(pointer, 0, |output, state| {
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
    // FreeFindDataInfo has the same fields, but omits OpMode.
    state_callback(pointer.cast::<FreeFindDataInfo>(), (), |input, state| {
        state.find_data.remove(&(input.rows as usize));
        Some(())
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn SetDirectoryW(pointer: *mut SetDirectoryInfo) -> isize {
    state_callback(pointer, 0, |input, state| {
        let target = unsafe { text(input.directory)? };
        let target = target.to_str()?;
        let panel = state.panels.get_mut(&input.panel)?;
        panel.navigate(target)?;
        Some(1)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn GetFilesW(pointer: *mut GetFilesInfo) -> isize {
    callback(pointer, 0, |input| {
        let (destination, rows) = input.copy_inputs()?;
        let copy = with_state(|state| {
            state
                .panels
                .get(&input.panel)?
                .copy_request(rows, destination)
        })?;
        copy.execute().ok().map(|()| 1)
    })
}

#[cfg(test)]
mod tests;
