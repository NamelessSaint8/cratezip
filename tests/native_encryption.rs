use seven_rust::{
    CreateEncryption, create_with_encryption, extract_with_password, inspect,
    inspect_with_password, test, test_with_password,
};
use std::fs;
use std::path::Path;
use std::process::Command;

const PASSWORD: &[u8] = "fixture123-Ω".as_bytes();

fn create(path: &Path, src: &Path, hidden: bool) {
    create_with_encryption(
        &[src.to_owned()],
        path,
        CreateEncryption::Password {
            password: PASSWORD,
            hide_names: hidden,
        },
    )
    .unwrap();
}

#[test]
fn native_archive_passwords_protect_data_and_optionally_names() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let path = root.join("synthetic-dependent.txt");
    let data = b"archive fixture\n".repeat(1000);
    fs::write(&path, &data).unwrap();
    for (name, hidden) in [("data.7z", false), ("hidden.7z", true), ("data.zip", false)] {
        let archive = root.join(name);
        create(&archive, &path, hidden);
        let info = inspect(&archive).unwrap();
        assert!(info.password_protected);
        assert_eq!(info.entries.is_empty(), hidden);
        let unlocked = inspect_with_password(&archive, Some(PASSWORD)).unwrap();
        assert!(unlocked.password_protected);
        assert_eq!(unlocked.entries[0].name, "synthetic-dependent.txt");
        let result = root.join(format!("{name}-output"));
        assert!(test(&archive).is_err());
        assert!(extract_with_password(&archive, &result, Some(b"incorrect")).is_err());
        assert!(!result.exists());
        assert_eq!(test_with_password(&archive, Some(PASSWORD)).unwrap(), 1);
        extract_with_password(&archive, &result, Some(PASSWORD)).unwrap();
        assert_eq!(
            fs::read(result.join("synthetic-dependent.txt")).unwrap(),
            data
        );
    }
}

#[test]
fn directory_only_7z_hides_names_and_zip_refuses_header_encryption() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let folder = root.join("synthetic-directory");
    fs::create_dir(&folder).unwrap();
    let path = root.join("private.7z");
    create(&path, &folder, true);
    assert!(inspect(&path).unwrap().entries.is_empty());
    assert!(test(&path).is_err());
    assert!(inspect_with_password(&path, Some(b"incorrect")).is_err());
    let unlocked = inspect_with_password(&path, Some(PASSWORD)).unwrap();
    assert!(unlocked.password_protected);
    assert_eq!(unlocked.entries[0].name, "synthetic-directory");
    let out = root.join("out");
    assert_eq!(
        extract_with_password(&path, &out, Some(PASSWORD)).unwrap(),
        1
    );
    assert!(out.join("synthetic-directory").is_dir());

    let zip = root.join("private.zip");
    assert!(
        create_with_encryption(
            &[folder],
            &zip,
            CreateEncryption::Password {
                password: PASSWORD,
                hide_names: true
            },
        )
        .is_err()
    );
    assert!(!zip.exists());
}

#[test]
fn upstream_7zip_native_encryption_when_available() {
    let Ok(tool) = std::env::var("CRATEZIP_REFERENCE_7ZZ") else {
        return;
    };
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let local = root.join("local.7z");
    let file = root.join("local-source.txt");
    fs::write(&file, b"cross implementation synthetic fixture").unwrap();
    create(&local, &file, true);
    let reference_pass = format!("-p{}", std::str::from_utf8(PASSWORD).unwrap());
    for args in [
        vec!["t", &reference_pass, "local.7z"],
        vec!["x", &reference_pass, "-oexternal", "local.7z"],
    ] {
        let output = Command::new(&tool)
            .current_dir(root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    assert_eq!(
        fs::read(root.join("external/local-source.txt")).unwrap(),
        fs::read(&file).unwrap()
    );
    let denied = Command::new(&tool)
        .current_dir(root)
        .args(["l", "-pincorrect", "local.7z"])
        .output()
        .unwrap();
    assert!(!denied.status.success());
    assert!(!String::from_utf8_lossy(&denied.stdout).contains("local-source.txt"));
    assert!(!String::from_utf8_lossy(&denied.stderr).contains("local-source.txt"));

    let randomish: Vec<u8> = (0usize..10_000)
        .scan(999_931u32, |x, _| {
            *x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            Some((*x >> 24) as u8)
        })
        .collect();
    fs::write(root.join("upstream-source.bin"), &randomish).unwrap();
    let added = Command::new(&tool)
        .current_dir(root)
        .args([
            "a",
            "-t7z",
            "-mhe=on",
            "-mx=0",
            "-v2000b",
            &reference_pass,
            "up.7z",
            "upstream-source.bin",
        ])
        .output()
        .unwrap();
    assert!(
        added.status.success(),
        "{}",
        String::from_utf8_lossy(&added.stderr)
    );
    let later = root.join("up.7z.002");
    assert!(later.exists());
    assert!(inspect(&later).unwrap().entries.is_empty());
    let out = root.join("our-upstream");
    assert!(test_with_password(&later, Some(b"incorrect")).is_err());
    extract_with_password(&later, &out, Some(PASSWORD)).unwrap();
    assert_eq!(
        fs::read(out.join("upstream-source.bin")).unwrap(),
        randomish
    );
}
