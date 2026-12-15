use seven_rust::{EntryKind, Format, extract_with_report, inspect, test};
use std::{fs, io::Write};

fn cpio_member(name: &str, bytes: &[u8], mode: u32, crc: bool, output: &mut Vec<u8>) {
    output.extend_from_slice(if crc { b"070702" } else { b"070701" });
    let sum = if crc {
        bytes.iter().map(|&b| u32::from(b)).sum()
    } else {
        0
    };
    let fields = [
        1,
        mode,
        0,
        0,
        1,
        0,
        bytes.len() as u32,
        0,
        0,
        0,
        0,
        name.len() as u32 + 1,
        sum,
    ];
    for n in fields {
        write!(output, "{n:08x}").unwrap();
    }
    output.extend_from_slice(name.as_bytes());
    output.push(0);
    output.resize(output.len().next_multiple_of(4), 0);
    output.extend_from_slice(bytes);
    output.resize(output.len().next_multiple_of(4), 0);
}

fn single(name: &str, bytes: &[u8], crc: bool) -> Vec<u8> {
    let mut result = Vec::new();
    cpio_member(name, bytes, 0o100644, crc, &mut result);
    cpio_member("TRAILER!!!", b"", 0, crc, &mut result);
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
}

#[test]
fn compressed_cpio_autodetects_and_reports_special_entries_not_extracted() {
    let root = tempfile::tempdir().unwrap();
    let archive = root.path().join("archive.cpio.gz");
    let mut data = Vec::new();
    cpio_member("ordinary.txt", b"hello", 0o100644, true, &mut data);
    cpio_member("alias", b"ordinary.txt", 0o120777, true, &mut data);
    cpio_member("TRAILER!!!", b"", 0, true, &mut data);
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
