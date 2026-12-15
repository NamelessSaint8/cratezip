use seven_rust::{CreateEncryption, create_numbered, extract_with_password, inspect};
use std::{fs, process::Command};

#[test]
fn creates_complete_numbered_sets_and_can_open_later_volumes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut state = 28571u32;
    let bytes: Vec<_> = (0..8192)
        .map(|_| {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            (state >> 24) as u8
        })
        .collect();
    let source = root.join("source");
    fs::write(&source, &bytes).unwrap();
    for (name, hide_names) in [("input.7z", true), ("input.zip", false)] {
        let output = root.join(format!("{name}.parts"));
        let pass = b"synthetic volume pass";
        let encryption = CreateEncryption::Password {
            password: pass,
            hide_names,
        };
        let (count, volumes) =
            create_numbered(&[source.clone()], &output, name, 1500, encryption).unwrap();
        assert_eq!(count, 1);
        assert!(volumes > 2);
        assert_eq!(fs::read_dir(&output).unwrap().count(), volumes);
        assert!(create_numbered(&[source.clone()], &output, name, 1500, encryption).is_err());
        if let Ok(tool) = std::env::var("CRATEZIP_REFERENCE_7ZZ") {
            let first = output.join(format!("{name}.001"));
            let result = Command::new(tool)
                .args(["t", "-psynthetic volume pass"])
                .arg(first)
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
        }
        let later = output.join(format!("{name}.002"));
        assert_eq!(inspect(&later).unwrap().volumes, volumes);
        let extracted = root.join(format!("{name}-out"));
        assert!(extract_with_password(&later, &extracted, Some(b"wrong")).is_err());
        assert!(!extracted.exists());
        extract_with_password(&later, &extracted, Some(pass)).unwrap();
        assert_eq!(fs::read(extracted.join("source")).unwrap(), bytes);
    }
    let missing = root.join("not-created");
    assert!(create_numbered(&[source], &missing, "any.7z", 1, CreateEncryption::None).is_err());
    assert!(!missing.exists());
}

