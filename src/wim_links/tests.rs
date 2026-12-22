use super::*;

fn absolute_payload(tag: u32, target: &str) -> Vec<u8> {
    let name: Vec<_> = target.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let header = if tag == JUNCTION_TAG { 8 } else { 12 };
    let mut data = vec![0; header];
    data[2..4].copy_from_slice(&(name.len() as u16).to_le_bytes());
    data.extend(name);
    data
}

#[test]
fn relative_link_encoding_round_trips_unicode_and_parent_components() {
    let member = Path::new("folder/sub/link");
    for target in ["../../détails.txt", "./child", "../other/file"] {
        let data = encode(member, Path::new(target)).unwrap();
        assert_eq!(&data[..2], &[0, 0]);
        assert_eq!(&data[8..12], &RELATIVE_LINK.to_le_bytes());
        match decode(member, SYMLINK_TAG, false, &data).unwrap() {
            LinkTarget::Relative(restored) => assert_eq!(restored, PathBuf::from(target)),
            LinkTarget::ImageRelative(_) => panic!("expected relative link"),
        }
    }
    #[cfg(windows)]
    assert!(encode(member, Path::new("..\\other")).is_ok());
    #[cfg(not(windows))]
    assert!(encode(member, Path::new("..\\other")).is_err());
}

#[test]
fn relative_link_encoding_rejects_escape_unsafe_names_and_oversized_payload() {
    let member = Path::new("folder/link");
    for target in [
        "",
        "/absolute",
        "../../outside",
        "directory//file",
        "C:other",
        "bad\0name",
    ] {
        assert!(encode(member, Path::new(target)).is_err(), "{target:?}");
    }
    assert!(encode(Path::new(""), Path::new("target")).is_err());
    assert!(encode(member, Path::new(&"x".repeat(9_000))).is_err());
}

#[test]
fn fixed_links_and_junctions_resolve_inside_the_image() {
    for tag in [SYMLINK_TAG, JUNCTION_TAG] {
        for (path, expected) in [
            ("\\??\\C:\\directory\\file", "directory/file"),
            ("\\??\\D:\\", ""),
        ] {
            let payload = absolute_payload(tag, path);
            match decode(Path::new("member"), tag, true, &payload).unwrap() {
                LinkTarget::ImageRelative(target) => assert_eq!(target, PathBuf::from(expected)),
                LinkTarget::Relative(_) => panic!("expected image-relative link"),
            }
            assert!(decode(Path::new("member"), tag, false, &payload).is_err());
        }
    }
    for target in [
        "C:\\file",
        "\\??\\1:\\file",
        "\\??\\C:file",
        "\\??\\C:\\..\\outside",
        "\\??\\C:\\folder\\.\\file",
        "\\??\\C:\\folder\\\\file",
    ] {
        let payload = absolute_payload(JUNCTION_TAG, target);
        assert!(
            decode(Path::new("member"), JUNCTION_TAG, true, &payload).is_err(),
            "{target}"
        );
    }
}

#[test]
fn malformed_reparse_headers_and_utf16_are_rejected() {
    let member = Path::new("link");
    let valid = encode(member, Path::new("target")).unwrap();
    assert!(decode(member, 0, false, &valid).is_err());
    assert!(decode(member, SYMLINK_TAG, false, &valid[..11]).is_err());
    assert!(
        decode(
            member,
            SYMLINK_TAG,
            false,
            &vec![0; MAX_REPARSE_DATA as usize + 1]
        )
        .is_err()
    );
    for (start, bytes) in [
        (0, 1u16.to_le_bytes().to_vec()),       // unaligned offset
        (2, 1u16.to_le_bytes().to_vec()),       // unaligned name length
        (0, 100u16.to_le_bytes().to_vec()),     // name beyond buffer
        (8, 2u32.to_le_bytes().to_vec()),       // unsupported flags
        (12, 0xd800u16.to_le_bytes().to_vec()), // invalid UTF-16
    ] {
        let mut malformed = valid.clone();
        malformed[start..start + bytes.len()].copy_from_slice(&bytes);
        assert!(decode(member, SYMLINK_TAG, false, &malformed).is_err());
    }
}
