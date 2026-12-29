#[path = "support/phase3.rs"]
mod support;

#[path = "archive_editing/preservation.rs"]
mod preservation;

use std::{fs, io::Write, path::Path};
use support::*;

#[test]
fn update_without_disk_sources_creates_only_the_requested_output() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().join("absent.zip");
    let output = temp.path().join("empty.zip");
    let mut policy = cratezip::UpdatePolicy::new(false);
    policy.apply("p1").unwrap();
    for invalid in ["", "p"] {
        let error = policy.apply(invalid).unwrap_err();
        assert_eq!(error.to_string(), "Expected update state/action pairs");
    }
    assert!(policy.apply("p2").is_err());
    assert!(policy.apply("x9").is_err());
    let scope = cratezip::Selection::default();
    assert_eq!(
        cratezip::UpdateRequest {
            sources: &[],
            scope: &scope,
            policy
        }
        .write_archive(&base, &output)
        .unwrap(),
        output
    );
    let legacy = temp.path().join("legacy.zip");
    assert_eq!(
        cratezip::write_update_archive(&base, &legacy, &[], &scope, policy).unwrap(),
        legacy
    );
    assert_eq!(cratezip::test(&legacy).unwrap(), 0);
    // Omitting disk-only sources still creates a valid empty alternate archive.
    let input = temp.path().join("ignored");
    fs::write(&input, b"omit").unwrap();
    let omitted = temp.path().join("omitted.zip");
    policy.apply("r0").unwrap();
    cratezip::UpdateRequest {
        sources: &[input],
        scope: &scope,
        policy,
    }
    .write_archive(&base, &omitted)
    .unwrap();
    assert_eq!(cratezip::test(&omitted).unwrap(), 0);
    assert!(!base.exists());
    assert_eq!(cratezip::test(&output).unwrap(), 0);
}

#[test]
fn alternate_update_cannot_omit_an_existing_unscanned_source() {
    let temp = tempfile::tempdir().unwrap();
    let archive = temp.path().join("base.zip");
    // Cargo runs integration tests in the package root, where this source exists.
    let source = Path::new("Cargo.toml").to_owned();
    cratezip::create(&[source], &archive).unwrap();
    let original = fs::read(&archive).unwrap();
    let output = temp.path().join("alternate.zip");
    let mut policy = cratezip::UpdatePolicy::new(true);
    policy.apply("q0").unwrap();
    let error = cratezip::UpdateRequest {
        sources: &[],
        scope: &cratezip::Selection::default(),
        policy,
    }
    .write_archive(&archive, &output)
    .unwrap_err();
    assert!(format!("{error:#}").contains("Update did not scan an existing source"));
    assert_eq!(fs::read(&archive).unwrap(), original);
    assert!(!output.exists());
}

#[test]
fn unchanged_updates_preserve_the_exact_archive_bytes() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("member");
    fs::write(&source, b"unchanged").unwrap();
    let scope = cratezip::Selection::default();
    let policy = cratezip::UpdatePolicy::new(true);
    for extension in ["zip", "7z"] {
        let archive = temp.path().join(format!("base.{extension}"));
        cratezip::create(std::slice::from_ref(&source), &archive).unwrap();
        let original = fs::read(&archive).unwrap();
        cratezip::edit_archive(
            &archive,
            cratezip::ArchiveEdit::ApplyUpdate {
                sources: &[],
                scope: &scope,
                policy,
            },
        )
        .unwrap();
        let output = temp.path().join(format!("alternate.{extension}"));
        cratezip::UpdateRequest {
            sources: &[],
            scope: &scope,
            policy,
        }
        .write_archive(&archive, &output)
        .unwrap();
        assert_eq!(fs::read(&archive).unwrap(), original);
        assert_eq!(fs::read(&output).unwrap(), original);
    }
}

