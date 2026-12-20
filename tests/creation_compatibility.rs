use cratezip::{
    ArchiveWriteOptions, CreateEncryption, CreationOptions, create_from_reader, create_numbered,
    create_numbered_beside, create_numbered_with_options, extract, test,
};
use std::fs;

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
            .from_reader("data.txt", payload.as_slice(), &typed)
            .unwrap(),
        1
    );
    assert_eq!(
        create_from_reader(
            "data.txt",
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
        assert_eq!(fs::read(out.join("data.txt")).unwrap(), payload);
    }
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
