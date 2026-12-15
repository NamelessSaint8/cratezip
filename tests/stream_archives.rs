use seven_rust::{Format, create, extract, extract_here, inspect, test};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::Command;

const RAW: &[(&str, Format)] = &[
    ("gz", Format::Gzip),
    ("bz2", Format::Bzip2),
    ("xz", Format::Xz),
    ("lz", Format::Lzip),
    ("zst", Format::Zstd),
];
const TAR: &[(&str, Format)] = &[
    ("tar", Format::Tar),
    ("tar.gz", Format::TarGzip),
    ("tar.bz2", Format::TarBzip2),
    ("tar.xz", Format::TarXz),
    ("tar.lz", Format::TarLzip),
    ("tar.zst", Format::TarZstd),
];

#[test]
fn single_streams_preserve_bytes_and_reject_multiple_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let data = (0..=255).cycle().take(399_371).collect::<Vec<u8>>();
    let input = root.join("coin.bin");
    let other = root.join("other.bin");
    fs::write(&input, &data).unwrap();
    fs::write(&other, b"other").unwrap();
    let empty = root.join("empty-in");
    fs::write(&empty, b"").unwrap();

    for &(extension, format) in RAW {
        let archive = root.join(format!("coin.bin.{extension}"));
        assert!(create(&[input.clone(), other.clone()], &archive).is_err());
        assert!(!archive.exists());
        assert_eq!(create(std::slice::from_ref(&input), &archive).unwrap(), 1);
        let info = inspect(&archive).unwrap();
        assert_eq!(info.format, format);
        assert_eq!(info.entries[0].size, data.len() as u64);
        assert_eq!(test(&archive).unwrap(), 1);

        let output = root.join(format!("out-{extension}"));
        assert_eq!(extract(&archive, &output).unwrap(), 1);
        assert_eq!(fs::read(output.join("coin.bin")).unwrap(), data);
        assert!(extract(&archive, &output).is_err());

        let archive = root.join(format!("empty.{extension}"));
        create(std::slice::from_ref(&empty), &archive).unwrap();
        assert_eq!(inspect(&archive).unwrap().entries[0].size, 0);
        assert_eq!(test(&archive).unwrap(), 1);
    }
}

#[test]
fn tar_roundtrips_folders_unicode_long_paths_and_empty_payloads() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let folder = root.join("source");
    let long = format!("目录-{}", "a".repeat(120));
    fs::create_dir_all(folder.join(&long)).unwrap();
    fs::create_dir(folder.join("empty dir")).unwrap();
    fs::write(folder.join(&long).join("空.txt"), b"").unwrap();
    fs::write(folder.join(&long).join("payload"), b"tar member").unwrap();

    for &(ext, format) in TAR {
        let archive = root.join(format!("group-{ext}.{ext}"));
        assert_eq!(create(std::slice::from_ref(&folder), &archive).unwrap(), 5);
        assert_eq!(inspect(&archive).unwrap().format, format);
        assert_eq!(test(&archive).unwrap(), 5);
        let (out, n) = extract_here(&archive).unwrap();
        assert_eq!(n, 5);
        assert_eq!(out.file_name().unwrap(), format!("group-{ext}").as_str());
        assert!(out.join("source/empty dir").is_dir());
        assert_eq!(
            fs::read(out.join("source").join(&long).join("空.txt")).unwrap(),
            b""
        );
        assert_eq!(
            fs::read(out.join("source").join(&long).join("payload")).unwrap(),
            b"tar member"
        );
    }
}

