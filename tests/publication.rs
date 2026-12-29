use cratezip::{
    ArchiveReadOptions, ExtractionControl, ExtractionRequest, OverwriteMode, Selection,
};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

fn zip_fixture(path: &Path, entries: &[(&str, &[u8])]) {
    let mut writer = zip::ZipWriter::new(fs::File::create(path).unwrap());
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, bytes) in entries {
        if name.ends_with('/') {
            writer.add_directory(*name, options).unwrap();
        } else {
            writer.start_file(*name, options).unwrap();
            writer.write_all(bytes).unwrap();
        }
    }
    writer.finish().unwrap();
}

struct Fixture {
    _temp: tempfile::TempDir,
    archive: PathBuf,
    output: PathBuf,
}

impl Fixture {
    fn new(entries: &[(&str, &[u8])]) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let archive = temp.path().join("archive.zip");
        zip_fixture(&archive, entries);
        let output = temp.path().join("out");
        fs::create_dir(&output).unwrap();
        Self {
            _temp: temp,
            archive,
            output,
        }
    }

    fn merge(&self, mode: OverwriteMode) -> anyhow::Result<cratezip::ExtractionReport> {
        ExtractionRequest::new(
            ArchiveReadOptions::default(),
            &Selection::default(),
            false,
            &ExtractionControl::default(),
        )
        .overwriting(&self.archive, &self.output, mode)
    }

    fn file(&self, name: &str, data: &[u8]) {
        fs::write(self.output.join(name), data).unwrap();
    }

    fn assert_file(&self, name: &str, data: &[u8]) {
        assert_eq!(fs::read(self.output.join(name)).unwrap(), data);
    }

    fn assert_no_staging(&self) {
        let names: Vec<_> = fs::read_dir(&self.output)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            !names
                .iter()
                .any(|name| name.starts_with(".cratezip-overwrite-")
                    || name.starts_with(".seven-extract-")),
            "{names:?}"
        );
    }
}

#[cfg(unix)]
#[test]
fn rename_incoming_rejects_an_overlong_generated_name_without_publication() {
    let name = "n".repeat(255);
    let fixture = Fixture::new(&[(&name, b"incoming")]);
    fixture.file(&name, b"original");
    assert!(fixture.merge(OverwriteMode::RenameIncoming).is_err());
    fixture.assert_file(&name, b"original");
    fixture.assert_no_staging();
}

#[test]
fn merge_skip_counts_a_complete_conflicting_subtree() {
    // The implicit parent is staged, but only explicit archive members count.
    for explicit_directory in [false, true] {
        let mut entries: Vec<(&str, &[u8])> =
            vec![("folder/nested.txt", b"incoming"), ("free.txt", b"free")];
        if explicit_directory {
            entries.insert(0, ("folder/", b""));
        }
        let fixture = Fixture::new(&entries);
        fixture.file("folder", b"existing file");
        let report = fixture.merge(OverwriteMode::Skip).unwrap();
        assert_eq!(report.entries, 1);
        fixture.assert_file("folder", b"existing file");
        fixture.assert_file("free.txt", b"free");
        fixture.assert_no_staging();
    }
}

#[test]
fn renaming_does_not_overwrite_existing_or_incoming_numbered_names() {
    let fixture = Fixture::new(&[
        ("report.txt", b"new"),
        ("report_1.txt", b"other"),
        ("plain", b"new plain"),
    ]);
    fixture.file("report.txt", b"old");
    fixture.file("report_2.txt", b"occupied");
    fixture.file("plain", b"old plain");
    let report = fixture.merge(OverwriteMode::RenameIncoming).unwrap();
    assert_eq!(report.entries, 3);
    for (name, bytes) in [
        ("report.txt", b"old".as_slice()),
        ("report_1.txt", b"other"),
        ("report_2.txt", b"occupied"),
        ("report_3.txt", b"new"),
        ("plain", b"old plain"),
        ("plain_1", b"new plain"),
    ] {
        fixture.assert_file(name, bytes);
    }
    fixture.assert_no_staging();
}

