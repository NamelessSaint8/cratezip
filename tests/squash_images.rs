use backhand::{FilesystemWriter, NodeHeader};
use cratezip::{Format, extract, inspect, test};
use std::{fs, io::Cursor};

#[test]
fn squashfs_and_appimage_extract_without_running_elf() {
    let root = tempfile::tempdir().unwrap();
    let d = root.path();
    let mut writer = FilesystemWriter::default();
    let contents = b"synthetic Linux image fixture\n".repeat(80);
    writer
        .push_file(
            Cursor::new(contents.clone()),
            "/payload.txt",
            NodeHeader::new(0o644, 0, 0, 0),
        )
        .unwrap();
    let mut bytes = Cursor::new(Vec::new());
    writer.write(&mut bytes).unwrap();
    let bytes = bytes.into_inner();
    let image = d.join("plain.squashfs");
    fs::write(&image, &bytes).unwrap();
    if let Ok(reference) = std::env::var("CRATEZIP_REFERENCE_7ZZ") {
        let outcome = std::process::Command::new(reference)
            .args(["x", "-oreference"])
            .arg(&image)
            .current_dir(d)
            .output()
            .unwrap();
        assert!(
            outcome.status.success(),
            "{}",
            String::from_utf8_lossy(&outcome.stderr)
        );
        assert_eq!(fs::read(d.join("reference/payload.txt")).unwrap(), contents);
    }
    let mut elf = vec![0u8; 128];
    elf[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
    elf[8..11].copy_from_slice(b"AI\x02");
    elf[40..48].copy_from_slice(&64u64.to_le_bytes());
    elf[58..60].copy_from_slice(&64u16.to_le_bytes());
    elf[60..62].copy_from_slice(&1u16.to_le_bytes());
    elf.extend(&bytes);
    let appimage = d.join("wrapped.AppImage");
    fs::write(&appimage, &elf).unwrap();
    for (index, (file, expected)) in [(image, Format::Squashfs), (appimage, Format::AppImage)]
        .into_iter()
        .enumerate()
    {
        let info = inspect(&file).unwrap();
        assert_eq!(info.format, expected);
        assert_eq!(info.entries[0].name, "payload.txt");
        assert_eq!(test(&file).unwrap(), 1);
        assert_eq!(
            cratezip::test_with_password(&file, Some(b"fixture"))
                .unwrap_err()
                .to_string(),
            "SquashFS and AppImage do not use passwords"
        );
        let out = d.join(format!("out-{index}"));
        assert_eq!(extract(&file, &out).unwrap(), 1);
        assert_eq!(fs::read(out.join("payload.txt")).unwrap(), contents);
    }
    elf[40..48].copy_from_slice(&4096u64.to_le_bytes());
    let invalid = d.join("invalid.AppImage");
    fs::write(&invalid, elf).unwrap();
    let out = d.join("must-not-publish");
    assert!(extract(&invalid, &out).is_err());
    assert!(!out.exists());
}

#[test]
fn squashfs_skips_symlinks_and_rejects_invalid_superblock() {
    let root = tempfile::tempdir().unwrap();
    let image = root.path().join("image.squashfs");
    let out = root.path().join("out");
    let mut writer = FilesystemWriter::default();
    writer
        .push_file(
            Cursor::new(b"synthetic file".to_vec()),
            "/file",
            NodeHeader::new(0o644, 0, 0, 0),
        )
        .unwrap();
    writer
        .push_symlink(
            "/arbitrary/target",
            "/link",
            NodeHeader::new(0o777, 0, 0, 0),
        )
        .unwrap();
    let mut bytes = Cursor::new(Vec::new());
    writer.write(&mut bytes).unwrap();
    let bytes = bytes.into_inner();
    fs::write(&image, &bytes).unwrap();

    let info = inspect(&image).unwrap();
    let link = info
        .entries
        .iter()
        .find(|entry| entry.name == "link")
        .unwrap();
    assert_eq!(link.kind, cratezip::EntryKind::Special);
    assert_eq!(extract(&image, &out).unwrap(), 1);
    assert_eq!(fs::read(out.join("file")).unwrap(), b"synthetic file");
    assert!(fs::symlink_metadata(out.join("link")).is_err());

    let invalid_out = root.path().join("must-not-publish");
    for (offset, value, reason) in [
        (12, &1024u32.to_le_bytes()[..], "Invalid SquashFS geometry"),
        (
            64,
            &0u64.to_le_bytes()[..],
            "SquashFS metadata exceeds limits",
        ),
    ] {
        let mut invalid = bytes.clone();
        invalid[offset..offset + value.len()].copy_from_slice(value);
        fs::write(&image, invalid).unwrap();
        assert!(format!("{:#}", inspect(&image).err().expect("invalid SquashFS")).contains(reason));
        assert!(extract(&image, &invalid_out).is_err());
        assert!(!invalid_out.exists());
    }
}
