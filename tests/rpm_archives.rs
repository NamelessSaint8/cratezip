use std::{fs, io::Write};

fn package(payload: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0; 96];
    bytes[..6].copy_from_slice(&[0xed, 0xab, 0xee, 0xdb, 3, 0]);
    for _ in 0..2 {
        bytes.extend_from_slice(&[0x8e, 0xad, 0xe8, 1, 0, 0, 0, 0]);
        bytes.extend_from_slice(&[0; 8]);
    }
    bytes.extend_from_slice(payload);
    bytes
}
fn cpio_record(bytes: &mut Vec<u8>, name: &str, data: &[u8]) {
    bytes.extend_from_slice(b"070701");
    for field in [
        1,
        0o100644,
        0,
        0,
        1,
        0,
        data.len(),
        0,
        0,
        0,
        0,
        name.len() + 1,
        0,
    ] {
        write!(bytes, "{field:08x}").unwrap();
    }
    bytes.extend_from_slice(name.as_bytes());
    bytes.push(0);
    bytes.resize(bytes.len().next_multiple_of(4), 0);
    bytes.extend_from_slice(data);
    bytes.resize(bytes.len().next_multiple_of(4), 0);
}

#[test]
fn rpm_payload_is_read_only_and_verified_before_publish() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("fixture.rpm");
    let benign = b"Synthetic package payload.\n";
    let mut payload = Vec::new();
    cpio_record(&mut payload, "example.txt", benign);
    cpio_record(&mut payload, "TRAILER!!!", b"");
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(&payload).unwrap();
    let gzip = gz.finish().unwrap();
    let zstandard = zstd::stream::encode_all(payload.as_slice(), 1).unwrap();
    let mut skippable = vec![0x50, 0x2a, 0x4d, 0x18, 0, 0, 0, 0];
    skippable.extend_from_slice(&zstandard);
    let mut xz = liblzma::write::XzEncoder::new(Vec::new(), 1);
    xz.write_all(&payload).unwrap();
    let xz = xz.finish().unwrap();
    let mut bz = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::default());
    bz.write_all(&payload).unwrap();
    let bz = bz.finish().unwrap();
    for (n, contents) in [payload, gzip, zstandard, xz, bz].iter().enumerate() {
        fs::write(&file, package(contents)).unwrap();
        let info = cratezip::inspect(&file).unwrap();
        assert_eq!(info.format, cratezip::Format::Rpm);
        assert_eq!(info.entries[0].name, "example.txt");
        assert_eq!(cratezip::test(&file).unwrap(), 1);
        assert_eq!(
            cratezip::test_with_password(&file, Some(b"fixture"))
                .unwrap_err()
                .to_string(),
            "RPM does not use passwords"
        );
        let out = root.join(n.to_string());
        cratezip::extract(&file, &out).unwrap();
        assert_eq!(fs::read(out.join("example.txt")).unwrap(), benign);

        fs::write(&file, package(&contents[..contents.len() - 8])).unwrap();
        let refused = root.join(format!("refused-{n}"));
        assert!(cratezip::extract(&file, &refused).is_err());
        assert!(!refused.exists());
    }
    fs::write(&file, package(&skippable)).unwrap();
    let refused = root.join("skippable-prefix");
    let error = cratezip::extract(&file, &refused).unwrap_err();
    assert!(format!("{error:#}").contains("Unsupported RPM payload compression"));
    assert!(!refused.exists());
}

#[test]
fn opens_an_independent_rpmbuild_package() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("rpmbuild.rpm");
    // Generated from the adjacent fixture.spec with Ubuntu's rpmbuild, not
    // with this reader or the package() helper.
    fs::write(
        &archive,
        include_bytes!("rpm_fixtures/cratezip-fixture-1.0-1.noarch.rpm"),
    )
    .unwrap();
    let info = cratezip::inspect(&archive).unwrap();
    assert_eq!(info.format, cratezip::Format::Rpm);
    assert_eq!(cratezip::test(&archive).unwrap(), 1);
    let out = dir.path().join("extracted");
    cratezip::extract(&archive, &out).unwrap();
    assert_eq!(
        fs::read(out.join("usr/share/cratezip-fixture/hello.txt")).unwrap(),
        b"Independent RPM fixture\n",
    );
}
