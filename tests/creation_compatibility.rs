use cratezip::{
    ArchiveWriteOptions, CreateEncryption, CreationOptions, WimCaptureOptions, WimImageOptions,
    create_from_reader, create_numbered, create_numbered_beside, create_numbered_with_options,
    create_with_options, create_with_relative_paths, extract, inspect, test,
};
use std::{fs, io, path::Path};

#[test]
fn typed_and_legacy_reader_creation_preserve_member_bytes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let payload = b"streamed archive member";
    let typed = root.join("typed.zip");
    let legacy = root.join("legacy.zip");
    let options = CreationOptions::new(CreateEncryption::None, Default::default());
    assert_eq!(
        options
            .from_reader("folder//./nested\\data.txt", payload.as_slice(), &typed)
            .unwrap(),
        1
    );
    assert_eq!(
        create_from_reader(
            "folder/nested/data.txt",
            payload.as_slice(),
            &legacy,
            CreateEncryption::None,
            Default::default()
        )
        .unwrap(),
        1
    );
    for archive in [typed, legacy] {
        assert_eq!(test(&archive).unwrap(), 1);
        let out = archive.with_extension("out");
        assert_eq!(extract(&archive, &out).unwrap(), 1);
        assert_eq!(
            fs::read(out.join("folder/nested/data.txt")).unwrap(),
            payload
        );
    }
}

#[test]
fn creation_rejects_unsupported_options_before_publication() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("payload.txt");
    fs::write(&source, b"archive payload").unwrap();
    let input = std::slice::from_ref(&source);
    let other_platform_capture = WimCaptureOptions {
        streams: cfg!(not(windows)),
        unix_data: cfg!(windows),
        ..Default::default()
    };
    let platform_diagnostic = if cfg!(windows) {
        "Unix metadata capture is available on Unix"
    } else {
        "NTFS stream and ACL capture requires Windows"
    };
    for (extension, options, diagnostic) in [
        (
            "zip",
            ArchiveWriteOptions {
                wim_capture: WimCaptureOptions {
                    hard_links: true,
                    ..Default::default()
                },
                ..Default::default()
            },
            "These metadata switches require a WIM archive",
        ),
        (
            "zip",
            ArchiveWriteOptions {
                wim: Some(WimImageOptions::default()),
                ..Default::default()
            },
            "Image selection requires a WIM archive",
        ),
        (
            "wim",
            ArchiveWriteOptions {
                level: Some(1),
                ..Default::default()
            },
            "Compression level 1 is unsupported",
        ),
        (
            "zip",
            ArchiveWriteOptions {
                solid: Some(true),
                ..Default::default()
            },
            "Solid mode is available only for 7z",
        ),
        (
            "wim",
            ArchiveWriteOptions {
                wim_capture: other_platform_capture,
                ..Default::default()
            },
            platform_diagnostic,
        ),
    ] {
        let archive = temp.path().join(format!("out.{extension}"));
        let error =
            create_with_options(input, &archive, CreateEncryption::None, options).unwrap_err();
        assert!(error.to_string().contains(diagnostic), "{error:#}");
        assert!(!archive.exists());
    }
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
}

#[test]
fn creation_rejects_incompatible_password_settings_before_publication() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let source = root.join("payload.txt");
    let folder = root.join("empty");
    fs::write(&source, b"payload").unwrap();
    fs::create_dir(&folder).unwrap();
    let password = CreateEncryption::from_password(Some(b"fixture"), false);
    let defaults = ArchiveWriteOptions::default();
    for (name, input, encryption, options, diagnostic) in [
        (
            "empty-password.zip",
            &source,
            CreateEncryption::from_password(Some(b""), false),
            defaults,
            "Enter a nonempty password of at most 4096 bytes",
        ),
        (
            "unsupported.tar",
            &source,
            password,
            defaults,
            "Native password encryption is available only for ZIP and 7z",
        ),
        (
            "solid.7z",
            &source,
            password,
            ArchiveWriteOptions {
                solid: Some(true),
                ..defaults
            },
            "Solid creation with password protection is unsupported",
        ),
        (
            "directory.7z",
            &folder,
            password,
            defaults,
            "There is no file data to encrypt",
        ),
    ] {
        let archive = root.join(name);
        let error = create_with_options(std::slice::from_ref(input), &archive, encryption, options)
            .unwrap_err();
        assert!(error.to_string().starts_with(diagnostic), "{error:#}");
        assert!(!archive.exists());
    }
    assert_eq!(fs::read_dir(root).unwrap().count(), 2);
}