#[test]
fn removing_a_conflict_from_an_invalid_layout_still_rejects_the_original() {
    use cratezip::{ArchiveEdit, Selection, UpdatePolicy};
    let temp = tempfile::tempdir().unwrap();
    let archive = temp.path().join("invalid.zip");
    let mut writer = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
    for name in ["member", "MEMBER"] {
        writer
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(b"member bytes").unwrap();
    }
    writer.finish().unwrap();
    let original = fs::read(&archive).unwrap();
    let mut selection = Selection::default();
    selection.add("--member", "member").unwrap();
    let scope = Selection::default();
    for edit in [
        ArchiveEdit::Delete {
            member: "member",
            recursive: false,
        },
        ArchiveEdit::DeleteSelected(&selection),
        ArchiveEdit::ApplyUpdate {
            sources: &[],
            scope: &scope,
            policy: UpdatePolicy::new(true),
        },
    ] {
        let error = cratezip::edit_archive(&archive, edit).unwrap_err();
        assert!(
            format!("{error:#}").contains("Archive member collision"),
            "{error:#}"
        );
        assert_eq!(fs::read(&archive).unwrap(), original);
    }
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
}

#[test]
fn update_plans_reject_type_and_name_collisions_without_publication() {
    let temp = tempfile::tempdir().unwrap();
    for extension in ["zip", "7z", "wim"] {
        let root = temp.path().join(extension);
        fs::create_dir(&root).unwrap();
        let source = root.join("member.txt");
        fs::write(&source, b"original bytes").unwrap();
        let archive = root.join(format!("archive.{extension}"));
        cratezip::create(std::slice::from_ref(&source), &archive).unwrap();
        let original = fs::read(&archive).unwrap();
        reject_update(
            &archive,
            &[source.clone(), source.clone()],
            &original,
            "Multiple sources have the same name",
        );
        fs::remove_file(&source).unwrap();
        fs::create_dir(&source).unwrap();
        reject_update(
            &archive,
            std::slice::from_ref(&source),
            &original,
            "Archive member type changed",
        );
        fs::remove_dir(&source).unwrap();
        let uppercase = root.join("MEMBER.TXT");
        fs::write(&uppercase, b"collision").unwrap();
        reject_update(
            &archive,
            &[uppercase],
            &original,
            "Archive member collision",
        );
    }
}

fn reject_update(
    archive: &Path,
    sources: &[std::path::PathBuf],
    original: &[u8],
    diagnostic: &str,
) {
    use cratezip::{ArchiveEdit, Selection, UpdatePolicy};
    let scope = Selection::default();
    let mut operations = vec![
        ArchiveEdit::AddOrReplace(sources),
        ArchiveEdit::AddNewer(sources),
    ];
    if archive.extension().unwrap() != "wim" {
        operations.push(ArchiveEdit::ApplyUpdate {
            sources,
            scope: &scope,
            policy: UpdatePolicy::new(true),
        });
    }
    for edit in operations {
        let error = cratezip::edit_archive(archive, edit).unwrap_err();
        assert!(format!("{error:#}").contains(diagnostic), "{error:#}");
        assert_eq!(fs::read(archive).unwrap(), original);
    }
}

#[cfg(unix)]
#[test]
fn editing_a_source_folder_excludes_its_temporary_archive() {
    let temp = tempfile::tempdir().unwrap();
    for extension in ["zip", "7z", "wim"] {
        let folder = temp.path().join(extension);
        fs::create_dir(&folder).unwrap();
        let input = folder.join("member.txt");
        fs::write(&input, b"original").unwrap();
        let archive = folder.join(format!("archive.{extension}"));
        cratezip::create(std::slice::from_ref(&input), &archive).unwrap();
        let original = fs::read(&archive).unwrap();
        cratezip::edit_archive(&archive, cratezip::ArchiveEdit::Add(&[folder])).unwrap();
        let out = temp.path().join(format!("{extension}-out"));
        cratezip::extract(&archive, &out).unwrap();
        assert_eq!(
            fs::read(out.join(extension).join("member.txt")).unwrap(),
            b"original"
        );
        assert_eq!(
            fs::read(out.join(extension).join(format!("archive.{extension}"))).unwrap(),
            original
        );
        assert_eq!(fs::read_dir(out.join(extension)).unwrap().count(), 2);
    }
}