#[test]
fn rename_incoming_respects_filesystem_case_aliases() {
    let fixture = Fixture::new(&[("report.txt", b"new"), ("REPORT_1.TXT", b"independent")]);
    fixture.file("report.txt", b"old");
    let renamed = if fixture.output.join("REPORT.TXT").exists() {
        "report_2.txt"
    } else {
        "report_1.txt"
    };

    assert_eq!(
        fixture
            .merge(OverwriteMode::RenameIncoming)
            .unwrap()
            .entries,
        2
    );
    fixture.assert_file("report.txt", b"old");
    fixture.assert_file("REPORT_1.TXT", b"independent");
    fixture.assert_file(renamed, b"new");
    assert_eq!(fs::read_dir(&fixture.output).unwrap().count(), 3);
}

#[test]
fn replacing_merges_directories_but_never_replaces_a_directory_with_a_file() {
    let fixture = Fixture::new(&[
        ("folder/incoming.txt", b"new"),
        ("folder/existing.txt", b"replacement"),
    ]);
    fs::create_dir(fixture.output.join("folder")).unwrap();
    fixture.file("folder/existing.txt", b"old");
    fixture.file("folder/keep.txt", b"keep");
    assert_eq!(fixture.merge(OverwriteMode::Replace).unwrap().entries, 2);
    fixture.assert_file("folder/incoming.txt", b"new");
    fixture.assert_file("folder/existing.txt", b"replacement");
    fixture.assert_file("folder/keep.txt", b"keep");
    fixture.assert_no_staging();

    let conflict = Fixture::new(&[("before.txt", b"new"), ("target", b"incoming file")]);
    conflict.file("before.txt", b"old");
    fs::create_dir(conflict.output.join("target")).unwrap();
    conflict.file("target/precious", b"old directory");
    let err = conflict.merge(OverwriteMode::Replace).unwrap_err();
    assert!(format!("{err:#}").contains("Cannot replace a directory"));
    conflict.assert_file("before.txt", b"old");
    conflict.assert_file("target/precious", b"old directory");
    assert_eq!(
        conflict
            .merge(OverwriteMode::RenameExisting)
            .unwrap()
            .entries,
        2
    );
    conflict.assert_file("before.txt", b"new");
    conflict.assert_file("before_1.txt", b"old");
    conflict.assert_file("target", b"incoming file");
    conflict.assert_file("target_1/precious", b"old directory");
    conflict.assert_no_staging();
}

#[test]
fn archive_panel_publishes_folder_contents_only_and_preflights_all_collisions() {
    let fixture = Fixture::new(&[("folder/a.txt", b"a"), ("folder/b.txt", b"b")]);
    fixture.file("b.txt", b"old");
    let transfer = || {
        ExtractionRequest::new(
            ArchiveReadOptions::default(),
            &Selection::default(),
            false,
            &ExtractionControl::default(),
        )
        .into_directory(&fixture.archive, &fixture.output, Some("folder"))
    };
    assert!(transfer().is_err());
    fixture.assert_file("b.txt", b"old");
    assert!(!fixture.output.join("a.txt").exists());
    fs::remove_file(fixture.output.join("b.txt")).unwrap();
    transfer().unwrap();
    fixture.assert_file("a.txt", b"a");
    fixture.assert_file("b.txt", b"b");
    assert!(!fixture.output.join("folder").exists());
    fixture.assert_no_staging();
}

#[test]
fn publication_refuses_invalid_destinations_and_wim_link_options() {
    let fixture = Fixture::new(&[("file", b"file")]);
    fixture.file("ordinary-file", b"file");
    for (destination, options) in [
        (
            fixture.output.join("ordinary-file"),
            ArchiveReadOptions::default(),
        ),
        (
            fixture.output.clone(),
            ArchiveReadOptions {
                wim_links: true,
                ..Default::default()
            },
        ),
    ] {
        assert!(
            ExtractionRequest::new(
                options,
                &Selection::default(),
                false,
                &ExtractionControl::default(),
            )
            .into_directory(&fixture.archive, &destination, None)
            .is_err()
        );
        assert!(
            ExtractionRequest::new(
                options,
                &Selection::default(),
                false,
                &ExtractionControl::default(),
            )
            .overwriting(&fixture.archive, &destination, OverwriteMode::Replace)
            .is_err()
        );
    }
    fixture.assert_no_staging();
}