#[test]
fn cli_accepts_a_private_password_for_numbered_writes() {
    use std::io::Write;
    use std::process::Stdio;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(root.join("source.txt"), b"private fixture").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_seven-rust"))
        .current_dir(root)
        .args([
            "create-split",
            "--password-stdin",
            "--encrypt-names",
            "parts",
            "output.7z",
            "1024",
            "source.txt",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"fixture password\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let first = root.join("parts/output.7z.001");
    assert!(inspect(&first).unwrap().entries.is_empty());
    assert_eq!(
        seven_rust::test_with_password(&first, Some(b"fixture password")).unwrap(),
        1
    );
}

#[path = "support/phase2.rs"]
mod phase2;

#[test]
#[ignore = "Requires pinned 7-Zip 26.06"]
fn phase2_numbered_oracle_acceptance() {
    use phase2::*;

    let tool = reference_tool();
    cli_identity();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let content = payload(4096);
    fs::write(root.join("payload.bin"), &content).unwrap();
    let mut receipt = String::new();

    for (format, password) in [("7z", UNICODE_PASSWORD), ("zip", ASCII_PASSWORD)] {
        let archive = format!("numbered.{format}");
        let password_arg = format!("-p{password}");
        let format_arg = format!("-t{format}");
        let encryption_arg = if format == "7z" {
            "-mhe=on"
        } else {
            "-mem=AES256"
        };
        let reference_dir = format!("upstream-{format}");
        fs::create_dir(root.join(&reference_dir)).unwrap();
        let reference_archive = format!("{reference_dir}/{archive}");
        pass(
            &run(
                &tool,
                root,
                &[
                    "a",
                    &format_arg,
                    "-mx=0",
                    "-v1500b",
                    encryption_arg,
                    &password_arg,
                    &reference_archive,
                    "payload.bin",
                ],
                None,
            ),
            "reference numbered creation",
        );
        let local_dir = format!("cratezip-{format}");
        let mut args = vec!["create-split", "--password-stdin"];
        if format == "7z" {
            args.push("--encrypt-names");
        }
        args.extend([local_dir.as_str(), &archive, "1500", "payload.bin"]);
        pass(
            &cli(root, &args, Some(password)),
            "CrateZip numbered creation",
        );

        for (producer, folder) in [("cratezip", &local_dir), ("7zip", &reference_dir)] {
            let count = fs::read_dir(root.join(folder)).unwrap().count();
            assert!(count >= 3);
            let parts: Vec<_> = (1..=count)
                .map(|n| format!("{folder}/{archive}.{n:03}"))
                .collect();
            let before: Vec<_> = parts
                .iter()
                .map(|part| file_hash(&root.join(part)))
                .collect();
            let id = format!("VOL-NUMBERED-{format}-{producer}");
            if producer == "cratezip" {
                let destination = format!("-o{id}-out");
                pass(
                    &run(&tool, root, &["t", &password_arg, &parts[0]], None),
                    &id,
                );
                pass(
                    &run(
                        &tool,
                        root,
                        &["x", &password_arg, &destination, &parts[0]],
                        None,
                    ),
                    &id,
                );
                assert_eq!(
                    fs::read(root.join(format!("{id}-out/payload.bin"))).unwrap(),
                    content
                );
                receipt.push_str(&format!(
                    "case_id={id} status=pass selected_part=001 parts={count} exit_status=0 payload_sha256={}\n", digest(&content)
                ));
            } else {
                for (index, part) in parts.iter().enumerate() {
                    let n = index + 1;
                    let listed = cli(root, &["list", "--password-stdin", part], Some(password));
                    pass(&listed, &id);
                    assert!(has_text(&listed, &format!("{count} volume(s)")));
                    pass(
                        &cli(root, &["test", "--password-stdin", part], Some(password)),
                        &id,
                    );
                    let output = format!("{id}-{n}-out");
                    pass(
                        &cli(
                            root,
                            &["extract", "--password-stdin", part, &output],
                            Some(password),
                        ),
                        &id,
                    );
                    assert_eq!(
                        fs::read(root.join(output).join("payload.bin")).unwrap(),
                        content
                    );
                    receipt.push_str(&format!(
                        "case_id={id} status=pass selected_part={n:03} parts={count} exit_status=0 payload_sha256={}\n", digest(&content)
                    ));
                }
            }

            for failure in ["missing", "truncated", "occupied"] {
                let folder = format!("{id}-{failure}");
                fs::create_dir(root.join(&folder)).unwrap();
                for (i, original) in parts.iter().enumerate() {
                    if failure == "missing" && i == 1 {
                        continue;
                    }
                    let mut data = fs::read(root.join(original)).unwrap();
                    if failure == "truncated" && i == count - 1 {
                        data.pop().unwrap();
                    }
                    fs::write(root.join(format!("{folder}/{archive}.{:03}", i + 1)), data).unwrap();
                }
                let destination = format!("{id}-{failure}-out");
                let sentinel = root.join(&destination).join("sentinel");
                if failure == "occupied" {
                    fs::create_dir(root.join(&destination)).unwrap();
                    fs::write(&sentinel, b"keep this destination").unwrap();
                }
                let selected = format!("{folder}/{archive}.001");
                let result = cli(
                    root,
                    &["extract", "--password-stdin", &selected, &destination],
                    Some(password),
                );
                assert!(!result.status.success(), "{id} {failure}");
                assert!(!has_text(&result, "Extracted "));
                if failure == "occupied" {
                    assert_eq!(fs::read(sentinel).unwrap(), b"keep this destination");
                    assert_eq!(fs::read_dir(root.join(&destination)).unwrap().count(), 1);
                } else {
                    assert!(!root.join(&destination).exists());
                }
                no_staging(root);
                receipt.push_str(&format!(
                    "case_id={id}-{failure} status=pass exit_status={} no_output_published=true\n",
                    result.status.code().unwrap()
                ));
            }
            assert_eq!(
                parts
                    .iter()
                    .map(|part| file_hash(&root.join(part)))
                    .collect::<Vec<_>>(),
                before
            );
        }
        assert_eq!(fs::read(root.join("payload.bin")).unwrap(), content);
    }
    record(&receipt);
}
