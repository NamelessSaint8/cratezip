#[path = "support/cpio.rs"]
mod cpio;
#[path = "support/phase3.rs"]
mod support;

use std::{fs, io::Write, path::Path};
use support::*;
use zip::{DateTime, ZipWriter, write::SimpleFileOptions};

fn make_zip(path: &Path, members: &[(&str, &[u8])]) {
    let mut writer = ZipWriter::new(fs::File::create(path).unwrap());
    let options = SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored)
        .last_modified_time(DateTime::from_date_and_time(2024, 6, 5, 1, 2, 4).unwrap())
        .system(zip::System::Unix)
        .unix_permissions(0o640);
    for (member, data) in members {
        writer.start_file(member, options).unwrap();
        writer.write_all(data).unwrap();
    }
    writer.finish().unwrap();
}

#[test]
fn extraction_rejects_inapplicable_options_before_publication() {
    use cratezip::{ArchiveReadOptions, ExtractionControl, ExtractionRequest, Selection};

    let temp = tempfile::tempdir().unwrap();
    let archive = temp.path().join("input.zip");
    let output = temp.path().join("output");
    make_zip(&archive, &[("data.txt", b"archive payload")]);
    let selection = Selection::default();
    let control = ExtractionControl::default();
    for (options, flat, diagnostic) in [
        (
            ArchiveReadOptions {
                apple_volume: Some(1),
                ..Default::default()
            },
            false,
            "Volume selection is only available for Apple disk images",
        ),
        (
            ArchiveReadOptions {
                wim_links: true,
                ..Default::default()
            },
            false,
            "These metadata and image options require a WIM archive",
        ),
        (
            ArchiveReadOptions {
                wim_links: true,
                ..Default::default()
            },
            true,
            "WIM links and ACLs require extraction with archive paths",
        ),
    ] {
        let error = ExtractionRequest::new(options, &selection, flat, &control)
            .extract(&archive, Some(&output))
            .unwrap_err();
        assert_eq!(error.to_string(), diagnostic);
        assert!(!output.exists());
    }
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
}

#[test]
fn extraction_reports_invalid_source_and_missing_destination_parent() {
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("missing/output");
    let error = cratezip::extract(temp.path(), &output).unwrap_err();
    assert!(error.to_string().ends_with("is not a regular file"));

    let archive = temp.path().join("input.zip");
    make_zip(&archive, &[("data.txt", b"archive payload")]);
    let error = cratezip::extract(&archive, &output).unwrap_err();
    assert!(error.to_string().starts_with("Prepare extraction in "));
    assert!(!output.parent().unwrap().exists());
}

#[test]
fn extraction_rejects_conflicting_staged_members() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let archive = root.join("input.zip");
    let output = root.join("output");
    let payload = b"payload".as_slice();
    for (members, diagnostic) in [
        (
            [("first", payload), (".", payload)],
            "Unsafe archive path: \".\"",
        ),
        (
            [("item", payload), ("./item", payload)],
            "Duplicate archive entry: ./item",
        ),
        (
            [("folder/item", payload), ("folder", payload)],
            "Create folder",
        ),
    ] {
        make_zip(&archive, &members);
        let error = cratezip::extract(&archive, &output).unwrap_err();
        assert_eq!(error.to_string(), diagnostic);
        assert!(!output.exists());
        no_staging(root);
    }
}

#[test]
fn selecting_a_skipped_link_reports_no_extractable_members() {
    use cratezip::{ArchiveMemberNotFound, ArchiveReadOptions, Selection};

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let archive = root.join("initramfs.img");
    let output = root.join("output");
    let mut bytes = Vec::new();
    let format = cpio::Newc {
        crc: false,
        inode: 1,
    };
    format.append(&mut bytes, cpio::Member::new(0o100644, "file", b"payload"));
    format.append(&mut bytes, cpio::Member::new(0o120777, "alias", b"file"));
    format.append(&mut bytes, cpio::Member::new(0, "TRAILER!!!", b""));
    fs::write(&archive, bytes).unwrap();

    for (member, missing) in [("alias", false), ("absent", true)] {
        let mut selection = Selection::default();
        selection.add("--member", member).unwrap();
        let error = cratezip::extract_selected(
            &archive,
            Some(&output),
            ArchiveReadOptions::default(),
            &selection,
            false,
        )
        .unwrap_err();
        assert_eq!(error.to_string(), "No extractable archive members match");
        assert_eq!(error.is::<ArchiveMemberNotFound>(), missing);
        assert!(!output.exists());
        no_staging(root);
    }
}

