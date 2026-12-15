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

#[path = "support/phase2.rs"]
mod phase2;

#[test]
#[ignore = "Requires pinned 7-Zip 26.06"]
fn phase2_single_encryption_oracle() {
    use phase2::*;

    let tool = reference_tool();
    cli_identity();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let file = "synthetic.txt";
    let directory = "synthetic-directory";
    let content = b"Cross-tool protected archive fixture.\n";
    fs::write(root.join(file), content).unwrap();
    fs::create_dir(root.join(directory)).unwrap();
    let mut receipt = String::new();
    for (id, format, hidden, source, password) in [
        ("7Z-PRIVATE", "7z", true, file, UNICODE_PASSWORD),
        ("7Z-CONTENTS", "7z", false, file, UNICODE_PASSWORD),
        ("7Z-DIRECTORY", "7z", true, directory, UNICODE_PASSWORD),
        ("ZIP-AES-ASCII", "zip", false, file, ASCII_PASSWORD),
        ("ZIP-AES-UNICODE", "zip", false, file, UNICODE_PASSWORD),
    ] {
        let password_arg = format!("-p{password}");
        for upstream in [false, true] {
            let producer = if upstream { "7zip" } else { "cratezip" };
            let case = format!("ENC-{id}-{producer}");
            let archive = format!("{case}.{format}");
            let archive_path = root.join(&archive);
            if upstream {
                let format_arg = format!("-t{format}");
                let mut args = vec!["a", &format_arg, &password_arg];
                if format == "zip" {
                    args.push("-mem=AES256");
                } else if hidden {
                    args.push("-mhe=on");
                }
                args.extend([&archive, source]);
                let added = run(&tool, root, &args, None);
                if id == "ZIP-AES-UNICODE" {
                    assert_eq!(added.status.code(), Some(2), "{case}");
                    assert!(!archive_path.exists(), "{case} produced an archive");
                    receipt.push_str(&format!(
                        "case_id={case} status=reference-rejected exit_status=2\n"
                    ));
                    continue;
                }
                pass(&added, &case);
            } else {
                let mut args = vec!["create", "--password-stdin"];
                if hidden {
                    args.push("--encrypt-names");
                }
                args.extend([&archive, source]);
                pass(&cli(root, &args, Some(password)), &case);
            }
            let unchanged = file_hash(&archive_path);
            let no_password = run(&tool, root, &["l", &archive], None);
            assert_eq!(has_text(&no_password, source), !hidden, "{case}");
            let unlocked = run(&tool, root, &["l", &password_arg, &archive], None);
            pass(&unlocked, &case);
            assert!(has_text(&unlocked, source), "{case}");
            if upstream {
                assert_eq!(
                    has_text(&cli(root, &["list", &archive], None), source),
                    !hidden
                );
                let listed = cli(
                    root,
                    &["list", "--password-stdin", &archive],
                    Some(password),
                );
                pass(&listed, &case);
                assert!(has_text(&listed, source), "{case}");
            }
            let output = format!("{case}-out");
            if upstream {
                pass(
                    &cli(
                        root,
                        &["test", "--password-stdin", &archive],
                        Some(password),
                    ),
                    &case,
                );
                pass(
                    &cli(
                        root,
                        &["extract", "--password-stdin", &archive, &output],
                        Some(password),
                    ),
                    &case,
                );
            } else {
                let destination = format!("-o{output}");
                let verified = run(&tool, root, &["t", &password_arg, &archive], None);
                if cfg!(windows) && id == "ZIP-AES-UNICODE" {
                    // The Windows reference rejects this password during AES ZIP decoding.
                    assert_eq!(verified.status.code(), Some(2), "{case}");
                    let failed = run(
                        &tool,
                        root,
                        &["x", &password_arg, "-oreference-unicode-zip", &archive],
                        None,
                    );
                    assert_eq!(failed.status.code(), Some(2), "{case}");
                    pass(
                        &cli(
                            root,
                            &["test", "--password-stdin", &archive],
                            Some(password),
                        ),
                        &case,
                    );
                    pass(
                        &cli(
                            root,
                            &["extract", "--password-stdin", &archive, &output],
                            Some(password),
                        ),
                        &case,
                    );
                    assert_eq!(fs::read(root.join(&output).join(source)).unwrap(), content);
                    assert_eq!(file_hash(&archive_path), unchanged);
                    receipt.push_str(&format!(
                        "case_id={case} status=reference-rejected reference_exit_status=2 cratezip_self_read=pass payload_sha256={}\n",
                        digest(content),
                    ));
                    continue;
                }
                pass(&verified, &case);
                pass(
                    &run(
                        &tool,
                        root,
                        &["x", &password_arg, &destination, &archive],
                        None,
                    ),
                    &case,
                );
            }
            let output_dir = root.join(&output);
            assert_eq!(fs::read_dir(&output_dir).unwrap().count(), 1);
            let output = output_dir.join(source);
            let payload_hash = if source == directory {
                assert!(output.is_dir());
                assert_eq!(fs::read_dir(&output).unwrap().count(), 0);
                digest(b"directory:synthetic-directory")
            } else {
                assert_eq!(fs::read(&output).unwrap(), content);
                file_hash(&output)
            };
            assert_eq!(file_hash(&archive_path), unchanged);
            assert_eq!(fs::read(root.join(file)).unwrap(), content);
            receipt.push_str(&format!(
                "case_id={case} status=pass exit_status=0 payload_sha256={payload_hash} archive_sha256={unchanged}\n"
            ));
        }
    }

    for (name, bytes) in [
        (
            "zipcrypto",
            include_bytes!("fixtures/zipcrypto.zip").as_slice(),
        ),
        ("aes256", include_bytes!("fixtures/aes256.zip").as_slice()),
    ] {
        let archive = format!("{name}.zip");
        fs::write(root.join(&archive), bytes).unwrap();
        let result = format!("{name}-out");
        pass(
            &cli(
                root,
                &["test", "--password-stdin", &archive],
                Some(LEGACY_PASSWORD),
            ),
            name,
        );
        pass(
            &cli(
                root,
                &["extract", "--password-stdin", &archive, &result],
                Some(LEGACY_PASSWORD),
            ),
            name,
        );
        let output = root.join(result).join("payload.txt");
        assert_eq!(fs::read(&output).unwrap(), b"Seven encrypted ZIP fixture\n");
        receipt.push_str(&format!(
            "case_id=ENC-ZIP-FIXTURE-{name} status=pass exit_status=0 payload_sha256={}\n",
            file_hash(&output)
        ));
    }
    record(&receipt);
}
