#[path = "support/apple_images.rs"]
mod apple_images;

use apple_images::{assert_alias_listed, assert_extracted_files, inspect_tested};
use cratezip::extract_with_report;
use std::{fs, io::Cursor, path::Path};

const HFS: &[u8] = include_bytes!("fixtures/apple_sparse/apple-fixtures.zip");
const APFS: &[u8] = include_bytes!("fixtures/apple_sparse/apfs-fixtures.zip");

fn unpack(root: &Path, bytes: &[u8]) {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    zip.extract(root).unwrap();
}

fn verify(root: &Path, filename: &str, expected: &[u8]) {
    let image = root.join(filename);
    let info = inspect_tested(&image);
    assert_alias_listed(&info);
    let out = root.join("out");
    let report = extract_with_report(&image, &out, None).unwrap();
    assert_eq!(report.skipped_special, 1);
    assert_extracted_files(&out, expected);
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

#[cfg(any(
    target_vendor = "apple",
    target_os = "linux",
    target_os = "android",
    windows
))]
fn raw_bundle(path: &Path, size: u64) {
    fs::create_dir_all(path.join("bands")).unwrap();
    fs::write(
        path.join("Info.plist"),
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>diskimage-bundle-type</key><string>com.apple.diskimage.sparsebundle</string>
<key>bundle-backingstore-version</key><integer>1</integer>
<key>band-size</key><integer>{size}</integer>
<key>size</key><integer>{size}</integer>
</dict></plist>"#
        ),
    )
    .unwrap();
}

#[cfg(any(
    target_vendor = "apple",
    target_os = "linux",
    target_os = "android",
    windows
))]
#[test]
fn sparse_bundle_with_a_raw_hfs_volume_needs_no_partition_map() {
    use atlas_dmg::udif::UdifSource;
    use atlas_fs_core::io::{block::BlockSource, file::FileSource};
    use atlas_partition::TypeHint;
    use std::sync::Arc;

    let tmp = tempfile::tempdir().unwrap();
    let image = tmp.path().join("fixture.dmg");
    fs::write(&image, include_bytes!("fixtures/dmg/fixture.dmg")).unwrap();
    let disk: Arc<dyn BlockSource> =
        Arc::new(UdifSource::new(Arc::new(FileSource::open(&image).unwrap())).unwrap());
    let map = atlas_partition::read(disk.as_ref()).unwrap().unwrap();
    let hfs = map
        .partitions
        .iter()
        .find(|part| part.hint == TypeHint::Hfs)
        .unwrap();
    let volume = hfs.slice(disk).unwrap();
    assert!(volume.len() <= 64 * 1024 * 1024);
    let mut bytes = vec![0; volume.len() as usize];
    volume.read_at(0, &mut bytes).unwrap();
    let bundle = tmp.path().join("volume.sparsebundle");
    raw_bundle(&bundle, volume.len());
    fs::write(bundle.join("bands/0"), bytes).unwrap();
    verify(tmp.path(), "volume.sparsebundle", b"CrateZip disk image\n");

    let short = tmp.path().join("short.sparsebundle");
    raw_bundle(&short, 512);
    let out = tmp.path().join("short-output");
    assert!(extract_with_report(&short, &out, None).is_err());
    assert!(!out.exists());
}

#[cfg(any(target_vendor = "apple", target_os = "linux", target_os = "android"))]
#[test]
fn sparse_bundle_refuses_symlinked_plist_and_band() {
    refuses_linked_members(|outside, member| std::os::unix::fs::symlink(outside, member));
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
    refuses_linked_members(|outside, member| fs::hard_link(outside, member));
}

#[cfg(any(
    target_vendor = "apple",
    target_os = "linux",
    target_os = "android",
    windows
))]
fn refuses_linked_members(link: impl Fn(&Path, &Path) -> std::io::Result<()>) {
    let tmp = tempfile::tempdir().unwrap();
    unpack(tmp.path(), HFS);
    let bundle = tmp.path().join("fixture.sparsebundle");
    for name in ["Info.plist", "bands/0"] {
        let outside = tmp.path().join("outside");
        let member = bundle.join(name);
        fs::rename(&member, &outside).unwrap();
        link(&outside, &member).unwrap();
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