#[test]
fn extraction_rejects_destination_metadata_errors_before_staging() {
    let fixture = Fixture::new(&[("file", b"payload")]);
    let destination = fixture.output.join("invalid\0name");
    let error = cratezip::extract(&fixture.archive, &destination).unwrap_err();
    assert_eq!(
        error.downcast_ref::<std::io::Error>().unwrap().kind(),
        std::io::ErrorKind::InvalidInput,
    );
    assert!(fixture.output.read_dir().unwrap().next().is_none());
}

#[test]
fn sevenzip_extracts_stored_pipe_payload_but_refuses_empty_fifo() {
    use sevenz_rust2::{ArchiveEntry, ArchiveWriter};
    let root = tempfile::tempdir().unwrap();
    let archive = root.path().join("pipe.7z");
    let mut writer = ArchiveWriter::create(&archive).unwrap();
    for (name, payload) in [("stdin", b"piped payload".as_slice()), ("fifo", &[])] {
        let mut entry = ArchiveEntry::new_file(name);
        entry.has_windows_attributes = true;
        entry.windows_attributes = (0o010600 << 16) | 0x8000;
        writer.push_archive_entry(entry, Some(payload)).unwrap();
    }
    writer.finish().unwrap();
    let output = root.path().join("out");
    let error = cratezip::extract(&archive, &output).unwrap_err();
    assert!(format!("{error:#}").contains("Cannot extract links or special files: fifo"));
    assert!(!output.exists());
    let mut selection = Selection::default();
    selection.add("--member", "stdin").unwrap();
    let (_, report) = ExtractionRequest::new(
        ArchiveReadOptions::default(),
        &selection,
        false,
        &ExtractionControl::default(),
    )
    .extract(&archive, Some(&output))
    .unwrap();
    assert_eq!(report.entries, 1);
    assert_eq!(report.skipped_special, 0);
    assert_eq!(fs::read(output.join("stdin")).unwrap(), b"piped payload");
    assert!(!output.join("fifo").exists());
}

#[test]
fn cancellation_prevents_merge_publication() {
    use std::sync::{Arc, atomic::AtomicBool};
    let fixture = Fixture::new(&[("file", b"new")]);
    fixture.file("file", b"old");
    let control = ExtractionControl::with_interrupt(Arc::new(AtomicBool::new(true)));
    assert!(
        ExtractionRequest::new(
            ArchiveReadOptions::default(),
            &Selection::default(),
            false,
            &control
        )
        .into_directory(&fixture.archive, &fixture.output, None)
        .is_err()
    );
    assert!(
        ExtractionRequest::new(
            ArchiveReadOptions::default(),
            &Selection::default(),
            false,
            &control
        )
        .overwriting(&fixture.archive, &fixture.output, OverwriteMode::Replace)
        .is_err()
    );
    fixture.assert_file("file", b"old");
    fixture.assert_no_staging();
}

#[test]
fn concurrent_extract_here_publishes_each_complete_result() {
    let fixture = Fixture::new(&[("file", b"payload")]);
    let start = std::sync::Barrier::new(4);
    let results = std::thread::scope(|scope| {
        let calls: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    start.wait();
                    cratezip::extract_here(&fixture.archive).unwrap()
                })
            })
            .collect();
        calls
            .into_iter()
            .map(|call| call.join().unwrap())
            .collect::<Vec<_>>()
    });
    let root = fixture._temp.path();
    for (destination, count) in results {
        assert_eq!(count, 1);
        assert_eq!(fs::read(destination.join("file")).unwrap(), b"payload");
    }
    for folder in ["archive", "archive 2", "archive 3", "archive 4"] {
        assert!(root.join(folder).is_dir());
    }
    assert_eq!(fs::read_dir(root).unwrap().count(), 6);
}

