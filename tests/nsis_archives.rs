use cratezip::{EntryKind, Format, extract, inspect, test};
use std::fs;

const MIXED: &[u8] = include_bytes!("fixtures/nsis/mixed.exe");
const SOLID: &[u8] = include_bytes!("fixtures/nsis/solid.exe");
const DUPLICATE: &[u8] = include_bytes!("fixtures/nsis/duplicate.exe");
const COPY_HEADER: &[u8] = include_bytes!("fixtures/nsis/copy-header.exe");
const COMPRESSIBLE: &[u8] = b"CrateZip static NSIS fixture data\n";
const STORED: &[u8] = b"Stored NSIS member.\n";

#[test]
fn nsis_extracts_mixed_and_solid_members_as_data() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let compressed = COMPRESSIBLE.repeat(128);
    for (name, fixture) in [("mixed", MIXED), ("solid", SOLID)] {
        let archive = root.join(format!("{name}.exe"));
        fs::write(&archive, fixture).unwrap();
        let info = inspect(&archive).unwrap();
        assert_eq!(info.format, Format::Nsis);
        assert_eq!(info.entries.len(), 2);
        assert_eq!(test(&archive).unwrap(), 2);
        assert_eq!(
            cratezip::test_with_password(&archive, Some(b"fixture"))
                .unwrap_err()
                .to_string(),
            "NSIS installers do not use passwords"
        );
        let output = root.join(name);
        assert_eq!(extract(&archive, &output).unwrap(), 2);
        for (member, expected) in [
            ("folder/compressed.txt", compressed.as_slice()),
            ("folder/stored.txt", STORED),
        ] {
            let entry = info
                .entries
                .iter()
                .find(|entry| entry.name == member)
                .unwrap();
            assert_eq!(entry.kind, EntryKind::File);
            assert_eq!(entry.size, expected.len() as u64);
            assert_eq!(fs::read(output.join(member)).unwrap(), expected);
        }
    }
}

#[test]
fn nsis_rejects_invalid_headers_checksums_and_duplicate_members() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut bad_crc = MIXED.to_vec();
    *bad_crc.last_mut().unwrap() ^= 1;
    let marker = MIXED
        .windows(16)
        .position(|bytes| bytes == b"\xef\xbe\xad\xdeNullsoftInst")
        .unwrap();
    let mut bad_marker = MIXED.to_vec();
    bad_marker[marker] ^= 1;
    let mut oversized_header = MIXED.to_vec();
    // The first-header metadata length follows the magic and signature.
    oversized_header[marker + 16..marker + 20]
        .copy_from_slice(&(8 * 1024 * 1024 + 1u32).to_le_bytes());
    for (name, contents, reason) in [
        (
            "bad-crc",
            bad_crc.as_slice(),
            "NSIS installer checksum mismatch",
        ),
        (
            "truncated",
            &MIXED[..MIXED.len() - 1],
            "NSIS payload exceeds the supported input size or is truncated",
        ),
        ("duplicate", DUPLICATE, "Duplicate NSIS member"),
        (
            "copy-header",
            COPY_HEADER,
            "NSIS compressed member has no detected compression method",
        ),
        (
            "bad-marker",
            bad_marker.as_slice(),
            "Unsupported archive signature",
        ),
        (
            "oversized-header",
            oversized_header.as_slice(),
            "NSIS header exceeds the metadata limit",
        ),
    ] {
        let archive = root.join(format!("{name}.exe"));
        let output = root.join(name);
        fs::write(&archive, contents).unwrap();
        for error in [
            inspect(&archive).err().expect("rejected inspection"),
            test(&archive).unwrap_err(),
            extract(&archive, &output).unwrap_err(),
        ] {
            assert!(format!("{error:#}").contains(reason), "{name}: {error:#}");
        }
        assert!(!output.exists());
    }
}
