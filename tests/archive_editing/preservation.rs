use std::{
    fs,
    io::{Read, Write},
    num::NonZeroUsize,
    path::Path,
};

use cratezip::{ArchiveEdit, Selection, UpdatePolicy};

fn assert_rejected(archive: &Path, message: &str, edit: impl FnOnce() -> anyhow::Result<()>) {
    let original = fs::read(archive).unwrap();
    let error = edit().unwrap_err();
    assert!(format!("{error:#}").contains(message), "{error:#}");
    assert_eq!(fs::read(archive).unwrap(), original);
}

#[test]
fn invalid_directory_edits_preserve_zip_and_sevenzip_archives() {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("folder");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("member"), b"contents").unwrap();
    let empty = Selection::default();

    let error = cratezip::edit_archive(&folder, ArchiveEdit::Add(&[])).unwrap_err();
    assert!(format!("{error:#}").contains("Choose a regular archive file"));

    for extension in ["zip", "7z"] {
        let archive = temp.path().join(format!("archive.{extension}"));
        cratezip::create(std::slice::from_ref(&folder), &archive).unwrap();
        for (edit, message) in [
            (
                ArchiveEdit::Delete {
                    member: "folder",
                    recursive: false,
                },
                "Deleting a directory requires --recursive",
            ),
            (
                ArchiveEdit::DeleteSelected(&empty),
                "Choose at least one member to delete",
            ),
            (
                ArchiveEdit::Rename {
                    from: "folder",
                    to: "folder/nested",
                },
                "Choose a different member destination",
            ),
        ] {
            assert_rejected(&archive, message, || cratezip::edit_archive(&archive, edit));
        }
    }
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 3);
}

#[test]
fn protected_archives_remain_read_only_for_editing() {
    use cratezip::CreateEncryption;
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("member");
    fs::write(&source, b"contents").unwrap();
    for (extension, message) in [
        ("zip", "Protected ZIP archives are read-only for editing"),
        ("7z", "Protected 7z archives are read-only for editing"),
    ] {
        let archive = temp.path().join(format!("protected.{extension}"));
        cratezip::create_with_encryption(
            std::slice::from_ref(&source),
            &archive,
            CreateEncryption::Password {
                password: b"edit fixture credential",
                hide_names: extension == "7z",
            },
        )
        .unwrap();
        assert_rejected(&archive, message, || {
            cratezip::edit_archive(&archive, ArchiveEdit::Add(&[]))
        });
    }
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 3);
}

#[test]
fn editing_archives_with_links_preserves_the_original() {
    use sevenz_rust2::{ArchiveEntry, ArchiveWriter};
    let temp = tempfile::tempdir().unwrap();
    let zip = temp.path().join("links.zip");
    let seven = temp.path().join("links.7z");
    let mut writer = zip::ZipWriter::new(fs::File::create(&zip).unwrap());
    writer
        .add_symlink("link", "member", zip::write::SimpleFileOptions::default())
        .unwrap();
    writer.finish().unwrap();
    let mut writer = ArchiveWriter::create(&seven).unwrap();
    let mut link = ArchiveEntry::new_file("link");
    link.has_windows_attributes = true;
    link.windows_attributes = (0o120777 << 16) | 0x8000;
    writer
        .push_archive_entry(link, Some(b"member".as_slice()))
        .unwrap();
    writer.finish().unwrap();

    for (archive, format) in [(&zip, "ZIP"), (&seven, "7z")] {
        assert_rejected(
            archive,
            &format!("Cannot edit a {format} containing links or special files"),
            || {
                cratezip::edit_archive(
                    archive,
                    ArchiveEdit::Delete {
                        member: "link",
                        recursive: false,
                    },
                )
            },
        );
    }
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 2);
}

