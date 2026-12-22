#[path = "support/phase2.rs"]
mod phase2;

use phase2::*;
use std::{fs, path::Path};

#[test]
#[ignore = "Requires pinned 7-Zip 26.06"]
fn phase2_failure_oracle_acceptance() {
    let tool = reference_tool();
    cli_identity();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let content = payload(4096);
    fs::write(root.join("payload.bin"), &content).unwrap();
    let mut receipt = String::new();
    for format in ["7z", "zip"] {
        verify_archive_failures(root, &tool, format, &mut receipt);
    }
    verify_missing_volume(root, &mut receipt);
    record(&receipt);
}

fn verify_archive_failures(root: &Path, tool: &Path, format: &str, receipt: &mut String) {
    let content = payload(4096);
    let archive = format!("protected.{format}");
    let password_arg = format!("-p{ASCII_PASSWORD}");
    let format_arg = format!("-t{format}");
    let encryption_arg = if format == "7z" {
        "-mhe=on"
    } else {
        "-mem=AES256"
    };
    pass(
        &run(
            tool,
            root,
            &[
                "a",
                &format_arg,
                "-mx=0",
                encryption_arg,
                &password_arg,
                &archive,
                "payload.bin",
            ],
            None,
        ),
        "failure fixture creation",
    );
    let bytes = fs::read(root.join(&archive)).unwrap();
    let (damaged, short) = create_corrupt_copies(root, format, &bytes);

    for (case, input, password, expected_error) in [
        ("absent", archive.as_str(), None, "password"),
        ("wrong", &archive, Some(WRONG_PASSWORD), "password"),
        ("short", &short, Some(ASCII_PASSWORD), ""),
        ("corrupt", &damaged, Some(ASCII_PASSWORD), ""),
        ("occupied", &archive, Some(ASCII_PASSWORD), "already exists"),
    ] {
        verify_failure_case(
            root,
            format,
            (case, input, password, expected_error),
            receipt,
        );
    }
    assert_eq!(fs::read(root.join(&archive)).unwrap(), bytes);

    // A valid retry after rejection confirms the fixture and its original bytes still work.
    let retry = format!("{format}-retry");
    pass(
        &cli(
            root,
            &["extract", "--password-stdin", &archive, &retry],
            Some(ASCII_PASSWORD),
        ),
        "valid retry",
    );
    assert_eq!(
        fs::read(root.join(retry).join("payload.bin")).unwrap(),
        content
    );
    receipt.push_str(&format!(
        "case_id=FAIL-{format}-retry status=pass exit_status=0 payload_sha256={}\n",
        digest(&content)
    ));
}

fn verify_missing_volume(root: &Path, receipt: &mut String) {
    let result = cli(
        root,
        &[
            "create-split",
            "--password-stdin",
            "parts",
            "missing.zip",
            "1500",
            "payload.bin",
        ],
        Some(ASCII_PASSWORD),
    );
    pass(&result, "missing part fixture creation");
    let first = root.join("parts/missing.zip.001");
    let last = root.join("parts/missing.zip.003");
    let before = [file_hash(&first), file_hash(&last)];
    fs::remove_file(root.join("parts/missing.zip.002")).unwrap();
    let result = cli(
        root,
        &[
            "extract",
            "--password-stdin",
            "parts/missing.zip.001",
            "missing-out",
        ],
        Some(ASCII_PASSWORD),
    );
    assert_eq!(result.status.code(), Some(1));
    assert!(has_text(&result, "Missing volume 002"));
    assert!(!root.join("missing-out").exists());
    no_staging(root);
    assert_eq!([file_hash(&first), file_hash(&last)], before);
    receipt.push_str(
        "case_id=FAIL-numbered-missing status=pass exit_status=1 no_output_published=true\n",
    );
}

fn verify_failure_case(
    root: &Path,
    format: &str,
    fixture: (&str, &str, Option<&str>, &str),
    receipt: &mut String,
) {
    let (case, input, password, expected_error) = fixture;
    let destination = format!("{format}-{case}-out");
    let path = root.join(&destination);
    let sentinel = path.join("sentinel");
    if case == "occupied" {
        fs::create_dir(&path).unwrap();
        fs::write(&sentinel, b"occupied destination").unwrap();
    } else {
        let args = credential_args("test", input, password);
        let result = cli(root, &args, password);
        assert_eq!(result.status.code(), Some(1), "{format} {case} integrity");
        assert!(!has_text(&result, "Verified "));
    }
    let mut args = credential_args("extract", input, password);
    args.push(&destination);
    let before = file_hash(&root.join(input));
    let result = cli(root, &args, password);
    assert_eq!(result.status.code(), Some(1), "{format} {case} extraction");
    let message = String::from_utf8_lossy(&result.stderr);
    assert!(message.starts_with("Error: ") && message.len() > 7);
    assert!(
        message.to_lowercase().contains(expected_error),
        "{format} {case} diagnostic"
    );
    assert!(!has_text(&result, "Extracted "));
    assert_eq!(file_hash(&root.join(input)), before);
    if case == "occupied" {
        assert_eq!(fs::read(&sentinel).unwrap(), b"occupied destination");
        assert_eq!(fs::read_dir(path).unwrap().count(), 1);
    } else {
        assert!(!path.exists());
    }
    no_staging(root);
    receipt.push_str(&format!(
        "case_id=FAIL-{format}-{case} status=pass exit_status=1 original_sha256={before} no_output_published=true\n"
    ));
}

fn credential_args<'a>(verb: &'a str, input: &'a str, password: Option<&str>) -> Vec<&'a str> {
    std::iter::once(verb)
        .chain(password.map(|_| "--password-stdin"))
        .chain([input])
        .collect()
}

fn create_corrupt_copies(root: &Path, format: &str, bytes: &[u8]) -> (String, String) {
    let mut corrupt = bytes.to_vec();
    let offset = if format == "zip" {
        assert_eq!(&bytes[..4], b"PK\x03\x04");
        let name_len = u16::from_le_bytes([bytes[26], bytes[27]]) as usize;
        let extra_len = u16::from_le_bytes([bytes[28], bytes[29]]) as usize;
        30 + name_len + extra_len + 16 + 2
    } else {
        bytes.len() - 1
    };
    corrupt[offset] ^= 1;
    let damaged = format!("damaged.{format}");
    let short = format!("short.{format}");
    fs::write(root.join(&damaged), &corrupt).unwrap();
    fs::write(root.join(&short), &bytes[..bytes.len() - 1]).unwrap();
    (damaged, short)
}