#[test]
fn sevenzip_edit_retains_members_with_trailing_directory_slashes() {
    use cratezip::ArchiveEdit;
    use sevenz_rust2::{ArchiveEntry, ArchiveWriter};
    let temp = tempfile::tempdir().unwrap();
    let archive = temp.path().join("directories.7z");
    let mut writer = ArchiveWriter::create(&archive).unwrap();
    writer
        .push_archive_entry(ArchiveEntry::new_directory("folder/"), None::<&[u8]>)
        .unwrap();
    writer
        .push_archive_entry(
            ArchiveEntry::new_file("folder/member"),
            Some(b"contents".as_slice()),
        )
        .unwrap();
    writer.finish().unwrap();
    cratezip::edit_archive(
        &archive,
        ArchiveEdit::Rename {
            from: "folder/",
            to: "renamed/",
        },
    )
    .unwrap();
    let output = temp.path().join("out");
    cratezip::extract(&archive, &output).unwrap();
    assert_eq!(
        fs::read(output.join("renamed/member")).unwrap(),
        b"contents"
    );
    assert!(!output.join("folder").exists());
}

#[test]
fn edit_rejects_a_zip_name_without_an_archive_signature() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("invalid.zip");
    let contents = b"not an archive";
    fs::write(&path, contents).unwrap();
    let error = cratezip::edit_archive(&path, cratezip::ArchiveEdit::Add(&[])).unwrap_err();
    assert!(format!("{error:#}").contains("Editing requires a single-file ZIP, 7z or WIM archive"));
    assert_eq!(fs::read(&path).unwrap(), contents);
}

fn verify(root: &Path, tool: &Path, archive: &str, out: &str) {
    pass(&cli(root, &["test", archive], None), "edit integrity");
    let extracted = cli(root, &["extract", archive, out], None);
    assert!(
        extracted.status.success(),
        "{archive} extraction: {}",
        String::from_utf8_lossy(&extracted.stderr)
    );
    pass(
        &run(tool, root, &["t", archive], None),
        "independent edited archive test",
    );
}

#[test]
#[ignore = "requires 7-Zip 26.06"]
fn phase3_zip_update_transaction() {
    let tool = reference_tool();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let zip = fs::File::create(root.join("source.zip")).unwrap();
    let mut writer = zip::ZipWriter::new(zip);
    let options = zip::write::SimpleFileOptions::default()
        .system(zip::System::Unix)
        .unix_permissions(0o640)
        .last_modified_time(zip::DateTime::from_date_and_time(2020, 1, 2, 3, 4, 6).unwrap());
    writer.start_file("unchanged", options).unwrap();
    writer.write_all(b"retained content").unwrap();
    writer.start_file("change", options).unwrap();
    writer.write_all(b"original").unwrap();
    writer.start_file("from/first", options).unwrap();
    writer.start_file("destination/second", options).unwrap();
    writer.finish().unwrap();
    let original_hash = file_hash(&root.join("source.zip"));
    let rename = cli(root, &["rename", "source.zip", "from", "Destination"], None);
    assert!(!rename.status.success());
    assert!(String::from_utf8_lossy(&rename.stderr).contains("member collision"));
    assert_eq!(file_hash(&root.join("source.zip")), original_hash);
    let manifest = || {
        cli(
            root,
            &["manifest", "--member", "unchanged", "source.zip"],
            None,
        )
        .stdout
    };
    let before = manifest();
    fs::write(root.join("new"), b"edited").unwrap();
    pass(
        &cli(root, &["update", "source.zip", "change", "new"], None),
        "ZIP edit",
    );
    verify(root, &tool, "source.zip", "out");
    assert_eq!(fs::read(root.join("out/change")).unwrap(), b"edited");
    assert_eq!(manifest(), before);
    let mut edited =
        zip::ZipArchive::new(fs::File::open(root.join("source.zip")).unwrap()).unwrap();
    assert_eq!(
        edited
            .by_name("unchanged")
            .unwrap()
            .unix_mode()
            .map(|mode| mode & 0o777),
        Some(0o640),
        "retained ZIP members keep their Unix permissions"
    );

    verify_reference_zip_extra_field(root, &tool);
}

fn verify_reference_zip_extra_field(root: &Path, tool: &Path) {
    // 7-Zip writes an NTFS mtime extra field in ordinary ZIPs.
    fs::write(root.join("known.txt"), b"reference payload").unwrap();
    pass(
        &run(tool, root, &["a", "reference.zip", "known.txt"], None),
        "reference ZIP",
    );
    let read_extra = || {
        let mut zip =
            zip::ZipArchive::new(fs::File::open(root.join("reference.zip")).unwrap()).unwrap();
        zip.by_name("known.txt")
            .unwrap()
            .extra_data()
            .unwrap()
            .to_vec()
    };
    let before = read_extra();
    assert!(before.starts_with(&[0x0a, 0x00]));
    pass(
        &cli(root, &["add", "reference.zip", "new"], None),
        "edit reference ZIP",
    );
    assert_eq!(read_extra(), before);
    verify(root, tool, "reference.zip", "reference-out");
}

