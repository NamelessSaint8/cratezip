use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
    time::{Duration, UNIX_EPOCH},
};

fn cli_command(directory: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_cratezip"));
    command.current_dir(directory);
    command
}

fn cli(directory: &Path, args: &[&str]) -> Output {
    cli_command(directory).args(args).output().unwrap()
}

fn succeed(directory: &Path, args: &[&str]) -> String {
    let result = cli(directory, args);
    assert!(
        result.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap()
}

fn cli_with_input(directory: &Path, args: &[&str], input: &[u8]) -> Output {
    let mut child = cli_command(directory)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

fn closed_pipe() -> Stdio {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    writer.into()
}

#[test]
fn short_commands_create_list_update_and_extract_with_native_paths() {
    let lab = tempfile::tempdir().unwrap();
    let path = lab.path();
    fs::create_dir(path.join("tree")).unwrap();
    fs::write(path.join("tree/é.txt"), b"first").unwrap();
    succeed(path, &["a", "sample", "-tzip", "tree"]);
    assert!(succeed(path, &["l", "-slt", "sample.zip"]).contains("Path = tree/é.txt"));
    fs::write(path.join("tree/é.txt"), b"modified").unwrap();
    succeed(path, &["u", "sample.zip", "tree"]);
    succeed(path, &["rn", "sample.zip", "tree/é.txt", "tree/日本語.txt"]);
    succeed(path, &["t", "sample.zip"]);
    succeed(path, &["x", "sample.zip", "-ooutput", "tree/日本語.txt"]);
    assert_eq!(
        fs::read(path.join("output/tree/日本語.txt")).unwrap(),
        b"modified"
    );
    succeed(path, &["e", "sample.zip", "-ooutput", "*.txt", "-r"]);
    assert_eq!(
        fs::read(path.join("output/日本語.txt")).unwrap(),
        b"modified"
    );
    succeed(path, &["e", "sample.zip", "tree/日本語.txt"]);
    assert_eq!(fs::read(path.join("日本語.txt")).unwrap(), b"modified");
    fs::write(path.join("日本語.txt"), b"occupied").unwrap();
    assert_eq!(
        cli(path, &["e", "sample.zip", "tree/日本語.txt"])
            .status
            .code(),
        Some(2)
    );
    assert_eq!(fs::read(path.join("日本語.txt")).unwrap(), b"occupied");
    succeed(path, &["d", "sample.zip", "tree/日本語.txt"]);
    assert!(!succeed(path, &["l", "sample.zip"]).contains("日本語.txt"));
    assert_eq!(cli(path, &["t", "missing.zip"]).status.code(), Some(2));
    assert_eq!(
        cli(path, &["t", "-unknown", "sample.zip"]).status.code(),
        Some(7)
    );
}

#[test]
fn short_command_catalogue_preserves_operand_roles_and_switch_admission() {
    let lab = tempfile::tempdir().unwrap();
    let root = lab.path();
    fs::write(root.join("member.txt"), b"payload").unwrap();
    let list = "member.txt\r\n"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect::<Vec<_>>();
    fs::write(root.join("sources.txt"), list).unwrap();
    // The first ordinary path is the archive even after listfile operands and --.
    succeed(
        root,
        &["a", "@sources.txt", "-scsUTF-16LE", "--", "-archive.zip"],
    );
    assert_eq!(
        succeed(root, &["x", "-so", "--", "-archive.zip"]),
        "payload"
    );
    let original = fs::read(root.join("-archive.zip")).unwrap();
    let invalid: &[&[&str]] = &[
        &["i", "member.txt"],
        &["b", "1", "2"],
        &["h"],
        &["l"],
        &["t", "-slt", "--", "-archive.zip"],
        &["l", "-aoa", "--", "-archive.zip"],
        &["d", "--", "-archive.zip"],
        &["rn", "--", "-archive.zip", "member.txt"],
        &["rn", "-r", "--", "-archive.zip", "member.txt", "new.txt"],
        &["a", "@sources.txt", "-scsUTF-16LE"],
        &["u", "--", "-archive.zip"],
    ];
    for args in invalid {
        let result = cli(root, args);
        assert_eq!(result.status.code(), Some(7), "{args:?}");
        assert!(String::from_utf8_lossy(&result.stderr).contains("Command line error:"));
    }
    assert_eq!(fs::read(root.join("-archive.zip")).unwrap(), original);
    // A delete include switch satisfies the member operand requirement.
    succeed(root, &["d", "-i!member.txt", "--", "-archive.zip"]);
    assert!(!succeed(root, &["l", "--", "-archive.zip"]).contains("member.txt"));
}

#[test]
fn short_cli_reports_scan_warnings_and_leaves_unmatched_operations_as_noops() {
    let lab = tempfile::tempdir().unwrap();
    let path = lab.path();
    fs::write(path.join("present.txt"), b"keep").unwrap();
    let warned = cli(path, &["a", "archive.zip", "present.txt", "missing.txt"]);
    assert_eq!(warned.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&warned.stderr).contains("missing.txt"));
    assert!(!String::from_utf8_lossy(&warned.stdout).contains("Everything is Ok"));
    assert_eq!(
        succeed(path, &["x", "archive.zip", "-so", "present.txt"]),
        "keep"
    );
    let archive = fs::read(path.join("archive.zip")).unwrap();
    let missed = cli(path, &["a", "archive.zip", "missing.txt"]);
    assert_eq!(missed.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&missed.stderr).contains("missing.txt"));
    succeed(path, &["d", "archive.zip", "missing.txt"]);
    succeed(path, &["rn", "archive.zip", "missing.txt", "renamed.txt"]);
    succeed(path, &["x", "archive.zip", "missing.txt", "-oempty"]);
    assert_eq!(fs::read(path.join("archive.zip")).unwrap(), archive);
    assert!(!path.join("empty/present.txt").exists());
    let split = cli(
        path,
        &["a", "split.zip", "-v1k", "present.txt", "missing.txt"],
    );
    assert_eq!(split.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&split.stdout),
        "1 entries in 1 volumes\nScan warnings: 1\n"
    );
    assert_eq!(succeed(path, &["x", "split.zip.001", "-so"]), "keep");
    succeed(path, &["a", "empty.zip", "*.absent"]);
    assert_eq!(succeed(path, &["x", "empty.zip", "-so"]), "");
    succeed(path, &["d", "new.zip", "unused.txt"]);
    succeed(path, &["t", "new.zip"]);
}

