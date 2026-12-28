#[cfg(any(target_os = "linux", target_os = "macos"))]
use super::*;

#[cfg(target_os = "macos")]
#[test]
fn macos_file_manager_rejects_missing_directory() {
    let temp = tempfile::tempdir().unwrap();
    let error = open_directory(&temp.path().join("missing")).unwrap_err();
    assert!(error.to_string().starts_with("The file manager returned "));
}

#[cfg(target_os = "linux")]
#[test]
fn extraction_result_opens_numbered_folder() {
    use std::os::unix::fs::PermissionsExt;

    const TEST_DIRECTORY: &str = "CRATEZIP_TEST_REVEAL_DIRECTORY";
    if let Some(directory) = std::env::var_os(TEST_DIRECTORY) {
        verify_extraction_result(&PathBuf::from(directory));
        return;
    }

    // The child gets its own PATH so parallel tests use their normal file manager.
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Résumé & files");
    fs::create_dir(&root).unwrap();
    let launcher = root.join("xdg-open");
    fs::write(
        &launcher,
        b"#!/bin/sh\nprintf '%s' \"$1\" > \"$CRATEZIP_TEST_REVEAL_DIRECTORY/opened\"\n[ ! -e \"$CRATEZIP_TEST_REVEAL_DIRECTORY/reject\" ]\n",
    )
    .unwrap();
    fs::set_permissions(&launcher, fs::Permissions::from_mode(0o700)).unwrap();
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "desktop::ui_tests::reveal::extraction_result_opens_numbered_folder",
        ])
        .env(TEST_DIRECTORY, &root)
        .env("PATH", &root)
        .output()
        .unwrap();
    assert!(
        child.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr)
    );
    let opened = fs::read_to_string(root.join("opened")).unwrap();
    assert_eq!(Path::new(&opened), root.join("fixture 2"));
}

#[cfg(target_os = "linux")]
fn verify_extraction_result(root: &Path) {
    open_directory(root).unwrap();
    fs::write(root.join("reject"), []).unwrap();
    fs::create_dir(root.join("fixture")).unwrap();

    let mut ui = Ui::new();
    ui.shell("extract-here", zip_fixture(root));
    ui.wait("Show extracted files");
    ui.click("Show extracted files");
    ui.wait("Could not open the extracted folder at");
    assert!(ui.text().contains("The file manager returned"));
}
