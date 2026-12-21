#[path = "support/cpio.rs"]
mod cpio;
use cpio::{Member, Newc};
use cratezip::{EntryKind, Format, extract_with_report, inspect, test};
use std::{fs, io::Write};

fn single(name: &str, bytes: &[u8], crc: bool) -> Vec<u8> {
    let mut result = Vec::new();
    let format = Newc { crc, inode: 1 };
    format.append(&mut result, Member::new(0o100644, name, bytes));
    format.append(&mut result, Member::new(0, "TRAILER!!!", b""));
    result
}

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

#[test]
fn walks_raw_gzip_and_zstd_members_without_running_any_payload() {
    let root = tempfile::tempdir().unwrap();
    let archive = root.path().join("initramfs-mixed.img");
    let mut raw = single("early.txt", b"early file", true);
    raw.extend([0; 8]);
    raw.extend(gzip(&single("middle.txt", b"gzip file", false)));
    raw.extend([0; 12]);
    raw.extend(
        zstd::stream::encode_all(single("late.txt", b"zstd data", true).as_slice(), 1).unwrap(),
    );
    raw.extend(
        zstd::stream::encode_all(single("next.txt", b"second zstd frame", true).as_slice(), 1)
            .unwrap(),
    );
    fs::write(&archive, &raw).unwrap();

    let info = inspect(&archive).unwrap();
    assert_eq!(info.format, Format::Initramfs);
    assert_eq!(info.entries.len(), 4);
    assert_eq!(test(&archive).unwrap(), 4);
    assert_eq!(
        cratezip::test_with_password(&archive, Some(b"fixture"))
            .unwrap_err()
            .to_string(),
        "Initramfs does not use passwords"
    );
    let out = root.path().join("out");
    assert_eq!(
        extract_with_report(&archive, &out, None).unwrap().entries,
        4
    );
    for (name, contents) in [
        ("early.txt", "early file"),
        ("middle.txt", "gzip file"),
        ("late.txt", "zstd data"),
        ("next.txt", "second zstd frame"),
    ] {
        assert_eq!(fs::read_to_string(out.join(name)).unwrap(), contents);
    }

    // A trailing truncated frame must prevent publication of earlier results.
    raw.truncate(raw.len() - 3);
    fs::write(&archive, &raw).unwrap();
    let out = root.path().join("not-published");
    assert!(extract_with_report(&archive, &out, None).is_err());
    assert!(!out.exists());

    // A valid XZ-encoded CPIO is supported by RPM, but not by this member format.
    let mut unsupported = single("early.txt", b"early file", true);
    let mut xz = liblzma::write::XzEncoder::new(Vec::new(), 1);
    xz.write_all(&single("late.txt", b"unsupported XZ member", false))
        .unwrap();
    unsupported.extend(xz.finish().unwrap());
    fs::write(&archive, unsupported).unwrap();
    let out = root.path().join("unsupported-member");
    let error = extract_with_report(&archive, &out, None).unwrap_err();
    assert!(format!("{error:#}").contains("Unsupported member in initramfs"));
    assert!(!out.exists());
}

#[test]
fn compressed_cpio_autodetects_and_reports_special_entries_not_extracted() {
    let root = tempfile::tempdir().unwrap();
    let archive = root.path().join("archive.cpio.gz");
    let mut data = Vec::new();
    let format = Newc {
        crc: true,
        inode: 1,
    };
    format.append(&mut data, Member::new(0o100644, "ordinary.txt", b"hello"));
    format.append(&mut data, Member::new(0o120777, "alias", b"ordinary.txt"));
    format.append(&mut data, Member::new(0, "TRAILER!!!", b""));
    fs::write(&archive, gzip(&data)).unwrap();
    let info = inspect(&archive).unwrap();
    assert_eq!(info.format, Format::Initramfs);
    assert_eq!(info.entries[1].kind, EntryKind::Special);
    let out = root.path().join("out");
    let report = extract_with_report(&archive, &out, None).unwrap();
    assert_eq!(report.entries, 1);
    assert_eq!(report.skipped_special, 1);
    assert!(!out.join("alias").exists());
    assert_eq!(fs::read(out.join("ordinary.txt")).unwrap(), b"hello");
}