#[test]
fn short_cli_freshens_and_synchronizes_selected_zip_and_7z_members() {
    let lab = tempfile::tempdir().unwrap();
    let path = lab.path();
    for format in ["zip", "7z"] {
        let work = path.join(format);
        fs::create_dir(&work).unwrap();
        for name in ["same.txt", "gone.txt", "older.txt", "outside.bin"] {
            fs::write(work.join(name), b"old").unwrap();
        }
        let archive = format!("archive.{format}");
        succeed(&work, &["a", &archive, "*.txt", "outside.bin"]);
        fs::remove_file(work.join("gone.txt")).unwrap();
        fs::write(work.join("new.txt"), b"new source").unwrap();
        fs::write(work.join("same.txt"), b"replacement data").unwrap();
        OpenOptions::new()
            .write(true)
            .open(work.join("older.txt"))
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(1_600_000_000))
            .unwrap();

        succeed(&work, &["u", &archive, "-ur0", "*.txt"]);
        let listed = succeed(&work, &["l", &archive, "-slt"]);
        assert!(!listed.contains("Path = new.txt"));
        assert!(listed.contains("Path = gone.txt"));
        assert_eq!(
            succeed(&work, &["x", &archive, "-so", "same.txt"]),
            "replacement data"
        );

        succeed(&work, &["u", &archive, "-uq0x0", "*.txt"]);
        let listed = succeed(&work, &["l", &archive, "-slt"]);
        assert!(!listed.contains("Path = gone.txt"));
        assert!(!listed.contains("Path = older.txt"));
        for name in ["new.txt", "outside.bin", "same.txt"] {
            assert!(listed.contains(&format!("Path = {name}")));
        }
        let unchanged = fs::read(work.join(&archive)).unwrap();
        succeed(&work, &["u", &archive, "-ur0", "*.absent"]);
        assert_eq!(fs::read(work.join(&archive)).unwrap(), unchanged);
        assert_eq!(
            cli(&work, &["u", &archive, "-ur1", "*.txt"]).status.code(),
            Some(7)
        );
        assert_eq!(fs::read(work.join(&archive)).unwrap(), unchanged);
        let empty = format!("empty.{format}");
        succeed(&work, &["a", &empty, "-ur0", "*.txt"]);
        assert!(!succeed(&work, &["l", &empty, "-slt"]).contains("Path = new.txt"));
    }
}

#[test]
fn short_cli_writes_alternate_update_archives_without_replacing_existing_files() {
    let lab = tempfile::tempdir().unwrap();
    for format in ["zip", "7z"] {
        let work = lab.path().join(format);
        fs::create_dir(&work).unwrap();
        fs::write(work.join("stable.txt"), b"unchanged member").unwrap();
        let base = format!("base.{format}");
        succeed(&work, &["a", &base, "stable.txt"]);
        let original = fs::read(work.join(&base)).unwrap();
        fs::write(work.join("rêsumé.txt"), b"new member").unwrap();

        succeed(
            &work,
            &["u", &base, "*.txt", "-u-", "-up0q0r2x0y2z0w2!new files"],
        );
        let delta = format!("new files.{format}");
        let listed = succeed(&work, &["l", "-slt", &delta]);
        assert!(listed.contains("Path = rêsumé.txt"));
        assert!(!listed.contains("Path = stable.txt"));
        assert_eq!(
            succeed(&work, &["x", "-so", &delta, "rêsumé.txt"]),
            "new member"
        );

        succeed(&work, &["u", &base, "stable.txt", "-u!copy.backup", "-u-"]);
        assert_eq!(fs::read(work.join("copy.backup")).unwrap(), original);
        let missing = format!("missing.{format}");
        succeed(
            &work,
            &["a", &missing, "rêsumé.txt", "-u-", "-u!new-archive"],
        );
        assert!(!work.join(&missing).exists());
        succeed(&work, &["t", &format!("new-archive.{format}")]);
        fs::create_dir(work.join("payload")).unwrap();
        fs::write(work.join("payload/file.txt"), b"nested source").unwrap();
        succeed(&work, &["u", &base, "payload", "-u-", "-u!payload/update"]);
        let nested = format!("payload/update.{format}");
        let listed = succeed(&work, &["l", "-slt", &nested]);
        assert!(listed.contains("Path = payload/file.txt"));
        assert!(!listed.contains("Path = payload/.seven-"));

        let occupied = fs::read(work.join(&delta)).unwrap();
        assert_eq!(
            cli(&work, &["u", &base, "*.txt", "-u-", &format!("-u!{delta}")])
                .status
                .code(),
            Some(2)
        );
        assert_eq!(fs::read(work.join(&delta)).unwrap(), occupied);
        for switches in [
            vec!["-u!invalid"],
            vec!["-u-"],
            vec!["-u-", "-ur1!invalid"],
            vec!["-u-", "-u!invalid", "-u!double"],
            vec!["-u-", "-u!invalid", "-ur0"],
            vec!["-ur0", "-u-", "-u!invalid"],
            vec!["-u-", "-u!invalid", "-mx0"],
            vec!["-u-", "-u!invalid", "-v1k"],
        ] {
            let args = [vec!["u", base.as_str(), "*.txt"], switches].concat();
            assert_eq!(cli(&work, &args).status.code(), Some(7));
        }
        assert_eq!(fs::read(work.join(&base)).unwrap(), original);
        assert!(fs::read_dir(&work).unwrap().all(|entry| {
            let name = entry.unwrap().file_name();
            let name = name.to_str().unwrap();
            ["invalid", "double", ".seven-"]
                .into_iter()
                .all(|prefix| !name.starts_with(prefix))
        }));
    }
}

