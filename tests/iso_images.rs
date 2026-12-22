use cratezip::{EntryKind, Format, extract, inspect, test};
use std::fs;

const SECTOR: usize = 2048;
const CONTENT: &[u8] = b"synthetic ISO9660 payload\n";

fn both16(out: &mut [u8], value: u16) {
    out[..2].copy_from_slice(&value.to_le_bytes());
    out[2..4].copy_from_slice(&value.to_be_bytes());
}

fn both32(out: &mut [u8], value: u32) {
    out[..4].copy_from_slice(&value.to_le_bytes());
    out[4..8].copy_from_slice(&value.to_be_bytes());
}

fn record(name: &[u8], sector: u32, size: u32, directory: bool) -> Vec<u8> {
    let len = 33 + name.len() + usize::from(name.len() % 2 == 0);
    let mut bytes = vec![0; len];
    bytes[0] = len as u8;
    both32(&mut bytes[2..10], sector);
    both32(&mut bytes[10..18], size);
    bytes[25] = if directory { 2 } else { 0 };
    both16(&mut bytes[28..32], 1);
    bytes[32] = name.len() as u8;
    bytes[33..33 + name.len()].copy_from_slice(name);
    bytes
}

fn image(member: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0; 20 * SECTOR];
    let primary = &mut bytes[16 * SECTOR..17 * SECTOR];
    primary[..7].copy_from_slice(b"\x01CD001\x01");
    both32(&mut primary[80..88], 20);
    both16(&mut primary[120..124], 1);
    both16(&mut primary[124..128], 1);
    both16(&mut primary[128..132], SECTOR as u16);
    primary[881] = 1;
    let root = record(&[0], 18, SECTOR as u32, true);
    primary[156..156 + root.len()].copy_from_slice(&root);
    bytes[17 * SECTOR..17 * SECTOR + 7].copy_from_slice(b"\xffCD001\x01");

    let dir = &mut bytes[18 * SECTOR..19 * SECTOR];
    let records = [root, record(&[1], 18, SECTOR as u32, true), member.to_vec()].concat();
    dir[..records.len()].copy_from_slice(&records);
    bytes[19 * SECTOR..19 * SECTOR + CONTENT.len()].copy_from_slice(CONTENT);
    bytes
}

#[test]
fn iso9660_normalizes_file_versions_and_extracts_extent() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("sample.iso");
    let out = root.path().join("out");
    fs::write(
        &path,
        image(&record(b"FILE.TXT;1", 19, CONTENT.len() as u32, false)),
    )
    .unwrap();

    let info = inspect(&path).unwrap();
    assert_eq!(info.format, Format::Iso);
    assert_eq!(info.entries.len(), 1);
    assert_eq!(info.entries[0].name, "FILE.TXT");
    assert_eq!(info.entries[0].kind, EntryKind::File);
    assert_eq!(
        cratezip::inspect_with_password(&path, Some(b"fixture"))
            .unwrap()
            .entries[0]
            .name,
        "FILE.TXT"
    );
    assert_eq!(test(&path).unwrap(), 1);
    assert_eq!(
        cratezip::test_with_password(&path, Some(b"fixture"))
            .unwrap_err()
            .to_string(),
        "ISO9660 does not use passwords"
    );
    assert_eq!(extract(&path, &out).unwrap(), 1);
    assert_eq!(fs::read(out.join("FILE.TXT")).unwrap(), CONTENT);
}

#[test]
fn invalid_iso9660_extent_and_directory_cycle_are_rejected() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("invalid.iso");
    let out = root.path().join("out");
    for (member, reason) in [
        (
            record(b"FILE.TXT;1", 20, 1, false),
            "ISO9660 member exceeds volume size",
        ),
        (
            record(b"CYCLE", 18, SECTOR as u32, true),
            "Invalid, repeated or overly deep ISO9660 directory",
        ),
    ] {
        fs::write(&path, image(&member)).unwrap();
        assert!(format!("{:#}", inspect(&path).err().expect("invalid ISO9660")).contains(reason));
        assert!(extract(&path, &out).is_err());
        assert!(!out.exists());
    }
}

#[test]
fn iso9660_posix_attributes_allow_regular_files_and_reject_links() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("attributes.iso");
    let mut member = record(b"FILE.TXT;1", 19, CONTENT.len() as u32, false);
    let mode = member.len() + 4;
    member.extend_from_slice(b"PX\x0c\x01\0\0\0\0\0\0\0\0ST\x04\x01");
    member[0] = member.len() as u8;
    both32(&mut member[mode..mode + 8], 0o100644);
    fs::write(&path, image(&member)).unwrap();
    let out = root.path().join("out");
    assert_eq!(extract(&path, &out).unwrap(), 1);
    assert_eq!(fs::read(out.join("FILE.TXT")).unwrap(), CONTENT);

    both32(&mut member[mode..mode + 8], 0o120777);
    fs::write(&path, image(&member)).unwrap();
    let rejected = root.path().join("rejected");
    let error = extract(&path, &rejected).unwrap_err();
    assert!(format!("{error:#}").contains("ISO9660 special files are not supported"));
    assert!(!rejected.exists());
}

#[test]
fn iso_duplicate_names_are_scoped_to_directory_across_sectors() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("directories.iso");
    let out = root.path().join("out");
    let mut bytes = image(
        &[
            record(b"A", 20, 2 * SECTOR as u32, true),
            record(b"B", 22, SECTOR as u32, true),
        ]
        .concat(),
    );
    bytes.resize(23 * SECTOR, 0);
    both32(&mut bytes[16 * SECTOR + 80..16 * SECTOR + 88], 23);
    let member = record(b"FILE.TXT;1", 19, CONTENT.len() as u32, false);
    for sector in [20, 22] {
        let start = sector * SECTOR;
        bytes[start..start + member.len()].copy_from_slice(&member);
    }
    fs::write(&path, &bytes).unwrap();
    assert_eq!(extract(&path, &out).unwrap(), 4);
    for directory in ["A", "B"] {
        assert_eq!(
            fs::read(out.join(directory).join("FILE.TXT")).unwrap(),
            CONTENT
        );
    }
    let duplicate = record(b"FILE.TXT;2", 19, CONTENT.len() as u32, false);
    bytes[21 * SECTOR..21 * SECTOR + duplicate.len()].copy_from_slice(&duplicate);
    fs::write(&path, bytes).unwrap();
    let rejected = root.path().join("rejected");
    let error = extract(&path, &rejected).unwrap_err();
    assert!(format!("{error:#}").contains("ISO9660 name limit or duplicate member"));
    assert!(!rejected.exists());
}