#[test]
fn phase3_selected_zip_manifest() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    make_zip(
        &root.join("input.zip"),
        &[("one/visible.txt", b"visible"), ("two/other.txt", b"other")],
    );
    let report = cli(root, &["manifest", "--member", "one", "input.zip"], None);
    pass(&report, "selected manifest");
    let report = String::from_utf8(report.stdout).unwrap();
    assert_eq!(report.lines().count(), 1);
    assert!(report.contains(&format!("file\t7\t{}\t", digest(b"visible"))));
    assert!(report.contains("zip-local:2024-06-05"));
    assert!(report.contains("\t640\tone/visible.txt"));
    pass(
        &cli(
            root,
            &["extract", "--member", "one", "input.zip", "selected"],
            None,
        ),
        "selected extract",
    );
    assert_eq!(
        fs::read(root.join("selected/one/visible.txt")).unwrap(),
        b"visible"
    );
    assert!(!root.join("selected/two").exists());
    pass(
        &cli(root, &["extract", "input.zip", "all"], None),
        "ordinary extract",
    );
    assert_eq!(fs::read(root.join("all/two/other.txt")).unwrap(), b"other");
}

#[test]
fn modern_commands_handle_stdout() {
    use std::process::{Command, Stdio};

    let temp = tempfile::tempdir().unwrap();
    let help = cli(temp.path(), &["--help"], None);
    pass(&help, "help output");
    assert!(has_text(&help, "CrateZip"));
    let version = cli(temp.path(), &["--version"], None);
    pass(&version, "version output");
    assert_eq!(
        String::from_utf8(version.stdout).unwrap().trim(),
        concat!("CrateZip ", env!("CARGO_PKG_VERSION"))
    );
    #[cfg(not(feature = "desktop"))]
    {
        let default = cli(temp.path(), &[], None);
        pass(&default, "headless default output");
        assert_eq!(default.stdout, help.stdout);
    }
    let names: Vec<_> = (0..2048)
        .map(|index| format!("folder/member-{index:04}-with-a-long-name.txt"))
        .collect();
    let members: Vec<_> = names
        .iter()
        .map(|name| (name.as_str(), b"payload".as_slice()))
        .collect();
    make_zip(&temp.path().join("input.zip"), &members);
    let bin = std::env::var_os("CRATEZIP_PHASE3_CLI")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_cratezip").into());
    for action in ["list", "manifest"] {
        let mut child = Command::new(&bin)
            .current_dir(temp.path())
            .args([action, "input.zip"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        drop(child.stdout.take());
        let output = child.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(1), "{action}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.starts_with("Error: "), "{action}: {stderr}");
        assert!(!stderr.contains("panicked"), "{action}: {stderr}");
    }
}

#[test]
fn manifest_hashes_empty_files_and_unknown_stream_lengths() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir(root.join("tree")).unwrap();
    fs::write(root.join("tree/empty"), b"").unwrap();
    fs::write(root.join("data"), b"stream content").unwrap();
    pass(&cli(root, &["create", "tree.zip", "tree"], None), "ZIP");
    pass(&cli(root, &["create", "data.gz", "data"], None), "GZIP");
    let zip = cli(root, &["manifest", "tree.zip"], None);
    pass(&zip, "ZIP manifest");
    assert!(has_text(&zip, "directory\t0\t-\t"));
    assert!(has_text(&zip, &format!("file\t0\t{}\t", digest(b""))));
    let info = cratezip::inspect(&root.join("data.gz")).unwrap();
    assert_eq!(info.entries.len(), 1);
    assert_eq!(info.entries[0].size, 14);
    let gzip = cli(root, &["manifest", "data.gz"], None);
    pass(&gzip, "GZIP manifest");
    assert!(has_text(
        &gzip,
        &format!("file\t14\t{}\t", digest(b"stream content"))
    ));
}

#[test]
fn wim_manifest_hashes_empty_members_and_xml() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let empty = root.join("empty.txt");
    let contents = root.join("contents.txt");
    fs::write(&empty, b"").unwrap();
    fs::write(&contents, b"member contents").unwrap();
    let archive = root.join("manifest.wim");
    cratezip::create(&[empty, contents], &archive).unwrap();
    let options = cratezip::ArchiveReadOptions {
        wim: Some(cratezip::WimImageOptions {
            number: None,
            show_number: true,
        }),
        wim_xml: true,
        ..Default::default()
    };
    let rows = cratezip::manifest(&archive, options, &cratezip::Selection::default()).unwrap();
    let empty = rows.iter().find(|row| row.name == "1/empty.txt").unwrap();
    assert_eq!(empty.size, 0);
    assert_eq!(empty.sha256, Some(digest(b"")));
    let contents = rows
        .iter()
        .find(|row| row.name == "1/contents.txt")
        .unwrap();
    assert_eq!(contents.size, 15);
    assert_eq!(contents.sha256, Some(digest(b"member contents")));
    let xml = rows.iter().find(|row| row.name == "[1].xml").unwrap();
    assert!(xml.size > 0 && xml.sha256.is_some());
}

