use seven_rust::{EntryKind, extract_with_report, inspect, test};
use std::{fs, io::Cursor, path::Path};

const HFS: &[u8] = include_bytes!("fixtures/apple_sparse/apple-fixtures.zip");
const APFS: &[u8] = include_bytes!("fixtures/apple_sparse/apfs-fixtures.zip");

fn unpack(root: &Path, bytes: &[u8]) {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    zip.extract(root).unwrap();
}

fn verify(root: &Path, filename: &str, expected: &[u8]) {
    let image = root.join(filename);
    let info = inspect(&image).unwrap();
    assert!(
        info.entries
            .iter()
            .any(|entry| entry.name == "Applications" && entry.kind == EntryKind::Special)
    );
    assert_eq!(test(&image).unwrap(), info.entries.len());
    let out = root.join("out");
    let report = extract_with_report(&image, &out, None).unwrap();
    assert_eq!(report.skipped_special, 1);
    assert_eq!(fs::read(out.join("nested/data.txt")).unwrap(), expected);
    assert_eq!(fs::read(out.join("empty.txt")).unwrap(), b"");
    assert!(fs::symlink_metadata(out.join("Applications")).is_err());
}

#[test]
fn apple_generated_sparse_image_extracts_without_mounting() {
    let tmp = tempfile::tempdir().unwrap();
    unpack(tmp.path(), HFS);
    verify(
        tmp.path(),
        "fixture.sparseimage",
        b"CrateZip sparse disk image\n",
    );
}

#[cfg(any(
    target_vendor = "apple",
    target_os = "linux",
    target_os = "android",
    windows
))]
#[test]
fn apple_generated_sparse_bundle_extracts_without_mounting() {
    let tmp = tempfile::tempdir().unwrap();
    unpack(tmp.path(), HFS);
    verify(
        tmp.path(),
        "fixture.sparsebundle",
        b"CrateZip sparse disk image\n",
    );
}

#[cfg(any(target_vendor = "apple", target_os = "linux", target_os = "android"))]
#[test]
fn sparse_bundle_refuses_symlinked_plist_and_band() {
    let tmp = tempfile::tempdir().unwrap();
    unpack(tmp.path(), HFS);
    let bundle = tmp.path().join("fixture.sparsebundle");
    for name in ["Info.plist", "bands/0"] {
        let outside = tmp.path().join("outside");
        let member = bundle.join(name);
        fs::rename(&member, &outside).unwrap();
        std::os::unix::fs::symlink(&outside, &member).unwrap();
        let out = tmp.path().join("out");
        assert!(extract_with_report(&bundle, &out, None).is_err());
        assert!(!out.exists());
        fs::remove_file(&member).unwrap();
        fs::rename(&outside, &member).unwrap();
    }
}

#[test]
fn apple_apfs_sparse_image_extracts_without_mounting() {
    let tmp = tempfile::tempdir().unwrap();
    unpack(tmp.path(), APFS);
    verify(tmp.path(), "apfs.sparseimage", b"CrateZip APFS test\n");
}

#[cfg(any(
    target_vendor = "apple",
    target_os = "linux",
    target_os = "android",
    windows
))]
#[test]
fn apple_apfs_sparse_bundle_extracts_without_mounting() {
    let tmp = tempfile::tempdir().unwrap();
    unpack(tmp.path(), APFS);
    verify(tmp.path(), "apfs.sparsebundle", b"CrateZip APFS test\n");
}

#[cfg(any(
    target_vendor = "apple",
    target_os = "linux",
    target_os = "android",
    windows
))]
#[test]
fn sparse_bundle_refuses_hardlinked_metadata_and_bands() {
    let tmp = tempfile::tempdir().unwrap();
    unpack(tmp.path(), HFS);
    let bundle = tmp.path().join("fixture.sparsebundle");
    for name in ["Info.plist", "bands/0"] {
        let outside = tmp.path().join("outside");
        let member = bundle.join(name);
        fs::rename(&member, &outside).unwrap();
        fs::hard_link(&outside, &member).unwrap();
        let out = tmp.path().join("out");
        assert!(extract_with_report(&bundle, &out, None).is_err());
        assert!(!out.exists());
        fs::remove_file(&member).unwrap();
        fs::rename(&outside, &member).unwrap();
    }
}

#[cfg(windows)]
#[test]
fn sparse_bundle_refuses_windows_band_directory_reparse_point() {
    let tmp = tempfile::tempdir().unwrap();
    unpack(tmp.path(), HFS);
    let bundle = tmp.path().join("fixture.sparsebundle");
    let bands = bundle.join("bands");
    let outside = tmp.path().join("outside");
    fs::rename(&bands, &outside).unwrap();
    // Modern Windows allows symlinks with Developer Mode or the relevant
    // privilege. A junction can be created without that privilege.
    let status = std::process::Command::new("cmd.exe")
        .current_dir(tmp.path())
        .args([
            "/D",
            "/C",
            "mklink",
            "/J",
            r"fixture.sparsebundle\bands",
            "outside",
        ])
        .status()
        .unwrap();
    assert!(status.success(), "could not create synthetic NTFS junction");
    let out = tmp.path().join("out");
    assert!(extract_with_report(&bundle, &out, None).is_err());
    assert!(!out.exists());
    fs::remove_dir(&bands).unwrap();
    fs::rename(&outside, &bands).unwrap();
    verify(
        tmp.path(),
        "fixture.sparsebundle",
        b"CrateZip sparse disk image\n",
    );
}