#[test]
fn overwrite_refuses_to_move_an_input_archive_or_a_sibling_volume() {
    let root = tempfile::tempdir().unwrap();
    let archive = root.path().join("archive.zip");
    zip_fixture(
        &archive,
        &[
            ("archive.zip", b"not an archive"),
            ("split.zip.002", b"not a volume"),
        ],
    );
    let original = fs::read(&archive).unwrap();
    let split = original.len() / 2;
    let first = root.path().join("split.zip.001");
    let second = root.path().join("split.zip.002");
    fs::write(&first, &original[..split]).unwrap();
    fs::write(&second, &original[split..]).unwrap();
    for (input, selected) in [(&archive, "archive.zip"), (&first, "split.zip.002")] {
        let mut selection = Selection::default();
        selection.add("--member", selected).unwrap();
        let error = ExtractionRequest::new(
            ArchiveReadOptions::default(),
            &selection,
            false,
            &ExtractionControl::default(),
        )
        .overwriting(input, root.path(), OverwriteMode::RenameExisting)
        .unwrap_err();
        assert!(format!("{error:#}").contains("Extraction would move an input archive"));
    }
    assert_eq!(fs::read(archive).unwrap(), original);
    assert_eq!(fs::read(first).unwrap(), &original[..split]);
    assert_eq!(fs::read(second).unwrap(), &original[split..]);
}

#[test]
fn v1_selected_extraction_wrappers_preserve_payloads() {
    let fixture = Fixture::new(&[("file", b"payload")]);
    let first = fixture._temp.path().join("first");
    let second = fixture._temp.path().join("second");
    let options = ArchiveReadOptions::default();
    let selection = Selection::default();
    cratezip::extract_selected(&fixture.archive, Some(&first), options, &selection, false).unwrap();
    cratezip::extract_selected_controlled(
        &fixture.archive,
        Some(&second),
        options,
        &selection,
        false,
        &ExtractionControl::default(),
    )
    .unwrap();
    for destination in [first, second] {
        assert_eq!(fs::read(destination.join("file")).unwrap(), b"payload");
    }
}

#[test]
fn v1_directory_and_overwrite_wrappers_keep_their_publication_contract() {
    let fixture = Fixture::new(&[("file", b"payload")]);
    let options = ArchiveReadOptions::default();
    let selection = Selection::default();
    cratezip::extract_into_directory(
        &fixture.archive,
        &fixture.output,
        options,
        &selection,
        false,
        None,
    )
    .unwrap();
    fixture.assert_file("file", b"payload");
    fs::remove_file(fixture.output.join("file")).unwrap();
    cratezip::extract_into_directory_controlled(
        &fixture.archive,
        &fixture.output,
        options,
        &selection,
        false,
        None,
        &ExtractionControl::default(),
    )
    .unwrap();
    fixture.assert_file("file", b"payload");
    fixture.file("file", b"old");
    cratezip::extract_overwriting(
        &fixture.archive,
        &fixture.output,
        options,
        &selection,
        false,
        OverwriteMode::Replace,
    )
    .unwrap();
    fixture.assert_file("file", b"payload");
    fixture.file("file", b"old");
    cratezip::extract_overwriting_controlled(
        &fixture.archive,
        &fixture.output,
        options,
        &selection,
        false,
        OverwriteMode::Replace,
        &ExtractionControl::default(),
    )
    .unwrap();
    fixture.assert_file("file", b"payload");
    fixture.assert_no_staging();
}

#[cfg(unix)]
#[test]
fn overwrite_never_follows_or_replaces_a_symbolic_link() {
    let fixture = Fixture::new(&[("link", b"incoming")]);
    let outside = fixture._temp.path().join("outside");
    fs::write(&outside, b"keep").unwrap();
    std::os::unix::fs::symlink(&outside, fixture.output.join("link")).unwrap();
    for mode in [OverwriteMode::Replace, OverwriteMode::RenameExisting] {
        let error = fixture.merge(mode).unwrap_err();
        assert!(format!("{error:#}").contains("Cannot replace a link or special file"));
    }
    fixture.merge(OverwriteMode::RenameIncoming).unwrap();
    assert_eq!(fs::read(&outside).unwrap(), b"keep");
    assert!(
        fixture
            .output
            .join("link")
            .symlink_metadata()
            .unwrap()
            .file_type()
            .is_symlink()
    );
    fixture.assert_file("link_1", b"incoming");
    fixture.assert_no_staging();
}
