use seven_rust::{Format, extract, inspect, test};
use std::fs;

fn ar_member(archive: &mut Vec<u8>, name: &str, bytes: &[u8]) {
    archive.extend(
        format!(
            "{name:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n",
            0,
            0,
            0,
            "100644",
            bytes.len()
        )
        .as_bytes(),
    );
    archive.extend(bytes);
    if bytes.len() % 2 != 0 {
        archive.push(b'\n');
    }
}

#[test]
fn ar_supports_common_bsd_and_gnu_names() {
    let dir = tempfile::tempdir().unwrap();
    let mut data = b"!<arch>\n".to_vec();
    ar_member(&mut data, "/", b"symbols");
    ar_member(&mut data, "//", b"gnu long entry.txt/\n");
    ar_member(&mut data, "/0", b"GNU data");
    ar_member(&mut data, "short.txt/", b"short");
    let mut bsd = b"bsd long entry.txt\0\0".to_vec();
    bsd.extend(b"BSD data");
    ar_member(&mut data, "#1/20", &bsd);

    let archive = dir.path().join("fixture.a");
    fs::write(&archive, &data).unwrap();
    let info = inspect(&archive).unwrap();
    assert_eq!(info.format, Format::Ar);
    assert_eq!(info.entries.len(), 3);
    assert_eq!(test(&archive).unwrap(), 3);
    let out = dir.path().join("out");
    assert_eq!(extract(&archive, &out).unwrap(), 3);
    assert_eq!(
        fs::read(out.join("gnu long entry.txt")).unwrap(),
        b"GNU data"
    );
    assert_eq!(fs::read(out.join("short.txt")).unwrap(), b"short");
    assert_eq!(
        fs::read(out.join("bsd long entry.txt")).unwrap(),
        b"BSD data"
    );

    data.pop();
    fs::write(&archive, data).unwrap();
    assert!(test(&archive).is_err());
}

fn cpio_member(data: &mut Vec<u8>, crc: bool, mode: u64, name: &str, bytes: &[u8]) -> usize {
    data.extend(if crc { b"070702" } else { b"070701" });
    let sum = if crc {
        bytes.iter().map(|&b| u64::from(b)).sum()
    } else {
        0
    };
    for field in [
        0,
        mode,
        0,
        0,
        1,
        0,
        bytes.len() as u64,
        0,
        0,
        0,
        0,
        name.len() as u64 + 1,
        sum,
    ] {
        data.extend(format!("{field:08x}").as_bytes());
    }
    data.extend(name.as_bytes());
    data.push(0);
    data.resize(data.len().next_multiple_of(4), 0);
    let payload_position = data.len();
    data.extend(bytes);
    data.resize(data.len().next_multiple_of(4), 0);
    payload_position
}

#[test]
fn newc_and_crc_cpio_roundtrip_and_detect_damage() {
    let dir = tempfile::tempdir().unwrap();
    for crc in [false, true] {
        let mut data = Vec::new();
        cpio_member(&mut data, crc, 0o040755, "folder", b"");
        let payload = cpio_member(
            &mut data,
            crc,
            0o100644,
            "folder/sample.txt",
            b"three bytes more",
        );
        cpio_member(&mut data, crc, 0, "TRAILER!!!", b"");
        let path = dir.path().join(format!("{crc}.cpio"));
        fs::write(&path, &data).unwrap();
        assert_eq!(inspect(&path).unwrap().format, Format::Cpio);
        assert_eq!(test(&path).unwrap(), 2);
        let out = dir.path().join(format!("out-{crc}"));
        extract(&path, &out).unwrap();
        assert_eq!(
            fs::read(out.join("folder/sample.txt")).unwrap(),
            b"three bytes more"
        );
        if crc {
            data[payload] ^= 1;
        } else {
            data.truncate(payload + 2);
        }
        fs::write(&path, &data).unwrap();
        assert!(test(&path).is_err());
        let out = dir.path().join("failed-extraction");
        assert!(extract(&path, &out).is_err());
        assert!(!out.exists());
    }
}
