#[path = "support/cpio.rs"]
mod cpio;
use cpio::{Member, Newc};
use cratezip::{Format, extract, inspect, test};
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
    ar_member(&mut data, "__.SYMDEF SORTED", b"BSD symbols");
    let mut extended_symbols = b"__.SYMDEF_64 SORTED".to_vec();
    let extended_tag = format!("#1/{}", extended_symbols.len());
    extended_symbols.extend_from_slice(b"extended BSD symbols");
    ar_member(&mut data, &extended_tag, &extended_symbols);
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
    assert_eq!(
        cratezip::test_with_password(&archive, Some(b"fixture"))
            .unwrap_err()
            .to_string(),
        "This archive format does not use passwords"
    );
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

#[test]
fn newc_and_crc_cpio_roundtrip_and_detect_damage() {
    let dir = tempfile::tempdir().unwrap();
    for crc in [false, true] {
        let mut data = Vec::new();
        let format = Newc { crc, inode: 0 };
        format.append(&mut data, Member::new(0o040755, "folder", b""));
        let payload = format.append(
            &mut data,
            Member::new(0o100644, "folder/sample.txt", b"three bytes more"),
        );
        format.append(&mut data, Member::new(0, "TRAILER!!!", b""));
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

#[derive(Clone, Copy, Debug)]
enum LegacyCpio {
    Odc,
    LittleEndian,
    BigEndian,
}

impl LegacyCpio {
    fn append(self, output: &mut Vec<u8>, member: Member<'_>) {
        let Member {
            mode,
            links,
            name,
            bytes: payload,
        } = member;
        let size = payload.len() as u32;
        let name_size = name.len() as u16 + 1;
        match self {
            Self::Odc => {
                let header = format!(
                    "070707{dev:06o}{inode:06o}{mode:06o}{uid:06o}{gid:06o}{links:06o}{rdev:06o}{time:011o}{name_size:06o}{size:011o}",
                    dev = 0,
                    inode = 1,
                    uid = 0,
                    gid = 0,
                    rdev = 0,
                    time = 0
                );
                output.extend_from_slice(header.as_bytes());
            }
            Self::LittleEndian | Self::BigEndian => {
                for word in [
                    0o70707,
                    0,
                    1,
                    mode,
                    0,
                    0,
                    links,
                    0,
                    0,
                    0,
                    name_size,
                    (size >> 16) as u16,
                    size as u16,
                ] {
                    let bytes = match self {
                        Self::LittleEndian => word.to_le_bytes(),
                        _ => word.to_be_bytes(),
                    };
                    output.extend_from_slice(&bytes);
                }
            }
        }
        output.extend_from_slice(name.as_bytes());
        output.push(0);
        if !matches!(self, Self::Odc) {
            output.resize(output.len().next_multiple_of(2), 0);
        }
        output.extend_from_slice(payload);
        if !matches!(self, Self::Odc) {
            output.resize(output.len().next_multiple_of(2), 0);
        }
    }
}

#[test]
fn legacy_cpio_reads_aligned_records_and_rejects_links() {
    let dir = tempfile::tempdir().unwrap();
    let payload = vec![0x61; 65_539];
    for kind in [
        LegacyCpio::Odc,
        LegacyCpio::LittleEndian,
        LegacyCpio::BigEndian,
    ] {
        let root = dir.path().join(format!("{kind:?}"));
        fs::create_dir(&root).unwrap();
        let archive = root.join("fixture");
        let mut data = Vec::new();
        kind.append(
            &mut data,
            Member {
                links: 2,
                ..Member::new(0o040755, "dir", b"")
            },
        );
        kind.append(&mut data, Member::new(0o100644, "dir/data", &payload));
        kind.append(&mut data, Member::new(0o100644, "empty", b""));
        let trailer = data.len();
        kind.append(&mut data, Member::new(0, "TRAILER!!!", b""));
        fs::write(&archive, &data).unwrap();
        assert_eq!(inspect(&archive).unwrap().format, Format::Cpio);
        assert_eq!(test(&archive).unwrap(), 3);
        let out = root.join("out");
        extract(&archive, &out).unwrap();
        assert_eq!(fs::read(out.join("dir/data")).unwrap(), payload);
        assert_eq!(fs::read(out.join("empty")).unwrap(), b"");

        fs::write(&archive, &data[..trailer + 6]).unwrap();
        let incomplete = root.join("incomplete");
        assert!(extract(&archive, &incomplete).is_err());
        assert!(!incomplete.exists());

        for (name, mode, links) in [("link", 0o120777, 1), ("hardlink", 0o100644, 2)] {
            let mut linked = data[..trailer].to_vec();
            kind.append(
                &mut linked,
                Member {
                    links,
                    ..Member::new(mode, name, b"dir/data")
                },
            );
            kind.append(&mut linked, Member::new(0, "TRAILER!!!", b""));
            fs::write(&archive, &linked).unwrap();
            let linked_out = root.join(name);
            assert!(extract(&archive, &linked_out).is_err());
            assert!(!linked_out.exists());
        }
    }
}

#[test]
fn unsigned_archive_numeric_fields_reject_signs_and_missing_digits() {
    let dir = tempfile::tempdir().unwrap();
    let ar = dir.path().join("invalid.a");
    let mut bytes = b"!<arch>\n".to_vec();
    ar_member(&mut bytes, "payload/", b"x");
    for field in [b"+1        ", b"          ", b"A         "] {
        bytes[56..66].copy_from_slice(field);
        fs::write(&ar, &bytes).unwrap();
        let error = test(&ar).unwrap_err();
        assert!(format!("{error:#}").contains("Invalid archive numeric field"));
    }

    let cpio = dir.path().join("invalid.cpio");
    let mut bytes = Vec::new();
    let format = Newc {
        crc: false,
        inode: 0,
    };
    format.append(&mut bytes, Member::new(0o100644, "payload", b"x"));
    format.append(&mut bytes, Member::new(0, "TRAILER!!!", b""));
    bytes[54..62].copy_from_slice(b"+0000001");
    fs::write(&cpio, bytes).unwrap();
    let destination = dir.path().join("not-created");
    let error = extract(&cpio, &destination).unwrap_err();
    assert!(format!("{error:#}").contains("Invalid archive numeric field"));
    assert!(!destination.exists());
}
