use cratezip::{EntryKind, Format, extract_with_report, inspect_with_password};
use std::fs;

const PASSWORD: &[u8] = b"fixture-only-password";
const AES128: &[u8] = include_bytes!("fixtures/dmg_encrypted/aes128.dmg");
const AES256: &[u8] = include_bytes!("fixtures/dmg_encrypted/aes256.dmg");

#[test]
fn apple_encrcdsa_dmg_opens_with_password_and_reports_protection() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("aes128.dmg");
    fs::write(&path, AES128).unwrap();
    let error = cratezip::inspect_with_options(
        &path,
        cratezip::ArchiveReadOptions {
            apple_volume: Some(1),
            ..Default::default()
        },
    )
    .err()
    .expect("locked image must reject volume selection");
    assert_eq!(
        error.to_string(),
        "Enter the DMG password before selecting an Apple image volume"
    );
    let info = inspect_with_password(&path, Some(PASSWORD)).unwrap();
    assert_eq!(info.format, Format::Dmg);
    assert!(info.password_protected);
    assert!(
        info.entries
            .iter()
            .any(|e| e.name == "nested/data.txt" && e.kind == EntryKind::File)
    );
}

#[test]
fn apple_encrcdsa_extracts_and_wrong_password_has_no_output() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("aes256.dmg");
    let wrong = tmp.path().join("wrong");
    let out = tmp.path().join("out");
    fs::write(&path, AES256).unwrap();
    assert!(extract_with_report(&path, &wrong, None).is_err());
    let error = extract_with_report(&path, &wrong, Some(b"wrong-password")).unwrap_err();
    assert!(
        format!("{error:#}").contains("incorrect password"),
        "{error:#}"
    );
    assert!(!wrong.exists());
    let report = extract_with_report(&path, &out, Some(PASSWORD)).unwrap();
    assert_eq!(report.skipped_special, 1);
    assert_eq!(
        fs::read(out.join("nested/data.txt")).unwrap(),
        b"CrateZip encrypted image\n"
    );
    assert!(fs::symlink_metadata(out.join("Applications")).is_err());
}

#[test]
fn rejects_invalid_encrypted_dmg_password_lengths_before_extracting() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("aes256.dmg");
    let out = tmp.path().join("out");
    fs::write(&path, AES256).unwrap();

    for password in [b"".as_slice(), &[b'x'; 1025]] {
        let error = extract_with_report(&path, &out, Some(password)).unwrap_err();
        assert!(
            format!("{error:#}").contains("Invalid DMG password length"),
            "{error:#}"
        );
        assert!(!out.exists());
    }
}

#[test]
fn rejects_truncated_encrypted_dmg_before_extracting() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("truncated.dmg");
    let out = tmp.path().join("out");
    fs::write(&path, &AES256[..AES256.len() - 512]).unwrap();
    let error = extract_with_report(&path, &out, Some(PASSWORD)).unwrap_err();
    assert!(
        format!("{error:#}").contains("Truncated encrypted DMG ciphertext"),
        "{error:#}"
    );
    assert!(!out.exists());
}

#[test]
fn cli_unlocks_apple_encrypted_apfs_using_stdin() {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let fixture = include_bytes!("fixtures/dmg_encrypted/apfs-aes256.dmg");
    let tmp = tempfile::tempdir().unwrap();
    let image = tmp.path().join("locked.dmg");
    let destination = tmp.path().join("out");
    fs::write(&image, fixture).unwrap();
    let executable = env!("CARGO_BIN_EXE_cratezip");
    let list = Command::new(executable)
        .arg("list")
        .arg(&image)
        .output()
        .unwrap();
    assert!(list.status.success());
    let list = String::from_utf8(list.stdout).unwrap();
    assert!(list.contains("Password required"));
    assert!(!list.contains("data.txt"));
    let mut extract = Command::new(executable)
        .args(["extract", "--password-stdin"])
        .arg(&image)
        .arg(&destination)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = extract.stdin.take().unwrap();
    stdin.write_all(PASSWORD).unwrap();
    stdin.write_all(b"\n").unwrap();
    drop(stdin);
    let output = extract.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::read(destination.join("nested/data.txt")).unwrap(),
        b"CrateZip APFS test\n"
    );
    assert!(fs::symlink_metadata(destination.join("Applications")).is_err());
}

#[test]
fn encrypted_dmg_signature_crosses_numbered_volume_boundary() {
    let tmp = tempfile::tempdir().unwrap();
    let prefix = tmp.path().join("encrypted.dmg.001");
    let remainder = tmp.path().join("encrypted.dmg.002");
    fs::write(&prefix, &AES128[..7]).unwrap();
    fs::write(&remainder, &AES128[7..]).unwrap();
    let info = inspect_with_password(&remainder, Some(PASSWORD)).unwrap();
    assert_eq!((info.format, info.volumes), (Format::Dmg, 2));
    assert!(info.password_protected);
}