#[test]
fn opens_compressed_tar_from_later_volume_and_rejects_missing_volume() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let input = root.join("nested.txt");
    fs::write(&input, b"standalone fixture").unwrap();
    let original = root.join("split.tgz");
    create(&[input], &original).unwrap();
    let bytes = fs::read(&original).unwrap();
    let cut = bytes.len() / 3;
    fs::write(root.join("split.tgz.001"), &bytes[..cut]).unwrap();
    let part = root.join("split.tgz.002");
    fs::write(&part, &bytes[cut..cut * 2]).unwrap();
    fs::write(root.join("split.tgz.003"), &bytes[cut * 2..]).unwrap();
    let info = inspect(&part).unwrap();
    assert_eq!(info.format, Format::TarGzip);
    assert_eq!(info.volumes, 3);
    let (out, _) = extract_here(&part).unwrap();
    assert_eq!(
        fs::read(out.join("nested.txt")).unwrap(),
        b"standalone fixture"
    );
    fs::remove_file(&part).unwrap();
    assert!(test(&root.join("split.tgz.003")).is_err());
}

#[test]
fn broken_or_truncated_trailers_do_not_publish_extraction() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let input = root.join("data");
    fs::write(&input, b"content with a checksum").unwrap();

    for &(ext, _) in RAW.iter().chain(TAR) {
        let archive = root.join(format!("truncated.{ext}"));
        create(std::slice::from_ref(&input), &archive).unwrap();
        let mut bytes = fs::read(&archive).unwrap();
        bytes.truncate(bytes.len() - if ext == "tar" { 512 } else { 5 });
        fs::write(&archive, bytes).unwrap();
        let out = root.join("not-published");
        assert!(test(&archive).is_err(), "{ext} accepted truncation");
        assert!(extract(&archive, &out).is_err());
        assert!(!out.exists());
    }
}

#[test]
fn accepts_concatenated_gzip_but_checks_every_member() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("concatenated.gz");
    let mut members = Vec::new();
    for content in [b"part one\n", b"part two\n"] {
        let mut writer = flate2::write::GzEncoder::new(&mut members, flate2::Compression::fast());
        writer.write_all(content).unwrap();
        writer.finish().unwrap();
    }
    fs::write(&archive, &members).unwrap();
    let out = dir.path().join("out");
    extract(&archive, &out).unwrap();
    assert_eq!(
        fs::read(out.join("concatenated")).unwrap(),
        b"part one\npart two\n"
    );
    let last_crc_byte = members.len() - 8;
    members[last_crc_byte] ^= 1;
    fs::write(&archive, members).unwrap();
    assert!(test(&archive).is_err());
}

#[test]
fn empty_tar_and_explicit_unsupported_entries() {
    let dir = tempfile::tempdir().unwrap();
    let raw = dir.path().join("empty.tar");
    let builder = tar::Builder::new(fs::File::create(&raw).unwrap());
    builder.into_inner().unwrap();
    assert!(inspect(&raw).unwrap().entries.is_empty());
    assert_eq!(test(&raw).unwrap(), 0);

    let link = dir.path().join("link.tar");
    let mut builder = tar::Builder::new(fs::File::create(&link).unwrap());
    let mut header = tar::Header::new_gnu();
    header.set_entry_type(tar::EntryType::Symlink);
    header.set_size(0);
    builder
        .append_link(&mut header, "alias", "regular.txt")
        .unwrap();
    builder.into_inner().unwrap();
    assert_eq!(
        inspect(&link).unwrap().entries[0].kind,
        seven_rust::EntryKind::Special
    );
    let out = dir.path().join("link-out");
    assert!(extract(&link, &out).is_err());
    assert!(!out.exists());
}

#[test]
fn cli_create_list_test_extract_for_tar_gzip() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("payload.txt"), b"cli round trip").unwrap();
    run_cli(root, &["create", "cli.tgz", "payload.txt"]);
    let listed = run_cli(root, &["list", "cli.tgz"]);
    assert!(listed.contains("TAR.GZ") && listed.contains("payload.txt"));
    run_cli(root, &["test", "cli.tgz"]);
    run_cli(root, &["extract", "cli.tgz", "out"]);
    assert_eq!(
        fs::read(root.join("out/payload.txt")).unwrap(),
        b"cli round trip"
    );
}

fn run_cli(root: &Path, args: &[&str]) -> String {
    let result = Command::new(env!("CARGO_BIN_EXE_seven-rust"))
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{:?}: {}",
        args,
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap()
}