#[test]
fn zip_rename_preserves_plain_member_data_and_supported_metadata() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("archive.zip");
    let mut writer = zip::ZipWriter::new(fs::File::create(&path).unwrap());
    writer.set_comment("archive comment").unwrap();
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    writer.start_file("folder/plain", options).unwrap();
    writer.write_all(b"plain contents").unwrap();
    let options = options
        .into_full_options()
        .with_file_comment("member comment")
        .with_extended_timestamp(Some(1_600_000_000), None, None)
        .unwrap();
    writer.start_file("folder/timed", options).unwrap();
    writer.write_all(b"timed contents").unwrap();
    writer.finish().unwrap();

    cratezip::edit_archive(
        &path,
        ArchiveEdit::Rename {
            from: "folder",
            to: "renamed",
        },
    )
    .unwrap();
    let mut archive = zip::ZipArchive::new(fs::File::open(&path).unwrap()).unwrap();
    assert_eq!(archive.comment(), b"archive comment");
    assert_eq!(archive.len(), 2);
    for (name, expected) in [
        ("renamed/plain", "plain contents"),
        ("renamed/timed", "timed contents"),
    ] {
        let mut member = archive.by_name(name).unwrap();
        let mut contents = String::new();
        member.read_to_string(&mut contents).unwrap();
        assert_eq!(contents, expected);
        assert_eq!(member.compression(), zip::CompressionMethod::Stored);
    }
    let timed = archive.by_name("renamed/timed").unwrap();
    assert_eq!(timed.comment(), "member comment");
    let timestamp = 1_600_000_000u32.to_le_bytes();
    assert_eq!(
        timed.extra_data().unwrap(),
        [&[0x55, 0x54, 5, 0, 1], timestamp.as_slice()].concat()
    );
}

#[test]
fn alternate_zip_updates_reject_unpreservable_metadata_and_prefixes() {
    use cratezip::UpdateRequest;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("archive.zip");
    let output = temp.path().join("alternate.zip");
    let update = || {
        UpdateRequest {
            sources: &[],
            scope: &Selection::default(),
            policy: UpdatePolicy::new(true),
        }
        .write_archive(&path, &output)
        .map(drop)
    };
    let mut writer = zip::ZipWriter::new(fs::File::create(&path).unwrap());
    let mut options = zip::write::FullFileOptions::default();
    options
        .add_extra_field(0xfefe, b"vendor metadata", false)
        .unwrap();
    writer.start_file("member", options).unwrap();
    writer.write_all(b"contents").unwrap();
    writer.finish().unwrap();
    let original = fs::read(&path).unwrap();
    assert_rejected(
        &path,
        "Preserve ZIP metadata for member: Cannot preserve ZIP extra field 0xfefe",
        update,
    );
    assert!(!output.exists());

    let prefixed = [b"Archive prefix\n".as_slice(), &original].concat();
    fs::write(&path, &prefixed).unwrap();
    assert_rejected(&path, "Cannot edit a ZIP with a leading stub", update);
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
}

#[test]
fn invalid_format_specific_edits_preserve_existing_archives() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("member");
    fs::write(&source, b"contents").unwrap();
    let zip = temp.path().join("archive.zip");
    let wim = temp.path().join("archive.wim");
    cratezip::create(std::slice::from_ref(&source), &zip).unwrap();
    cratezip::create(&[source], &wim).unwrap();
    let image = NonZeroUsize::new(2).unwrap();
    for (path, edit, message) in [
        (
            &zip,
            ArchiveEdit::DeleteWimImage(image),
            "Image selection requires a WIM archive",
        ),
        (
            &wim,
            ArchiveEdit::DeleteWimImage(image),
            "Choose an existing WIM image number",
        ),
        (
            &wim,
            ArchiveEdit::ApplyUpdate {
                sources: &[],
                scope: &Selection::default(),
                policy: UpdatePolicy::new(true),
            },
            "Custom update actions require a ZIP or 7z archive",
        ),
    ] {
        assert_rejected(path, message, || cratezip::edit_archive(path, edit));
    }
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 3);
}