#[test]
#[ignore = "requires 7-Zip 26.06"]
fn phase3_editing_acceptance() {
    let tool = reference_tool();
    identity();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(root.join("keep"), b"keep").unwrap();
    fs::write(root.join("alter"), b"old contents").unwrap();
    fs::write(root.join("new"), b"replacement").unwrap();
    fs::create_dir(root.join("folder")).unwrap();
    fs::write(root.join("folder/child"), b"child").unwrap();
    for format in [cratezip::Format::Zip, cratezip::Format::SevenZip] {
        verify_mutable_archive(root, &tool, format);
    }

    pass(
        &cli(
            root,
            &["create", "--password-stdin", "protected.zip", "keep"],
            Some("edit fixture credential"),
        ),
        "protected fixture",
    );
    fs::write(root.join("large"), payload(4096)).unwrap();
    pass(
        &cli(
            root,
            &["create-split", "parts", "split.zip", "1024", "large"],
            None,
        ),
        "split fixture",
    );
    for archive in ["protected.zip", "parts/split.zip.001"] {
        let before = file_hash(&root.join(archive));
        assert!(!cli(root, &["add", archive, "new"], None).status.success());
        assert_eq!(file_hash(&root.join(archive)), before);
    }
    assert!(!fs::read_dir(root).unwrap().any(|e| {
        e.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".seven-edit-")
    }));
}

fn verify_mutable_archive(root: &Path, tool: &Path, format: cratezip::Format) {
    let ext = format.extension();
    let id = ext.to_ascii_uppercase();
    let archive = format!("mutable.{ext}");
    let archive_path = root.join(&archive);
    pass(
        &cli(root, &["create", &archive, "keep", "alter"], None),
        "make original",
    );
    let untouched = || cli(root, &["manifest", "--member", "keep", &archive], None).stdout;
    let before = untouched();
    for (operation, tail, reason) in [
        ("add", vec!["folder"], "ADD"),
        ("update", vec!["alter", "new"], "UPDATE"),
        ("rename", vec!["folder", "renamed"], "RENAME"),
        ("delete", vec!["alter"], "DELETE"),
    ] {
        let mut args = vec![operation, archive.as_str()];
        args.extend(tail);
        let result = cli(root, &args, None);
        if !result.status.success() {
            panic!(
                "{id} {operation}: {}",
                String::from_utf8_lossy(&result.stderr)
            );
        }
        let out = format!("{id}-{reason}-out");
        verify(root, tool, &archive, &out);
        assert_eq!(untouched(), before);
        let out_dir = root.join(&out);
        match operation {
            "add" => assert_eq!(fs::read(out_dir.join("folder/child")).unwrap(), b"child"),
            "update" => assert_eq!(fs::read(out_dir.join("alter")).unwrap(), b"replacement"),
            "rename" => assert_eq!(fs::read(out_dir.join("renamed/child")).unwrap(), b"child"),
            "delete" => assert!(!out_dir.join("alter").exists()),
            _ => unreachable!(),
        }
        println!(
            "case_id=EDIT-P3-{id}-{reason} status=pass archive_sha256={}",
            file_hash(&archive_path)
        );
    }
    verify_rejected_edits(root, &archive);
}

fn verify_rejected_edits(root: &Path, archive: &str) {
    let archive_path = root.join(archive);
    let before = file_hash(&archive_path);
    for (verb, tail) in [
        ("add", vec!["keep"]),
        ("rename", vec!["renamed", "keep"]),
        ("delete", vec!["renamed"]),
    ] {
        let mut args = vec![verb, archive];
        args.extend(tail);
        assert!(!cli(root, &args, None).status.success(), "{verb} collision");
        assert_eq!(file_hash(&archive_path), before);
    }
    pass(
        &cli(root, &["delete", "--recursive", archive, "renamed"], None),
        "recursive deletion",
    );
    let listing = cli(root, &["list", archive], None);
    pass(&listing, "remaining archive");
    assert!(!has_text(&listing, "renamed"));
}