#[test]
fn phase3_selection_and_collision_acceptance() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let long = format!("{}/résumé.txt", vec!["long-segment".repeat(5); 5].join("/"));
    make_zip(
        &root.join("input.zip"),
        &[
            ("one/Report.txt", b"one"),
            ("two/report.txt", b"two"),
            ("two/excluded.txt", b"excluded file"),
            (&long, b"long unicode"),
        ],
    );
    verify_filtered_and_flat(root, &long);
    verify_selection_collisions(root);
    verify_corrupt_selection(root);
    verify_encrypted_selection(root);
    verify_rar_and_tar_selection(root);
    println!("case_id=MGR-P3-SELECTION status=pass");
    println!("case_id=MGR-P3-COLLISION status=pass");
}

fn verify_filtered_and_flat(root: &Path, long: &str) {
    pass(
        &cli(
            root,
            &[
                "extract",
                "--include",
                "**/*.txt",
                "--exclude",
                "one/**",
                "--exclude",
                "**/excluded.txt",
                "input.zip",
                "matches",
            ],
            None,
        ),
        "include and exclude",
    );
    assert_eq!(
        fs::read(root.join("matches").join(long)).unwrap(),
        b"long unicode"
    );
    assert_eq!(
        fs::read(root.join("matches/two/report.txt")).unwrap(),
        b"two"
    );
    assert!(!root.join("matches/one").exists());
    assert!(!root.join("matches/two/excluded.txt").exists());
    pass(
        &cli(
            root,
            &["extract", "--member", long, "--flat", "input.zip", "flat"],
            None,
        ),
        "flat extract",
    );
    assert_eq!(
        fs::read(root.join("flat/résumé.txt")).unwrap(),
        b"long unicode"
    );
}

fn verify_selection_collisions(root: &Path) {
    let conflict = cli(root, &["extract", "--flat", "input.zip", "conflict"], None);
    assert!(!conflict.status.success());
    assert!(has_text(&conflict, "filename collision"));
    assert!(!root.join("conflict").exists());

    make_zip(
        &root.join("duplicate.zip"),
        &[("one/same", b"one"), ("two/same", b"two")],
    );
    assert!(
        !cli(
            root,
            &["extract", "--flat", "duplicate.zip", "conflict"],
            None
        )
        .status
        .success()
    );
    let none = cli(
        root,
        &["extract", "--member", "not-present", "input.zip", "empty"],
        None,
    );
    assert!(!none.status.success());
    assert!(!root.join("empty").exists());
    fs::write(root.join("flat/sentinel"), b"keep").unwrap();
    assert!(
        !cli(root, &["extract", "--flat", "input.zip", "flat"], None)
            .status
            .success()
    );
    assert_eq!(fs::read(root.join("flat/sentinel")).unwrap(), b"keep");
    fs::create_dir(root.join("input")).unwrap();
    pass(
        &cli(
            root,
            &["extract-here", "--member", "one", "input.zip"],
            None,
        ),
        "numbered sibling",
    );
    assert_eq!(
        fs::read(root.join("input 2/one/Report.txt")).unwrap(),
        b"one"
    );
}

