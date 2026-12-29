use cratezip::{Format, extract, inspect, test};
use std::{fs, io::Write};

fn tar_payload(path: &str, contents: &[u8]) -> Vec<u8> {
    let mut out = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_mode(0o644);
    header.set_size(contents.len() as u64);
    out.append_data(&mut header, path, contents).unwrap();
    out.into_inner().unwrap()
}

fn member(output: &mut Vec<u8>, name: &str, data: &[u8]) {
    let header = format!(
        "{:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n",
        format!("{name}/"),
        0,
        0,
        0,
        644,
        data.len()
    );
    assert_eq!(header.len(), 60);
    output.extend(header.as_bytes());
    output.extend(data);
    if data.len() % 2 != 0 {
        output.push(b'\n');
    }
}

#[test]
fn deb_opens_both_layers_without_running_maintainer_scripts() {
    let scratch = tempfile::tempdir().unwrap();
    let path = scratch.path().join("fixture.deb");
    let mut control = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    control
        .write_all(&tar_payload(
            "control",
            b"Package: synthetic\nVersion: 1.0\nArchitecture: all\n",
        ))
        .unwrap();
    let mut data = zstd::stream::write::Encoder::new(Vec::new(), 1).unwrap();
    data.write_all(&tar_payload(
        "usr/share/fixture.txt",
        b"synthetic payload\n",
    ))
    .unwrap();
    let mut package = b"!<arch>\n".to_vec();
    member(&mut package, "debian-binary", b"2.0\n");
    member(&mut package, "control.tar.gz", &control.finish().unwrap());
    member(&mut package, "data.tar.zst", &data.finish().unwrap());
    fs::write(&path, &package).unwrap();
    let info = inspect(&path).unwrap();
    assert_eq!(info.format, Format::Debian);
    assert_eq!(info.entries.len(), 3);
    assert!(
        info.entries
            .iter()
            .all(|entry| entry.metadata.mtime.is_none() && entry.metadata.mode.is_none())
    );
    assert!(info.entries.iter().any(|e| e.name == "control/control"));
    assert!(
        info.entries
            .iter()
            .any(|e| e.name == "data/usr/share/fixture.txt")
    );
    assert_eq!(test(&path).unwrap(), 3);
    assert_eq!(
        cratezip::test_with_password(&path, Some(b"fixture"))
            .unwrap_err()
            .to_string(),
        "Debian packages do not use passwords"
    );
    let out = scratch.path().join("out");
    extract(&path, &out).unwrap();
    assert_eq!(
        fs::read(out.join("data/usr/share/fixture.txt")).unwrap(),
        b"synthetic payload\n"
    );
    package.pop();
    fs::write(&path, &package).unwrap();
    let incomplete = scratch.path().join("incomplete");
    assert!(extract(&path, &incomplete).is_err());
    assert!(!incomplete.exists());
}

#[test]
fn deb_rejects_invalid_ar_padding_and_excess_outer_members() {
    let scratch = tempfile::tempdir().unwrap();
    let path = scratch.path().join("fixture.deb");
    let mut package = b"!<arch>\n".to_vec();
    member(&mut package, "debian-binary", b"2.0\n");
    member(
        &mut package,
        "control.tar",
        &tar_payload("control", b"Package: synthetic\n"),
    );
    member(
        &mut package,
        "data.tar",
        &tar_payload("file.txt", b"preserve payload"),
    );
    member(&mut package, "_extra", b"x");

    let mut malformed = package.clone();
    *malformed.last_mut().unwrap() = 0;
    fs::write(&path, malformed).unwrap();
    let output = scratch.path().join("bad-padding");
    let error = extract(&path, &output).unwrap_err();
    assert!(format!("{error:#}").contains("Invalid AR alignment padding"));
    assert!(!output.exists());

    for _ in 4..256 {
        member(&mut package, "_extra", b"");
    }
    fs::write(&path, &package).unwrap();
    assert_eq!(test(&path).unwrap(), 3);
    member(&mut package, "_extra", b"");
    fs::write(&path, package).unwrap();
    let output = scratch.path().join("too-many-members");
    let error = extract(&path, &output).unwrap_err();
    assert!(format!("{error:#}").contains("Debian package member limit exceeded"));
    assert!(!output.exists());
}

#[test]
fn deb_rejects_incomplete_and_misordered_members_before_publication() {
    let scratch = tempfile::tempdir().unwrap();
    let path = scratch.path().join("fixture.deb");
    let output = scratch.path().join("out");
    let control = tar_payload("control", b"Package: synthetic\n");
    let data = tar_payload("file.txt", b"payload");
    let control_member = ("control.tar", control.as_slice());
    let data_member = ("data.tar", data.as_slice());
    for (version, members, message) in [
        (
            b"2.1\n".as_slice(),
            &[][..],
            "Unsupported Debian package format version",
        ),
        (b"2.0\n  ", &[][..], "Missing Debian format version"),
        (
            b"2.0\n",
            &[control_member][..],
            "Debian package needs control metadata and data archives",
        ),
        (
            b"2.0\n",
            &[data_member][..],
            "Expected control.tar, found data.tar",
        ),
        (
            b"2.0\n",
            &[("control.tar.zip", control.as_slice())][..],
            "Unsupported Debian package member compression: control.tar.zip",
        ),
        (
            b"2.0\n",
            &[control_member, data_member, data_member][..],
            "Duplicate Debian package member: data.tar",
        ),
    ] {
        let mut package = b"!<arch>\n".to_vec();
        member(&mut package, "debian-binary", version);
        for &(name, bytes) in members {
            member(&mut package, name, bytes);
        }
        fs::write(&path, package).unwrap();
        let error = extract(&path, &output).unwrap_err();
        assert!(format!("{error:#}").contains(message), "{error:#}");
        assert!(!output.exists());
    }
}
