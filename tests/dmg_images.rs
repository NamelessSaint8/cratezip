use seven_rust::{EntryKind, Format, extract_with_report, inspect, test};
use std::{fs, path::Path};

const HFS: &[u8] = include_bytes!("fixtures/dmg/fixture.dmg");
const APFS: &[u8] = include_bytes!("fixtures/dmg/apfs.dmg");

fn verify(image: &Path, out: &Path, volumes: usize) {
    let info = inspect(image).unwrap();
    assert_eq!(info.format, Format::Dmg);
    assert_eq!(info.volumes, volumes);
    assert!(!info.password_protected);
    assert!(
        info.entries
            .iter()
            .any(|e| e.name == "nested/data.txt" && e.size == 20)
    );
    assert!(
        info.entries
            .iter()
            .any(|e| e.name == "Applications" && e.kind == EntryKind::Special)
    );
    assert_eq!(test(image).unwrap(), info.entries.len());
    let report = extract_with_report(image, out, None).unwrap();
    assert_eq!(report.skipped_special, 1);
    assert_eq!(
        fs::read(out.join("nested/data.txt")).unwrap(),
        b"CrateZip disk image\n"
    );
    assert_eq!(fs::read(out.join("empty.txt")).unwrap(), b"");
    assert!(fs::symlink_metadata(out.join("Applications")).is_err());
}

#[test]
fn apple_udzo_hfs_plus_can_be_read_without_mounting() {
    let tmp = tempfile::tempdir().unwrap();
    let image = tmp.path().join("installer.dmg");
    fs::write(&image, HFS).unwrap();
    verify(&image, &tmp.path().join("out"), 1);
    assert_eq!(fs::read(image).unwrap(), HFS);
}

#[test]
fn reads_numbered_dmg_from_later_part() {
    let tmp = tempfile::tempdir().unwrap();
    let first = tmp.path().join("installer.dmg.001");
    let second = tmp.path().join("installer.dmg.002");
    let split = HFS.len() - 250; // The UDIF trailer itself crosses the part boundary.
    fs::write(first, &HFS[..split]).unwrap();
    fs::write(&second, &HFS[split..]).unwrap();
    verify(&second, &tmp.path().join("out"), 2);
}

#[test]
fn apple_udzo_apfs_can_be_read_without_mounting() {
    let tmp = tempfile::tempdir().unwrap();
    let image = tmp.path().join("apfs.dmg");
    let out = tmp.path().join("out");
    fs::write(&image, APFS).unwrap();
    let info = inspect(&image).unwrap();
    assert_eq!(info.format, Format::Dmg);
    assert_eq!(test(&image).unwrap(), info.entries.len());
    assert!(
        info.entries
            .iter()
            .any(|e| e.name == "Applications" && e.kind == EntryKind::Special)
    );
    let report = extract_with_report(&image, &out, None).unwrap();
    assert!(report.skipped_special >= 1);
    assert_eq!(
        fs::read(out.join("nested/data.txt")).unwrap(),
        b"CrateZip APFS test\n"
    );
    assert_eq!(fs::read(out.join("empty.txt")).unwrap(), b"");
    assert!(fs::symlink_metadata(out.join("Applications")).is_err());
    assert_eq!(fs::read(image).unwrap(), APFS);
}

#[test]
fn refuses_oversized_udif_metadata_without_output() {
    let tmp = tempfile::tempdir().unwrap();
    let image = tmp.path().join("invalid.dmg");
    let out = tmp.path().join("out");
    let mut bytes = HFS.to_vec();
    let field = bytes.len() - 512 + 224;
    bytes[field..field + 8].copy_from_slice(&u64::MAX.to_be_bytes());
    fs::write(&image, bytes).unwrap();
    let err = extract_with_report(&image, &out, None).unwrap_err();
    assert!(
        format!("{err:#}").contains("DMG metadata exceeds preview limit"),
        "{err:#}"
    );
    assert!(!out.exists());
}

const APFS_MULTI: &[u8] = include_bytes!("fixtures/dmg/apfs-multi.dmg");

#[test]
fn apfs_volume_namespaces_preserve_same_named_files() {
    let tmp = tempfile::tempdir().unwrap();
    let image = tmp.path().join("multi.dmg");
    let out = tmp.path().join("whole");
    fs::write(&image, APFS_MULTI).unwrap();

    let info = inspect(&image).unwrap();
    assert_eq!(info.apple_volumes.len(), 2);
    assert_eq!(info.apple_volumes[0], "CrateZipFirst");
    assert!(info.apple_volumes[1].starts_with("CrateZipFixtureSecond-"));
    assert_eq!(test(&image).unwrap(), info.entries.len());
    let report = extract_with_report(&image, &out, None).unwrap();
    assert_eq!(report.skipped_special, 1);
    assert_eq!(
        fs::read(out.join("Volume 1/nested/shared.txt")).unwrap(),
        b"first APFS volume\n"
    );
    assert_eq!(
        fs::read(out.join("Volume 2/nested/shared.txt")).unwrap(),
        b"second APFS volume\n"
    );
    assert!(fs::symlink_metadata(out.join("Volume 2/Applications")).is_err());
    assert_eq!(fs::read(image).unwrap(), APFS_MULTI);
}

#[test]
fn apfs_cli_selects_one_volume_and_rejects_missing_volume() {
    use std::process::Command;
    let tmp = tempfile::tempdir().unwrap();
    let image = tmp.path().join("multi.dmg");
    let out = tmp.path().join("one");
    let invalid = tmp.path().join("invalid");
    fs::write(&image, APFS_MULTI).unwrap();
    let exe = env!("CARGO_BIN_EXE_seven-rust");
    let list = Command::new(exe)
        .args(["list", "--volume", "2"])
        .arg(&image)
        .output()
        .unwrap();
    assert!(
        list.status.success(),
        "{}",
        String::from_utf8_lossy(&list.stderr)
    );
    let listing = String::from_utf8(list.stdout).unwrap();
    assert!(listing.contains("Volume 2/nested/shared.txt"), "{listing}");
    assert!(!listing.contains("Volume 1"));
    let verified = Command::new(exe)
        .args(["test", "--volume", "2"])
        .arg(&image)
        .output()
        .unwrap();
    assert!(
        verified.status.success(),
        "{}",
        String::from_utf8_lossy(&verified.stderr)
    );
    let extract = Command::new(exe)
        .args(["extract", "--volume", "2"])
        .arg(&image)
        .arg(&out)
        .output()
        .unwrap();
    assert!(
        extract.status.success(),
        "{}",
        String::from_utf8_lossy(&extract.stderr)
    );
    assert!(!out.join("Volume 1").exists());
    assert_eq!(
        fs::read(out.join("Volume 2/nested/shared.txt")).unwrap(),
        b"second APFS volume\n"
    );
    let refused = Command::new(exe)
        .args(["extract", "--volume", "3"])
        .arg(&image)
        .arg(&invalid)
        .output()
        .unwrap();
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("volume 3 does not exist"));
    assert!(!invalid.exists());
}