#[test]
fn short_cli_routes_messages_without_mixing_them_with_binary_output() {
    let lab = tempfile::tempdir().unwrap();
    let path = lab.path();
    let payload = [0, 1, 0x80, 0xff, b'\n'];
    fs::write(path.join("payload.bin"), payload).unwrap();
    succeed(path, &["a", "fixture.zip", "payload.bin"]);

    let verified = cli(path, &["t", "fixture.zip", "-bb1", "-bso2", "-bsp1"]);
    assert!(verified.status.success());
    assert!(String::from_utf8_lossy(&verified.stdout).contains("Testing fixture.zip"));
    let diagnostics = String::from_utf8_lossy(&verified.stderr);
    assert!(diagnostics.contains("T payload.bin"));
    assert!(diagnostics.contains("Everything is Ok"));

    let extracted = cli(path, &["x", "fixture.zip", "-so", "-bsp2", "payload.bin"]);
    assert!(extracted.status.success());
    assert_eq!(extracted.stdout, payload);
    assert!(String::from_utf8_lossy(&extracted.stderr).contains("Extracting fixture.zip"));
    let collision = cli(path, &["x", "fixture.zip", "-so", "-bso1"]);
    assert_eq!(collision.status.code(), Some(7));
    assert!(collision.stdout.is_empty());
    let error_collision = cli(path, &["x", "fixture.zip", "-so", "-bse1"]);
    assert_eq!(error_collision.status.code(), Some(7));
    assert!(error_collision.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&error_collision.stderr)
            .contains("share stdout with error messages")
    );

    let quiet = cli(path, &["t", "fixture.zip", "-bsp1", "-bd"]);
    assert!(quiet.status.success());
    assert!(!String::from_utf8_lossy(&quiet.stdout).contains("Testing"));
    assert!(String::from_utf8_lossy(&quiet.stdout).contains("Everything is Ok"));
    for (switch, diagnostic) in [
        ("-bso3", "Choose message stream"),
        ("-bsq1", "select a message channel"),
    ] {
        let result = cli(path, &["t", "fixture.zip", switch]);
        assert_eq!(result.status.code(), Some(7));
        assert!(String::from_utf8_lossy(&result.stderr).contains(diagnostic));
        assert!(result.stdout.is_empty());
    }

    let failed = cli(path, &["t", "absent.zip", "-bse1"]);
    assert_eq!(failed.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&failed.stdout).contains("Error:"));
    assert!(failed.stderr.is_empty());
}

#[test]
fn short_cli_reports_closed_output_without_losing_published_archive_data() {
    let lab = tempfile::tempdir().unwrap();
    let path = lab.path();
    let payload = b"payload for a closed output pipe";
    fs::write(path.join("input.txt"), payload).unwrap();
    succeed(path, &["a", "fixture.zip", "input.txt"]);
    let original = fs::read(path.join("fixture.zip")).unwrap();

    let commands: &[&[&str]] = &[
        &["l", "fixture.zip"],
        &["l", "-slt", "-ba", "fixture.zip"],
        &["x", "fixture.zip", "-oout"],
        &["a", "split", "-tzip", "-v1m", "input.txt"],
        &["h", "-scrc*", "input.txt"],
        &["i"],
        &["b", "1"],
    ];
    for args in commands {
        let result = cli_command(path)
            .args(*args)
            .stdout(closed_pipe())
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(2), "{args:?}");
        assert!(String::from_utf8_lossy(&result.stderr).contains("Error:"));
    }
    assert_eq!(fs::read(path.join("fixture.zip")).unwrap(), original);
    assert_eq!(fs::read(path.join("out/input.txt")).unwrap(), payload);
    let extracted = cli(path, &["x", "split.zip.001", "-so"]);
    assert!(extracted.status.success());
    assert_eq!(extracted.stdout, payload);
}

