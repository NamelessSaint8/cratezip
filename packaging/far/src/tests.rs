use super::panel::{DIRECTORY, NORMAL_FILE};
use super::*;
use std::{
    fs,
    path::{Path, PathBuf},
};

// These repr(C) callback records contain only integers, raw pointers and GUIDs.
// Zero initializes optional ABI fields, then the required leading size is supplied.
macro_rules! callback {
    ($kind:ty $(, $field:ident = $value:expr)* $(,)?) => {{
        let mut value: $kind = unsafe { std::mem::zeroed() };
        unsafe { *(&mut value as *mut $kind).cast::<usize>() = size_of::<$kind>() };
        $(value.$field = $value;)*
        value
    }};
}

struct TestArchive {
    root: tempfile::TempDir,
    archive: PathBuf,
}

impl TestArchive {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("source folder");
        fs::create_dir_all(folder.join("empty")).unwrap();
        fs::write(folder.join("payload.txt"), b"FAR archive payload").unwrap();
        let archive = root.path().join("test archive.zip");
        cratezip::create(&[folder], &archive).unwrap();
        Self { root, archive }
    }

    fn output(&self) -> PathBuf {
        let output = self.root.path().join("output");
        fs::create_dir(&output).unwrap();
        output
    }
}

struct Session(usize);

impl Session {
    fn command(path: &Path) -> Self {
        let command = wide(format!("  \"{}\"  ", path.display()).as_ref());
        let mut command = callback!(OpenCommandLineInfo, command_line = command.as_ptr());
        let mut open = callback!(
            OpenInfo,
            origin = OPEN_COMMAND_LINE,
            data = (&mut command as *mut OpenCommandLineInfo) as isize
        );
        Self(OpenW(&mut open))
    }

    fn analyse(path: &Path) -> Self {
        let name = wide(path.as_os_str());
        let mut analyse = callback!(AnalyseInfo, file_name = name.as_ptr());
        assert_eq!(AnalyseW(&mut analyse), 1);
        let mut selected = callback!(OpenAnalyseInfo, info = &mut analyse);
        let mut open = callback!(
            OpenInfo,
            origin = OPEN_ANALYSE,
            data = (&mut selected as *mut OpenAnalyseInfo) as isize
        );
        Self(OpenW(&mut open))
    }

    fn navigate(&self, name: &str) -> isize {
        let name = wide(name.as_ref());
        let mut input = callback!(SetDirectoryInfo, panel = self.0, directory = name.as_ptr());
        SetDirectoryW(&mut input)
    }

    fn current(&self) -> String {
        let mut output = callback!(OpenPanelInfo, panel = self.0);
        GetOpenPanelInfoW(&mut output);
        assert_eq!(output.flags, ADD_DOTS);
        assert_eq!(unsafe { text(output.title) }.unwrap(), "CrateZip");
        unsafe { text(output.current_directory) }
            .unwrap()
            .into_string()
            .unwrap()
    }

    fn listing(&self) -> FindData {
        let mut output = callback!(GetFindDataInfo, panel = self.0);
        assert_eq!(GetFindDataW(&mut output), 1);
        FindData(output)
    }

    fn copy(&self, rows: &[PanelItem], destination: &Path, move_files: i32) -> isize {
        let path = wide(destination.as_os_str());
        let mut input = callback!(
            GetFilesInfo,
            panel = self.0,
            rows = rows.as_ptr(),
            count = rows.len(),
            move_files = move_files,
            dest_path = path.as_ptr()
        );
        GetFilesW(&mut input)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let mut close = callback!(ClosePanelInfo, panel = self.0);
        ClosePanelW(&mut close);
    }
}

struct FindData(GetFindDataInfo);

impl FindData {
    fn rows(&self) -> &[PanelItem] {
        if self.0.count == 0 {
            assert!(self.0.rows.is_null());
            return &[];
        }
        unsafe { std::slice::from_raw_parts(self.0.rows, self.0.count) }
    }

    fn names(&self) -> Vec<String> {
        self.rows()
            .iter()
            .map(|row| {
                unsafe { text(row.name as *const u16) }
                    .unwrap()
                    .into_string()
                    .unwrap()
            })
            .collect()
    }
}

impl Drop for FindData {
    fn drop(&mut self) {
        let mut free = callback!(FreeFindDataInfo, rows = self.0.rows);
        FreeFindDataW((&mut free as *mut FreeFindDataInfo).cast());
    }
}

