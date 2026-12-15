use backhand::{FilesystemWriter, NodeHeader};
use seven_rust::{Format, extract, inspect, test};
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