#[test]
fn short_cli_closed_warning_and_no_match_channels_report_failure() {
    let lab = tempfile::tempdir().unwrap();
    let path = lab.path();
    fs::write(path.join("input.txt"), b"preserve this member").unwrap();
    succeed(path, &["a", "fixture.zip", "input.txt"]);
    let original = fs::read(path.join("fixture.zip")).unwrap();

    let warning = cli_command(path)
        .args(["a", "new.zip", "input.txt", "absent.txt"])
        .stderr(closed_pipe())
        .output()
        .unwrap();
    assert_eq!(warning.status.code(), Some(2));
    assert!(!path.join("new.zip").exists());

    let unmatched = cli_command(path)
        .args(["x", "fixture.zip", "absent.txt", "-oout"])
        .stdout(closed_pipe())
        .output()
        .unwrap();
    assert_eq!(unmatched.status.code(), Some(2));
    assert!(!path.join("out").exists());
    assert_eq!(fs::read(path.join("fixture.zip")).unwrap(), original);
}

#[cfg(windows)]
#[test]
fn short_cli_decodes_windows_code_page_listfiles() {
    let lab = tempfile::tempdir().unwrap();
    let path = lab.path();
    fs::write(path.join("café.txt"), b"legacy listfile").unwrap();
    fs::write(path.join("cp1252.lst"), b"caf\xe9.txt\r\n").unwrap();
    fs::write(path.join("cp437.lst"), b"caf\x82.txt\r\n").unwrap();
    for (archive, listfile, code_page) in [
        ("ansi.zip", "@cp1252.lst", "-scs1252"),
        ("oem.zip", "@cp437.lst", "-scs437"),
    ] {
        succeed(path, &["a", archive, listfile, code_page]);
        assert_eq!(
            succeed(path, &["x", archive, "-so", "café.txt"]),
            "legacy listfile"
        );
    }
    let invalid = cli(path, &["a", "bad.zip", "@cp1252.lst", "-scs99998"]);
    assert_eq!(invalid.status.code(), Some(7));
    assert!(!path.join("bad.zip").exists());
}

#[test]
fn hashes_match_7zip_26_06_for_all_advertised_algorithms() {
    let lab = tempfile::tempdir().unwrap();
    fs::write(lab.path().join("input"), b"New payload\n").unwrap();
    assert_eq!(
        succeed(lab.path(), &["h", "input"]).trim(),
        "2F0A95C2  input"
    );
    let digest = succeed(lab.path(), &["h", "-scrc*", "input"]);
    for value in [
        "2F0A95C2",
        "F227A6A8727B8554",
        "c6a1c61e4a1d85f3619e78a32a0bfddc5623216288ca7fa1b8e966e1ae61603c",
        "81ccff7f3780b5bedbcbfd7659050b2d990e062a",
        "24634f453cba126377dc77e5562c3997091e11740e70c7825ad8d3625b501534",
        "eafea844786c335e114361576fcd8342",
        "1573BC98678928BF",
        "19ac8c40890892c7adee20422f12683d27cb1f64c75b8fb08060b5d9d132bbe0a492f50e0b1cb88d7d5d86d7e6080f53",
        "0f67c6177600dbfad088cc3746e55e41f31c185e489168ab47929b8746defb28f23a7cb20a89d17d074271e50992cbde22168bad064bfbdbbb12eb474cbf423c",
        "451289cdc6b8fbd043d969bbf212020044eb79a096bae454cf6fef0c0cfb8a48",
    ] {
        assert!(
            digest.lines().any(|line| line.starts_with(value)),
            "Missing {value}"
        );
    }
}

#[test]
fn shared_digest_states_match_7zip_across_multiple_read_buffers() {
    let lab = tempfile::tempdir().unwrap();
    let path = lab.path();
    let payload: Vec<u8> = (0..3 * 65_536 + 17u32)
        .map(|n| (n ^ (n >> 3)) as u8)
        .collect();
    fs::write(path.join("multiblock"), payload).unwrap();
    let all = succeed(path, &["h", "-scrc*", "multiblock"]);
    for (method, digest) in [
        (
            "SHA256",
            "1c1585f79126daa3061fec0f00471c7076b12a8c0c99fd7db2d94ada20d652c3",
        ),
        ("MD5", "9023b574d0b7c8d6a52d2725c1f217bd"),
        (
            "SHA384",
            "f1ae6094b433da1e7d619f1e59273f31487b3e464c67f7540911a0aaf75d233e12340fdbdff32a053d45a7fa3f802c1a",
        ),
        (
            "SHA512",
            "47f0ec331024efd7d1e39cf52fca22a5b2113b0b97def56302e908135c9cf23cdfd376cc16247d5a09c3b00a5764dc73f80fbb0570fc7c4fdce2ab33d85c9f66",
        ),
        (
            "SHA3-256",
            "6ec0f06bd20f79658563b5f3c68dbf106e68a3002fb3cf009beb714198c7b310",
        ),
    ] {
        assert!(
            all.lines()
                .any(|line| line == format!("{digest}  {method}  multiblock"))
        );
        let single = succeed(path, &["h", &format!("-scrc{method}"), "multiblock"]);
        assert_eq!(single.trim(), format!("{digest}  multiblock"));
    }
}