#[test]
fn exported_plugin_identity_and_analysis_validate_abi() {
    let mut output = callback!(GlobalInfo);
    GetGlobalInfoW(&mut output);
    assert_eq!(output.minimum.major, 3);
    assert_eq!(
        output.version.major.to_string(),
        env!("CARGO_PKG_VERSION_MAJOR")
    );
    assert_eq!(
        output.version.minor.to_string(),
        env!("CARGO_PKG_VERSION_MINOR")
    );
    assert_eq!(
        output.version.revision.to_string(),
        env!("CARGO_PKG_VERSION_PATCH")
    );
    assert_eq!(unsafe { text(output.title) }.unwrap(), "CrateZip");
    let mut plugin = callback!(PluginInfo);
    GetPluginInfoW(&mut plugin);
    assert_eq!(unsafe { text(plugin.prefix) }.unwrap(), "cratezip");
    SetStartupInfoW(std::ptr::null());
    assert_eq!(AnalyseW(std::ptr::null_mut()), 0);
    for (name, expected) in [
        ("archive.ZIP", 1),
        ("not-archive.exe", 0),
        ("noextension", 0),
    ] {
        let name = wide(name.as_ref());
        let mut input = callback!(AnalyseInfo, file_name = name.as_ptr());
        assert_eq!(AnalyseW(&mut input), expected);
    }
    let mut malformed = callback!(GlobalInfo);
    malformed.size = 0;
    GetGlobalInfoW(&mut malformed);
    assert!(malformed.title.is_null());
    assert!(unsafe { text(vec![42; MAX_WIDE].as_ptr()) }.is_none());
}

#[test]
fn exported_archive_panel_navigates_and_copies_members() {
    let fixture = TestArchive::new();
    let panel = Session::command(&fixture.archive);
    assert_ne!(panel.0, 0);
    assert_eq!(panel.current(), "");
    let root = panel.listing();
    assert_eq!(root.names(), ["source folder"]);
    assert_eq!(root.rows()[0].attributes, DIRECTORY);
    assert_eq!(panel.navigate("missing"), 0);
    assert_eq!(panel.navigate("source folder"), 1);
    assert_eq!(panel.current(), "source folder");
    let listing = panel.listing();
    assert_eq!(listing.names(), ["empty", "payload.txt"]);
    assert_eq!(listing.rows()[1].attributes, NORMAL_FILE);
    assert_eq!(listing.rows()[1].size, 19);
    let output = fixture.output();
    let selected = &listing.rows()[1..];
    assert_eq!(panel.copy(selected, &output, 1), 0);
    assert_eq!(panel.copy(selected, &output, 0), 1);
    assert_eq!(
        fs::read(output.join("payload.txt")).unwrap(),
        b"FAR archive payload"
    );
    assert_eq!(panel.copy(selected, &output, 0), 0);
    assert_eq!(panel.navigate("payload.txt"), 0);
    assert_eq!(panel.navigate("empty"), 1);
    assert!(panel.listing().rows().is_empty());
    assert_eq!(panel.navigate(".."), 1);
    assert_eq!(panel.navigate("."), 1);
    assert_eq!(panel.navigate("/"), 1);
    assert_eq!(panel.current(), "");
}

#[test]
fn exported_panel_rejects_invalid_copy_requests_and_closed_handles() {
    let fixture = TestArchive::new();
    let panel = Session::analyse(&fixture.archive);
    assert_ne!(panel.0, 0);
    let destination = fixture.output();
    assert_eq!(panel.copy(&[], &destination, 0), 0);
    for name in ["../outside", "missing", "folder/file", "a:b", ".", ""] {
        let name = wide(name.as_ref());
        let mut row = PanelItem::default();
        row.name = name.as_ptr() as usize;
        assert_eq!(panel.copy(&[row], &destination, 0), 0);
    }
    let handle = panel.0;
    drop(panel);
    let mut output = callback!(GetFindDataInfo, panel = handle);
    assert_eq!(GetFindDataW(&mut output), 0);
    let mut open = callback!(OpenInfo, origin = -1);
    assert_eq!(OpenW(&mut open), 0);
    let protected = fixture.root.path().join("protected.zip");
    let data = fixture.root.path().join("data.txt");
    fs::write(&data, b"secret").unwrap();
    cratezip::create_with_encryption(
        &[data],
        &protected,
        cratezip::CreateEncryption::Password {
            password: b"fixture-secret",
            hide_names: false,
        },
    )
    .unwrap();
    assert_eq!(Session::command(&protected).0, 0);
}