fn verify_corrupt_selection(root: &Path) {
    let corrupted = root.join("broken.zip");
    make_zip(
        &corrupted,
        &[
            ("selected", b"valid"),
            ("unselected", b"unique checksum fixture content"),
        ],
    );
    let mut bytes = fs::read(&corrupted).unwrap();
    let offset = bytes
        .windows(b"unique checksum fixture content".len())
        .position(|window| window == b"unique checksum fixture content")
        .unwrap();
    bytes[offset] ^= 1;
    fs::write(&corrupted, bytes).unwrap();
    assert!(
        !cli(
            root,
            &["extract", "--member", "selected", "broken.zip", "reject"],
            None
        )
        .status
        .success()
    );
    assert!(!root.join("reject").exists());
    let manifest = cli(
        root,
        &["manifest", "--member", "selected", "broken.zip"],
        None,
    );
    assert!(!manifest.status.success());
    assert!(manifest.stdout.is_empty());
    no_staging(root);
}

fn verify_encrypted_selection(root: &Path) {
    for name in ["visible.txt", "hidden.txt"] {
        fs::write(root.join(name), name.as_bytes()).unwrap();
    }
    let password = "phase3 selection fixture";
    pass(
        &cli(
            root,
            &[
                "create",
                "--password-stdin",
                "--encrypt-names",
                "protected.7z",
                "visible.txt",
                "hidden.txt",
            ],
            Some(password),
        ),
        "encrypted fixture",
    );
    let archive = root.join("protected.7z");
    let mut selection = cratezip::Selection::default();
    selection.add("--member", "missing.txt").unwrap();
    let error = cratezip::inspect_selected(&archive, Default::default(), &selection)
        .err()
        .expect("Encrypted names must require a password");
    assert!(format!("{error:#}").contains("archive password is required"));
    let options = cratezip::ArchiveReadOptions {
        password: Some(password.as_bytes()),
        ..Default::default()
    };
    let error = cratezip::inspect_selected(&archive, options, &selection)
        .err()
        .expect("Authenticated listing must reject a missing member");
    assert!(format!("{error:#}").contains("No archive members match"));
    pass(
        &cli(
            root,
            &[
                "extract",
                "--password-stdin",
                "--member",
                "visible.txt",
                "protected.7z",
                "one-seven",
            ],
            Some(password),
        ),
        "encrypted selection",
    );
    assert_eq!(
        fs::read(root.join("one-seven/visible.txt")).unwrap(),
        b"visible.txt"
    );
    assert!(!root.join("one-seven/hidden.txt").exists());
}

fn verify_rar_and_tar_selection(root: &Path) {
    fs::write(
        root.join("solid.rar"),
        include_bytes!("fixtures/rar/solid.rar"),
    )
    .unwrap();
    let rpt = cli(
        root,
        &["manifest", "--member", "two.txt", "solid.rar"],
        None,
    );
    pass(&rpt, "solid RAR manifest");
    let expected = digest(&b"CrateZip synthetic archive data\n".repeat(110));
    assert!(has_text(&rpt, &expected));
    pass(
        &cli(
            root,
            &["extract", "--member", "two.txt", "solid.rar", "one-rar"],
            None,
        ),
        "solid RAR selection",
    );
    assert_eq!(file_hash(&root.join("one-rar/two.txt")), expected);
    assert!(!root.join("one-rar/one.txt").exists());

    pass(
        &cli(root, &["create", "portable.tar.gz", "visible.txt"], None),
        "TAR timestamp fixture",
    );
    let info = cratezip::inspect(&root.join("portable.tar.gz")).unwrap();
    assert_eq!(info.entries.len(), 1);
    assert!(matches!(
        info.entries[0].metadata.mtime,
        Some(cratezip::MemberTime::Unix(0))
    ));
    assert_eq!(info.entries[0].metadata.mode, Some(0o644));
    let report = cli(root, &["manifest", "portable.tar.gz"], None);
    pass(&report, "TAR manifest");
    assert!(has_text(&report, "\tunix:0\t644\tvisible.txt"));
}