#[test]
fn short_cli_creates_numbered_siblings_and_streams_selected_data() {
    let lab = tempfile::tempdir().unwrap();
    let path = lab.path();
    let payload: Vec<u8> = (0..2400_u32).map(|n| (n ^ (n >> 3)) as u8).collect();
    fs::write(path.join("payload.bin"), &payload).unwrap();
    succeed(
        path,
        &["a", "split", "-tzip", "-v1k", "-mx0", "payload.bin"],
    );
    assert!(path.join("split.zip.002").is_file());
    let result = cli(path, &["x", "-so", "split.zip.002", "payload.bin"]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(result.stdout, payload);
    assert_eq!(
        cli(
            path,
            &["a", "split", "-tzip", "-v1k", "-mx0", "payload.bin"]
        )
        .status
        .code(),
        Some(2)
    );
    fs::remove_file(path.join("split.zip.002")).unwrap();
    let failed = cli(path, &["x", "-so", "split.zip.001", "payload.bin"]);
    assert_eq!(failed.status.code(), Some(2));
    assert!(failed.stdout.is_empty());
}

#[test]
fn short_cli_volume_units_preserve_small_archives_and_reject_invalid_suffixes() {
    let lab = tempfile::tempdir().unwrap();
    let path = lab.path();
    let payload = b"small volume fixture";
    fs::write(path.join("input.txt"), payload).unwrap();
    for (archive, size) in [("megabytes.zip", "-v1M"), ("gigabytes.zip", "-v1g")] {
        succeed(path, &["a", archive, size, "input.txt"]);
        let volume = format!("{archive}.001");
        let result = cli(path, &["x", &volume, "-so"]);
        assert!(result.status.success());
        assert_eq!(result.stdout, payload);
        assert!(!path.join(format!("{archive}.002")).exists());
    }
    let invalid = cli(path, &["a", "invalid.zip", "-v1kk", "input.txt"]);
    assert_eq!(invalid.status.code(), Some(7));
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("Choose a volume size"));
    assert!(!path.join("invalid.zip.001").exists());
}

#[test]
fn short_cli_rejects_invalid_source_search_and_incompatible_archive_types() {
    let lab = tempfile::tempdir().unwrap();
    let path = lab.path();
    fs::write(path.join("input.txt"), b"keep original input").unwrap();
    fs::create_dir(path.join("module.sfx")).unwrap();
    let cases: &[(&[&str], &str, &str)] = &[
        (
            &["a", "wildcard.zip", "absent/*.txt"],
            "Read absent",
            "wildcard.zip",
        ),
        (
            &["a", "wrong.zip", "-t7z", "input.txt"],
            "Archive name does not match -t7z",
            "wrong.zip",
        ),
        (
            &["a", "reject.tar", "-up1", "input.txt"],
            "Custom update actions require a ZIP or 7z archive",
            "reject.tar",
        ),
        (
            &["a", "invalid.exe", "-sfxmodule.sfx", "input.txt"],
            "Choose a regular Windows 7-Zip SFX module",
            "invalid.exe",
        ),
    ];
    for (args, diagnostic, destination) in cases {
        let failed = cli(path, args);
        assert_eq!(failed.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&failed.stderr).contains(diagnostic));
        assert!(!path.join(destination).exists());
    }
    assert_eq!(
        fs::read(path.join("input.txt")).unwrap(),
        b"keep original input"
    );
}

#[cfg(unix)]
#[test]
fn short_cli_fails_source_metadata_errors_without_creating_an_empty_archive() {
    let lab = tempfile::tempdir().unwrap();
    let path = lab.path();
    fs::write(path.join("input.txt"), b"regular file, not a directory").unwrap();
    let failed = cli(path, &["a", "bad.zip", "input.txt/child"]);
    assert_eq!(failed.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&failed.stderr).contains("Read input.txt/child"));
    assert!(!path.join("bad.zip").exists());
}

#[test]
fn short_update_preserves_newer_and_unchanged_members_in_each_writable_archive() {
    let lab = tempfile::tempdir().unwrap();
    let path = lab.path();
    fs::create_dir(path.join("sources")).unwrap();
    let input = path.join("sources/data.txt");
    let seconds = 1_735_689_601;
    let write = |payload: &[u8], delta: u64| {
        fs::write(&input, payload).unwrap();
        OpenOptions::new()
            .write(true)
            .open(&input)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(seconds - 5 + delta))
            .unwrap();
    };
    for extension in ["zip", "7z", "wim"] {
        let archive = format!("current.{extension}");
        let output = |member: &str| cli(path, &["x", "-so", &archive, member]).stdout;
        write(b"original", 5);
        succeed(path, &["a", &archive, "sources/data.txt"]);
        let original = fs::read(path.join(&archive)).unwrap();
        for (bytes, delta) in [(b"stale data".as_slice(), 1), (b"same len".as_slice(), 5)] {
            write(bytes, delta);
            succeed(path, &["u", &archive, "sources/data.txt"]);
            assert_eq!(fs::read(path.join(&archive)).unwrap(), original);
            assert_eq!(output("sources/data.txt"), b"original");
        }
        write(b"same time, different size", 5);
        succeed(path, &["u", &archive, "sources/data.txt"]);
        assert_eq!(output("sources/data.txt"), b"same time, different size");
        write(b"newer", 6);
        succeed(path, &["u", &archive, "sources/data.txt"]);
        assert_eq!(output("sources/data.txt"), b"newer");
        fs::write(path.join("added.txt"), b"new member").unwrap();
        succeed(path, &["u", &archive, "sources/data.txt", "added.txt"]);
        assert_eq!(output("added.txt"), b"new member");
        write(b"explicitly replaced", 1);
        succeed(path, &["a", &archive, "sources/data.txt"]);
        assert_eq!(output("sources/data.txt"), b"explicitly replaced");
    }
}

