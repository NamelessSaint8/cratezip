use cratezip::{
    ArchiveReadOptions, Format, Selection, extract_here_with_password, extract_with_password,
    inspect, inspect_with_password, manifest, test, test_with_password,
};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const PASS: &[u8] = b"SYNTHETIC";
fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/rar")
        .join(name)
}

fn verify_texts(path: &Path) {
    assert_eq!(
        fs::read(path.join("one.txt")).unwrap(),
        b"CrateZip synthetic archive fixture\n".repeat(100)
    );
    assert_eq!(
        fs::read(path.join("two.txt")).unwrap(),
        b"CrateZip synthetic archive data\n".repeat(110)
    );
}

#[test]
fn independently_generated_solid_rar5_lists_tests_and_extracts() {
    let dir = tempfile::tempdir().unwrap();
    let archive = fixture("solid.rar");
    let info = inspect(&archive).unwrap();
    assert_eq!(info.format, Format::Rar);
    assert_eq!(info.entries.len(), 2);
    assert!(!info.password_protected);
    assert_eq!(test(&archive).unwrap(), 2);
    let out = dir.path().join("out");
    assert_eq!(extract_with_password(&archive, &out, None).unwrap(), 2);
    verify_texts(&out);
}

#[test]
fn duplicate_rar_members_cannot_be_published() {
    let archive = fixture("duplicate-names.rar");
    assert_eq!(test(&archive).unwrap(), 2);
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    let error = extract_with_password(&archive, &out, None).unwrap_err();
    assert!(error.to_string().contains("Duplicate RAR entry"));
    assert!(!out.exists());
}

#[test]
fn data_and_header_encryption_require_correct_password() {
    let dir = tempfile::tempdir().unwrap();
    for (name, listed_without_password) in [("data-encrypted.rar", 2), ("headers-encrypted.rar", 0)]
    {
        let archive = fixture(name);
        let info = inspect(&archive).unwrap();
        assert!(info.password_protected);
        assert_eq!(info.entries.len(), listed_without_password);
        assert_eq!(
            inspect_with_password(&archive, Some(PASS))
                .unwrap()
                .entries
                .len(),
            2
        );
        assert!(test(&archive).is_err());
        let out = dir.path().join(name);
        assert!(extract_with_password(&archive, &out, Some(b"incorrect")).is_err());
        assert!(!out.exists());
        assert_eq!(test_with_password(&archive, Some(PASS)).unwrap(), 2);
        assert_eq!(
            extract_with_password(&archive, &out, Some(PASS)).unwrap(),
            2
        );
        verify_texts(&out);
        let rows = manifest(
            &archive,
            ArchiveReadOptions {
                password: Some(PASS),
                ..Default::default()
            },
            &Selection::default(),
        )
        .unwrap();
        assert_eq!(rows.len(), 2);
        for row in rows {
            let bytes = fs::read(out.join(&row.name)).unwrap();
            assert_eq!(row.size, bytes.len() as u64);
            assert_eq!(row.sha256, Some(format!("{:x}", Sha256::digest(bytes))));
        }
    }
}

#[test]
fn native_encrypted_volumes_accept_later_part_and_fail_on_gap() {
    let dir = tempfile::tempdir().unwrap();
    for part in 1..=5 {
        let name = format!("numbered.part{part}.rar");
        fs::copy(fixture(&name), dir.path().join(name)).unwrap();
    }
    let later = dir.path().join("numbered.part2.rar");
    let info = inspect(&later).unwrap();
    assert_eq!(info.volumes, 5);
    assert_eq!(info.entries.len(), 1);
    assert_eq!(test_with_password(&later, Some(PASS)).unwrap(), 1);
    let (out, count) = extract_here_with_password(&later, Some(PASS)).unwrap();
    assert_eq!(out.file_name().unwrap(), "numbered");
    assert_eq!(count, 1);
    let data = fs::read(out.join("random.bin")).unwrap();
    assert_eq!(
        format!("{:x}", Sha256::digest(data)),
        "959b9b20d9192b9addee4956287037a3a5e4a74a94a8519d649f3e66449d01c7"
    );
    let options = ArchiveReadOptions {
        password: Some(PASS),
        ..Default::default()
    };
    let selection = Selection::default();
    let rows = manifest(&later, options, &selection).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].size, 5500);
    assert_eq!(
        rows[0].sha256.as_deref(),
        Some("959b9b20d9192b9addee4956287037a3a5e4a74a94a8519d649f3e66449d01c7")
    );
    fs::remove_file(dir.path().join("numbered.part3.rar")).unwrap();
    assert!(manifest(&later, options, &selection).is_err());
    let out = dir.path().join("must-not-publish");
    assert!(extract_with_password(&later, &out, Some(PASS)).is_err());
    assert!(!out.exists());
}

#[test]
fn rar_rejects_a_foreign_or_out_of_order_volume_before_extraction() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("set.part1.rar");
    let next = dir.path().join("set.part2.rar");
    let output = dir.path().join("out");
    fs::copy(fixture("numbered.part1.rar"), &archive).unwrap();

    for name in ["solid.rar", "numbered.part3.rar"] {
        fs::copy(fixture(name), &next).unwrap();
        let error = extract_with_password(&archive, &output, Some(PASS)).unwrap_err();
        assert!(
            format!("{error:#}").contains("Mismatch in RAR volume 2"),
            "{error:#}"
        );
        assert!(!output.exists());
    }
    fs::write(&next, b"not a RAR volume").unwrap();
    let error = extract_with_password(&archive, &output, Some(PASS)).unwrap_err();
    assert!(
        format!("{error:#}").contains("Read RAR volume"),
        "{error:#}"
    );
    assert!(!output.exists());
}

#[test]
fn rar_requires_the_start_of_a_native_set_and_refuses_nested_splitting() {
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("out");
    let misnamed = dir.path().join("later.rar");
    fs::copy(fixture("numbered.part2.rar"), &misnamed).unwrap();
    let error = extract_with_password(&misnamed, &output, Some(PASS)).unwrap_err();
    assert!(
        format!("{error:#}").contains("Start with the first RAR volume"),
        "{error:#}"
    );
    assert!(!output.exists());

    let first = dir.path().join("nested.rar.001");
    let bytes = fs::read(fixture("numbered.part1.rar")).unwrap();
    let (prefix, suffix) = bytes.split_at(bytes.len() / 2);
    fs::write(&first, prefix).unwrap();
    fs::write(dir.path().join("nested.rar.002"), suffix).unwrap();
    let error = extract_with_password(&first, &output, Some(PASS)).unwrap_err();
    assert!(
        format!("{error:#}")
            .contains("RAR volume sets cannot also be wrapped in numbered byte splits"),
        "{error:#}"
    );
    assert!(!output.exists());
}

#[test]
fn incorrect_password_cannot_list_encrypted_rar_headers() {
    let archive = fixture("headers-encrypted.rar");
    let error = inspect_with_password(&archive, Some(b"incorrect"))
        .err()
        .unwrap();
    assert!(
        format!("{error:#}")
            .to_ascii_lowercase()
            .contains("password"),
        "{error:#}"
    );
}

#[test]
fn cli_can_list_encrypted_headers_via_stdin() {
    let mut command = Command::new(env!("CARGO_BIN_EXE_cratezip"))
        .args(["list", "--password-stdin"])
        .arg(fixture("headers-encrypted.rar"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    command
        .stdin
        .take()
        .unwrap()
        .write_all(&[PASS, b"\n"].concat())
        .unwrap();
    let output = command.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .contains("one.txt")
    );
}
