// FAR 3 Unicode ABI declarations from FarGroup/FarManager far/plugin.hpp.
// See packaging/licenses/far-plugin-api.txt.
use std::ffi::c_void;
use windows_sys::core::GUID;

#[repr(C)]
#[derive(Default)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
    pub revision: u32,
    pub build: u32,
    pub stage: i32,
}

#[repr(C)]
pub struct GlobalInfo {
    pub size: usize,
    pub minimum: Version,
    pub version: Version,
    pub guid: GUID,
    pub title: *const u16,
    pub description: *const u16,
    pub author: *const u16,
    pub instance: *mut c_void,
}

#[repr(C)]
struct Menu {
    guids: *const GUID,
    strings: *const *const u16,
    count: usize,
}

#[repr(C)]
pub struct PluginInfo {
    pub size: usize,
    pub flags: u64,
    disk: Menu,
    plugins: Menu,
    config: Menu,
    pub prefix: *const u16,
    instance: *mut c_void,
}

#[repr(C)]
pub struct AnalyseInfo {
    size: usize,
    pub file_name: *const u16,
    buffer: *mut c_void,
    buffer_size: usize,
    mode: u64,
    instance: *mut c_void,
}

#[repr(C)]
pub struct OpenAnalyseInfo {
    size: usize,
    pub info: *mut AnalyseInfo,
    handle: usize,
}

#[repr(C)]
pub struct OpenInfo {
    size: usize,
    pub origin: i32,
    guid: *const GUID,
    pub data: isize,
    instance: *mut c_void,
}

#[repr(C)]
pub struct OpenCommandLineInfo {
    size: usize,
    pub command_line: *const u16,
}

#[repr(C)]
pub struct ClosePanelInfo {
    size: usize,
    pub panel: usize,
    instance: *mut c_void,
}

#[repr(C)]
pub struct OpenPanelInfo {
    size: usize,
    pub panel: usize,
    pub flags: u64,
    pub host_file: *const u16,
    pub current_directory: *const u16,
    pub format: *const u16,
    pub title: *const u16,
    info_lines: usize,
    info_count: usize,
    descriptions: usize,
    description_count: usize,
    panel_modes: usize,
    panel_mode_count: usize,
    start_panel_mode: isize,
    start_sort_mode: i32,
    start_sort_order: isize,
    key_bar: usize,
    shortcut: usize,
    free_size: u64,
    user_data: [usize; 2],
    instance: *mut c_void,
}

#[repr(C)]
#[derive(Default)]
pub struct PanelItem {
    times: [[u32; 2]; 4],
    pub size: u64,
    allocation: u64,
    pub name: usize,
    alternate_name: usize,
    description: usize,
    owner: usize,
    custom_columns: usize,
    custom_count: usize,
    flags: u64,
    user_data: [usize; 2],
    pub attributes: usize,
    links: usize,
    crc32: usize,
    reserved: [isize; 2],
}

#[repr(C)]
pub struct GetFindDataInfo {
    size: usize,
    pub panel: usize,
    pub rows: *mut PanelItem,
    pub count: usize,
    mode: u64,
    instance: *mut c_void,
}

#[repr(C)]
pub struct FreeFindDataInfo {
    size: usize,
    panel: usize,
    pub rows: *mut PanelItem,
    count: usize,
    instance: *mut c_void,
}

#[repr(C)]
pub struct SetDirectoryInfo {
    size: usize,
    pub panel: usize,
    pub directory: *const u16,
    reserved: isize,
    mode: u64,
    user_data: [usize; 2],
    instance: *mut c_void,
}

#[repr(C)]
pub struct GetFilesInfo {
    size: usize,
    pub panel: usize,
    pub rows: *const PanelItem,
    pub count: usize,
    pub move_files: i32,
    pub dest_path: *const u16,
    mode: u64,
    instance: *mut c_void,
}