#[test]
fn listfiles_select_and_exclude_unicode_relative_paths() {
    let lab = tempfile::tempdir().unwrap();
    let path = lab.path();
    fs::create_dir_all(path.join("nested/deeper")).unwrap();
    fs::write(path.join("nested/é space.txt"), b"selected").unwrap();
    fs::write(path.join("nested/deeper/日本語.txt"), b"filtered").unwrap();
    fs::write(path.join("@entry"), b"at sign").unwrap();
    let list = "\u{feff}\"nested/é space.txt\"\r\nnested/deeper/日本語.txt\r\n@entry\r\n";
    for (index, charset) in ["-scsUTF-8", "-scsUTF-16LE", "-scsUTF-16BE"]
        .into_iter()
        .enumerate()
    {
        let bytes = match index {
            0 => list.as_bytes().to_vec(),
            1 => list.encode_utf16().flat_map(u16::to_le_bytes).collect(),
            _ => list.encode_utf16().flat_map(u16::to_be_bytes).collect(),
        };
        fs::write(path.join("sources.txt"), bytes).unwrap();
        let archive = format!("list-{index}.zip");
        succeed(path, &["a", &archive, "@sources.txt", charset]);
        let listed = succeed(path, &["l", "-slt", &archive]);
        assert!(listed.contains("Path = nested/é space.txt"), "{listed}");
        assert!(
            listed.contains("Path = nested/deeper/日本語.txt"),
            "{listed}"
        );
        assert!(listed.contains("Path = @entry"), "{listed}");
    }

    fs::write(path.join("include.txt"), b"*.txt\n").unwrap();
    fs::write(path.join("exclude.txt"), "nested/deeper/日本語.txt\n").unwrap();
    let result = cli(
        path,
        &[
            "x",
            "-so",
            "list-0.zip",
            "-ir@include.txt",
            "-x@exclude.txt",
        ],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(result.stdout, b"selected");

    succeed(path, &["a", "recursive.zip", "-r0", "nested/*.txt"]);
    let includes = succeed(path, &["l", "-slt", "recursive.zip"]);
    assert!(
        includes.contains("Path = nested/deeper/日本語.txt"),
        "{includes}"
    );
    succeed(path, &["d", "recursive.zip", "nested/*.txt", "-r"]);
    assert!(!succeed(path, &["l", "recursive.zip"]).contains(".txt"));

    succeed(path, &["a", "escaped.zip", "--", "@entry"]);
    assert!(succeed(path, &["l", "escaped.zip"]).contains("@entry"));
    let bad = cli(path, &["u", "list-0.zip", "@sources.txt", "-scsUTF-16LE"]);
    assert_eq!(bad.status.code(), Some(7));
    assert!(succeed(path, &["l", "list-0.zip"]).contains("é space.txt"));
    fs::write(path.join("empty.txt"), b"\n  \r\n").unwrap();
    for operand in ["@empty.txt", "-i@empty.txt"] {
        let result = cli(path, &["x", "-oempty-output", "list-0.zip", operand]);
        assert_eq!(result.status.code(), Some(7));
        assert!(!path.join("empty-output").exists());
    }
    assert!(succeed(path, &["l", "list-0.zip", "-x@empty.txt"]).contains("é space.txt"));
}

#[test]
fn short_cli_listfile_order_limits_and_hash_switch_precedence() {
    let lab = tempfile::tempdir().unwrap();
    let path = lab.path();
    for name in ["a.txt", "b.txt", "c.txt"] {
        fs::write(path.join(name), b"New payload\n").unwrap();
    }
    fs::write(path.join("paths.lst"), "\u{feff} \"b.txt\"\r\na.txt\n").unwrap();
    assert_eq!(
        succeed(
            path,
            &["h", "c.txt", "@paths.lst", "b.txt", "-scrc*", "-scrc"]
        ),
        "2F0A95C2  c.txt\n2F0A95C2  b.txt\n2F0A95C2  a.txt\n2F0A95C2  b.txt\n"
    );
    assert_eq!(
        succeed(path, &["h", "*.txt", "-scrcCRC32"]),
        "2F0A95C2  a.txt\n2F0A95C2  b.txt\n2F0A95C2  c.txt\n"
    );
    let mut list = vec![b' '; 4 * 1024 * 1024];
    list[..6].copy_from_slice(b"a.txt\n");
    fs::write(path.join("limit.lst"), &list).unwrap();
    assert_eq!(succeed(path, &["h", "@limit.lst"]), "2F0A95C2  a.txt\n");
    list.push(b' ');
    fs::write(path.join("limit.lst"), list).unwrap();
    fs::write(path.join("invalid.lst"), b"a.txt\n\xff").unwrap();
    let mut excessive_paths = b"a.txt\n".repeat(32_769);
    fs::write(path.join("excessive.lst"), &excessive_paths).unwrap();
    excessive_paths.push(0);
    fs::write(path.join("nul.lst"), excessive_paths).unwrap();
    for (args, diagnostic) in [
        (&["h", "@excessive.lst"][..], "Too many command operands"),
        (
            &["l", "unused.zip", "-i@excessive.lst"][..],
            "Choose at most 128 member selectors",
        ),
        (&["h", "@nul.lst"][..], "NUL in listfile"),
        (&["h", "@limit.lst"][..], "Listfile exceeds 4 MiB"),
        (&["h", "@invalid.lst"][..], "Invalid UTF-8 listfile"),
        (
            &["h", "@invalid.lst", "-scrcBAD"][..],
            "Unknown hash method",
        ),
    ] {
        let result = cli(path, args);
        assert_eq!(result.status.code(), Some(7));
        assert!(result.stdout.is_empty());
        assert!(String::from_utf8_lossy(&result.stderr).contains(diagnostic));
    }
}

#[test]
fn short_cli_streams_stdin_into_a_named_member() {
    let lab = tempfile::tempdir().unwrap();
    let path = lab.path();
    let payload = b"stdin data\x00\x01\xff\n";
    let result = cli_with_input(path, &["a", "pipe.zip", "-sinested/data.txt"], payload);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let extracted = cli(path, &["x", "pipe.zip", "-so", "nested/data.txt"]);
    assert!(extracted.status.success());
    assert_eq!(extracted.stdout, payload);
    let default_name = cli_with_input(path, &["a", "日本語.zip", "-si"], payload);
    assert!(default_name.status.success());
    let extracted = cli(path, &["x", "日本語.zip", "-so", "日本語"]);
    assert!(extracted.status.success());
    assert_eq!(extracted.stdout, payload);
    let failed = cli(path, &["a", "outside.zip", "-si../escape"]);
    assert!(!failed.status.success());
    assert!(!path.join("outside.zip").exists());
}

#[cfg(unix)]
#[test]
fn short_cli_rejects_non_unicode_default_stdin_member_name() {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};
    let lab = tempfile::tempdir().unwrap();
    let path = lab.path();
    let archive = OsString::from_vec(b"non-unicode-\xff.zip".to_vec());
    let result = cli_command(path)
        .arg("a")
        .arg(&archive)
        .arg("-si")
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&result.stderr).contains("Choose a Unicode name"));
    assert!(!path.join(archive).exists());
}