#[test]
fn creation_rejects_overlapping_and_unreadable_source_paths() {
    let temp = tempfile::tempdir_in(".").unwrap();
    let relative = Path::new(temp.path().file_name().unwrap());
    let folder = relative.join("source");
    let member = folder.join("member.txt");
    let archive = temp.path().join("output.zip");
    fs::create_dir(&folder).unwrap();
    fs::write(&member, b"payload").unwrap();
    let error = create_with_relative_paths(
        &[folder, member],
        &archive,
        CreateEncryption::None,
        ArchiveWriteOptions::default(),
    )
    .unwrap_err();
    assert!(error.to_string().starts_with("Archive member collision: "));
    let missing = temp.path().join("missing.txt");
    let error = cratezip::create(std::slice::from_ref(&missing), &archive).unwrap_err();
    assert_eq!(error.to_string(), format!("Read {}", missing.display()));

    #[cfg(unix)]
    {
        let ambiguous = temp.path().join("old\\name.txt");
        fs::write(&ambiguous, b"payload").unwrap();
        let error = cratezip::create(&[ambiguous], &archive).unwrap_err();
        assert!(
            error
                .to_string()
                .starts_with("Source name contains a backslash: ")
        );
    }
    assert!(!archive.exists());
}

#[test]
fn reader_creation_preserves_a_destination_claimed_during_input() {
    struct ClaimDestination<'a>(&'a Path);

    impl io::Read for ClaimDestination<'_> {
        fn read(&mut self, _buffer: &mut [u8]) -> io::Result<usize> {
            fs::write(self.0, b"other writer's data")?;
            Ok(0)
        }
    }

    let temp = tempfile::tempdir().unwrap();
    let archive = temp.path().join("existing.zip");
    let error = create_from_reader(
        "payload.txt",
        ClaimDestination(&archive),
        &archive,
        CreateEncryption::None,
        ArchiveWriteOptions::default(),
    )
    .unwrap_err();
    assert!(
        error.to_string().starts_with("Save archive to "),
        "{error:#}"
    );
    assert_eq!(fs::read(&archive).unwrap(), b"other writer's data");
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
}

#[test]
fn legacy_numbered_creation_entry_points_publish_readable_sets() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let source = root.join("payload.txt");
    let payload = b"legacy numbered payload".repeat(128);
    fs::write(&source, &payload).unwrap();
    let inputs = std::slice::from_ref(&source);
    let ordinary = root.join("ordinary");
    let configured = root.join("configured");
    let beside = root.join("beside.zip");
    let settings = ArchiveWriteOptions {
        level: Some(0),
        ..Default::default()
    };
    assert_eq!(
        create_numbered(
            inputs,
            &ordinary,
            "archive.7z",
            1024,
            CreateEncryption::None
        )
        .unwrap()
        .0,
        1
    );
    assert!(
        create_numbered_with_options(
            inputs,
            &configured,
            "archive.zip",
            1024,
            CreateEncryption::None,
            settings
        )
        .unwrap()
        .1 > 1
    );
    assert!(
        create_numbered_beside(inputs, &beside, 1024, CreateEncryption::None, settings)
            .unwrap()
            .1
            > 1
    );
    for (first, output) in [
        (ordinary.join("archive.7z.001"), "ordinary-out"),
        (configured.join("archive.zip.001"), "configured-out"),
        (root.join("beside.zip.001"), "beside-out"),
    ] {
        assert_eq!(test(&first).unwrap(), 1);
        let out = root.join(output);
        assert_eq!(extract(&first, &out).unwrap(), 1);
        assert_eq!(fs::read(out.join("payload.txt")).unwrap(), payload);
    }
}

#[test]
fn numbered_writes_inside_a_source_folder_exclude_their_own_staging() {
    for beside in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        fs::create_dir(&source).unwrap();
        let payload = b"numbered input".repeat(200);
        fs::write(source.join("payload"), &payload).unwrap();
        let settings = ArchiveWriteOptions {
            level: Some(0),
            ..Default::default()
        };
        let inputs = std::slice::from_ref(&source);
        let (report, first) = if beside {
            (
                create_numbered_beside(
                    inputs,
                    &source.join("archive.zip"),
                    1024,
                    CreateEncryption::None,
                    settings,
                )
                .unwrap(),
                source.join("archive.zip.001"),
            )
        } else {
            let volumes = source.join("volumes");
            (
                create_numbered_with_options(
                    inputs,
                    &volumes,
                    "archive.zip",
                    1024,
                    CreateEncryption::None,
                    settings,
                )
                .unwrap(),
                volumes.join("archive.zip.001"),
            )
        };
        assert_eq!(report.0, 2);
        assert!(report.1 > 1);
        let expected_source_items = if beside { report.1 + 1 } else { 2 };
        assert_eq!(
            fs::read_dir(&source).unwrap().count(),
            expected_source_items
        );
        let archive = inspect(&first).unwrap();
        assert_eq!(archive.entries.len(), 2);
        let output = temp.path().join("out");
        assert_eq!(extract(&first, &output).unwrap(), 2);
        assert_eq!(fs::read(output.join("source/payload")).unwrap(), payload);
        assert_eq!(fs::read_dir(output.join("source")).unwrap().count(), 1);
    }
}
