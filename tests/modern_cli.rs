#[path = "support/phase3.rs"]
mod support;

use std::{fs, path::Path};
use support::{cli, pass};

fn succeed(root: &Path, args: &[&str]) -> String {
    let result = cli(root, args, None);
    pass(&result, &args.join(" "));
    String::from_utf8(result.stdout).unwrap()
}

#[test]
fn modern_commands_preserve_sequential_option_admission() {
    let lab = tempfile::tempdir().unwrap();
    let root = lab.path();
    fs::write(root.join("member.txt"), b"payload").unwrap();
    succeed(
        root,
        &[
            "create",
            "--level",
            "0",
            "--",
            "--archive.zip",
            "member.txt",
        ],
    );
    let listing = succeed(
        root,
        &["list", "--member", "member.txt", "--", "--archive.zip"],
    );
    assert!(listing.contains("member.txt"));
    succeed(
        root,
        &[
            "extract",
            "--member",
            "member.txt",
            "--flat",
            "--",
            "--archive.zip",
            "output",
        ],
    );
    assert_eq!(
        fs::read(root.join("output/member.txt")).unwrap(),
        b"payload"
    );
}

#[test]
fn modern_options_preserve_stage_specific_errors() {
    let lab = tempfile::tempdir().unwrap();
    let root = lab.path();
    fs::write(root.join("member.txt"), b"payload").unwrap();
    let invalid: &[(&[&str], &str)] = &[
        (
            &[
                "list",
                "--member",
                "member.txt",
                "--volume",
                "bad",
                "--archive.zip",
            ],
            "CrateZip\n",
        ),
        (
            &["list", "--volume", "bad", "--archive.zip"],
            "Provide a one-based Apple volume number",
        ),
        (
            &["create", "--encrypt-names", "new.7z", "member.txt"],
            "--encrypt-names requires --password-stdin first",
        ),
        (
            &["create", "--level", "bad", "new.zip", "member.txt"],
            "Provide a numeric compression level",
        ),
        (
            &["create", "--solid", "bad", "new.zip", "member.txt"],
            "Use --solid on or --solid off",
        ),
        (&["list", "--level", "1", "--archive.zip"], "CrateZip\n"),
    ];
    for (args, diagnostic) in invalid {
        let result = cli(root, args, None);
        assert_eq!(result.status.code(), Some(1), "{args:?}");
        assert!(
            String::from_utf8_lossy(&result.stderr).contains(diagnostic),
            "{args:?}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
    assert!(!root.join("new.7z").exists());
    assert!(!root.join("new.zip").exists());
}

#[test]
fn modern_command_operand_bounds_and_platform_gates_preserve_help() {
    let lab = tempfile::tempdir().unwrap();
    let root = lab.path();
    let invalid: &[&[&str]] = &[
        &["test", "--", "--archive.zip"],
        &["extract-here", "--", "--archive.zip", "extra"],
        &["list", "--flat", "--archive.zip"],
        &["create-split", "parts", "name.zip", "1024"],
        &["rename", "--archive.zip", "member.txt"],
        &["pq-open", "input.age", "identity.age"],
        &["open", "--archive.zip", "extra"],
        &["mobile-extract", "--archive.zip", "one", "two"],
        &["unknown-command", "--archive.zip"],
    ];
    for args in invalid {
        let result = cli(root, args, None);
        assert_eq!(result.status.code(), Some(1), "{args:?}");
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("CrateZip\n"),
            "{args:?}"
        );
    }
}

#[test]
fn modern_pq_commands_roundtrip_archive_bytes() {
    let lab = tempfile::tempdir().unwrap();
    let root = lab.path();
    fs::write(root.join("payload"), b"archive data").unwrap();
    succeed(root, &["create", "archive.zip", "payload"]);
    let recipient = succeed(root, &["pq-keygen", "identity.age"]);
    assert!(recipient.starts_with("age1pq"));
    succeed(
        root,
        &["pq-seal", "archive.zip", recipient.trim(), "sealed.age"],
    );
    succeed(
        root,
        &["pq-open", "sealed.age", "identity.age", "opened.zip"],
    );
    assert_eq!(
        fs::read(root.join("opened.zip")).unwrap(),
        fs::read(root.join("archive.zip")).unwrap()
    );
}