#[test]
fn explicit_overwrite_modes_merge_nested_files_like_7zip() {
    let lab = tempfile::tempdir().unwrap();
    let path = lab.path();
    fs::create_dir(path.join("tree")).unwrap();
    fs::write(path.join("tree/file.txt"), b"incoming").unwrap();
    fs::write(path.join("tree/fresh.txt"), b"new").unwrap();
    succeed(path, &["a", "edit.zip", "tree"]);

    for (mode, original, alternate) in [
        ("a", b"incoming".as_slice(), None),
        ("s", b"old".as_slice(), None),
        ("u", b"old".as_slice(), Some(b"incoming".as_slice())),
        ("t", b"incoming".as_slice(), Some(b"old".as_slice())),
    ] {
        let destination = path.join(mode).join("tree");
        fs::create_dir_all(&destination).unwrap();
        fs::write(destination.join("file.txt"), b"old").unwrap();
        fs::write(destination.join("file_1.txt"), b"occupied suffix").unwrap();
        succeed(
            path,
            &["x", "edit.zip", &format!("-ao{mode}"), &format!("-o{mode}")],
        );
        assert_eq!(fs::read(destination.join("file.txt")).unwrap(), original);
        assert_eq!(
            fs::read(destination.join("file_1.txt")).unwrap(),
            b"occupied suffix"
        );
        assert_eq!(
            fs::read(destination.join("file_2.txt")).ok().as_deref(),
            alternate
        );
        assert_eq!(fs::read(destination.join("fresh.txt")).unwrap(), b"new");
    }
}

#[test]
fn replacement_refuses_to_move_the_input_archive_or_an_existing_directory() {
    let lab = tempfile::tempdir().unwrap();
    let path = lab.path();
    fs::create_dir(path.join("source")).unwrap();
    fs::write(path.join("source/input.zip"), b"unexpected target").unwrap();
    fs::write(path.join("source/new.txt"), b"additional member").unwrap();
    succeed(
        path,
        &["a", "input.zip", "./source/input.zip", "./source/new.txt"],
    );
    let original = fs::read(path.join("input.zip")).unwrap();
    let result = cli(path, &["x", "-aoa", "input.zip"]);
    assert!(!result.status.success());
    assert_eq!(fs::read(path.join("input.zip")).unwrap(), original);
    assert!(!path.join("new.txt").exists());

    fs::create_dir_all(path.join("out/input.zip")).unwrap();
    fs::write(path.join("out/input.zip/kept.txt"), b"keep the directory").unwrap();
    let result = cli(path, &["x", "-aoa", "input.zip", "-oout"]);
    assert!(!result.status.success());
    assert_eq!(
        fs::read(path.join("out/input.zip/kept.txt")).unwrap(),
        b"keep the directory"
    );
    assert!(!path.join("out/new.txt").exists());
}

#[test]
fn short_cli_reports_formats_and_runs_a_bounded_benchmark() {
    let lab = tempfile::tempdir().unwrap();
    let path = lab.path();
    let formats = succeed(path, &["i"]);
    assert!(formats.contains("Formats with write support:"));
    assert!(formats.contains("SquashFS"));
    assert!(formats.contains("SHA3-256"));
    let benchmark = succeed(path, &["b", "1"]);
    assert!(benchmark.contains("LZMA2 benchmark"));
    assert!(benchmark.lines().last().unwrap().starts_with('1'));
    for count in ["0", "101", "invalid"] {
        let result = cli(path, &["b", count]);
        assert_eq!(result.status.code(), Some(2), "{count}");
    }
}

#[test]
fn short_cli_benchmark_reports_disconnected_output_consumer() {
    use std::io::{BufRead, BufReader};
    let lab = tempfile::tempdir().unwrap();
    let mut child = cli_command(lab.path())
        .args(["b", "100"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let mut header = String::new();
    reader.read_line(&mut header).unwrap();
    assert!(header.contains("LZMA2 benchmark"));
    drop(reader);
    let result = child.wait_with_output().unwrap();
    assert_eq!(result.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&result.stderr).contains("Error:"));
}

#[test]
fn short_cli_selected_tests_and_literal_recursion_preserve_member_scope() {
    let lab = tempfile::tempdir().unwrap();
    let path = lab.path();
    fs::create_dir_all(path.join("tree/nested")).unwrap();
    fs::write(path.join("tree/read.txt"), b"top").unwrap();
    fs::write(path.join("tree/nested/read.txt"), b"nested").unwrap();
    fs::write(path.join("tree/nested/omit.txt"), b"excluded").unwrap();
    succeed(path, &["a", "archive.zip", "-spd", "tree"]);
    let tested = succeed(path, &["t", "archive.zip", "-ir0!*.txt", "-xr0!omit.*"]);
    assert!(tested.contains("Entries: 2"), "{tested}");
    let selected = succeed(path, &["x", "archive.zip", "-so", "-ir-!tree/read.txt"]);
    assert_eq!(selected, "top");
    assert_eq!(
        cli(path, &["t", "archive.zip", "-ir1!*.txt"]).status.code(),
        Some(7)
    );
}

#[test]
fn short_cli_creates_and_verifies_header_encrypted_7z() {
    let lab = tempfile::tempdir().unwrap();
    let path = lab.path();
    fs::write(path.join("secret.txt"), b"fixture payload").unwrap();
    succeed(
        path,
        &["a", "protected.7z", "-pfixture", "-mhe=on", "secret.txt"],
    );
    assert!(succeed(path, &["l", "protected.7z", "-pfixture"]).contains("secret.txt"));
    assert_eq!(
        succeed(path, &["x", "protected.7z", "-pfixture", "-so"]),
        "fixture payload"
    );
    let denied = cli(path, &["x", "protected.7z", "-pwrong", "-odenied"]);
    assert_eq!(denied.status.code(), Some(2));
    assert!(!path.join("denied").exists());
}

#[test]
fn short_cli_password_stdin_protects_archive_names_and_rejects_double_sources() {
    let lab = tempfile::tempdir().unwrap();
    let path = lab.path();
    let payload = b"private archive payload";
    let password = "fixture-秘密\r\n".as_bytes();
    fs::write(path.join("secret.txt"), payload).unwrap();
    let created = cli_with_input(
        path,
        &[
            "a",
            "private.7z",
            "--password-stdin",
            "-mhe=on",
            "secret.txt",
        ],
        password,
    );
    assert!(
        created.status.success(),
        "{}",
        String::from_utf8_lossy(&created.stderr)
    );
    let protected = cli(path, &["l", "private.7z"]);
    assert!(!String::from_utf8_lossy(&protected.stdout).contains("secret.txt"));
    let opened = cli_with_input(
        path,
        &["x", "private.7z", "--password-stdin", "-so"],
        password,
    );
    assert!(opened.status.success());
    assert_eq!(opened.stdout, payload);
    let conflict = cli(
        path,
        &["x", "private.7z", "--password-stdin", "-pfixture", "-so"],
    );
    assert_eq!(conflict.status.code(), Some(7));
    assert!(conflict.stdout.is_empty());
    assert!(String::from_utf8_lossy(&conflict.stderr).contains("Choose one password source"));
}

#[test]
fn wim_metadata_switches_preserve_mode_and_last_value() {
    let lab = tempfile::tempdir().unwrap();
    let root = lab.path();
    fs::write(root.join("input.txt"), b"payload").unwrap();
    succeed(
        root,
        &[
            "a",
            "archive.zip",
            "input.txt",
            "-snh+",
            "-snh-",
            "-snl",
            "-snl-",
            "-sns+",
            "-sns-",
            "-sni",
            "-sni-",
        ],
    );
    assert_eq!(
        succeed(
            root,
            &[
                "x",
                "archive.zip",
                "-so",
                "-sns+",
                "-sns-",
                "-snl",
                "-snl-",
                "-sni+",
                "-sni-"
            ]
        ),
        "payload"
    );
    for switch in ["-snh", "-sns++", "-sns=off", "-mis=ON", "--wim-unix-data+"] {
        assert_eq!(
            cli(root, &["x", "archive.zip", switch]).status.code(),
            Some(7)
        );
    }
    assert_eq!(
        cli(root, &["a", "other.zip", "input.txt", "-sns++"])
            .status
            .code(),
        Some(7)
    );
    assert!(!root.join("other.zip").exists());
}

#[test]
fn wim_image_number_aliases_apply_in_argument_order() {
    let lab = tempfile::tempdir().unwrap();
    let root = lab.path();
    fs::write(
        root.join("multi.wim"),
        include_bytes!("fixtures/wim/two-images.wim"),
    )
    .unwrap();
    let numbered = succeed(root, &["l", "-ba", "-mim=1", "-mis+", "multi.wim"]);
    let plain = succeed(root, &["l", "-ba", "-mim=1", "-mis-", "multi.wim"]);
    assert!(numbered.contains("1/same.txt"));
    assert!(plain.contains("  same.txt") && !plain.contains("1/same.txt"));
    for (first, second, expected) in [
        ("-mis=off", "-mis=on", &numbered),
        ("-mis=on", "-mis=off", &plain),
    ] {
        assert_eq!(
            succeed(root, &["l", "-ba", "-mim=1", first, second, "multi.wim"]),
            *expected
        );
    }
}
