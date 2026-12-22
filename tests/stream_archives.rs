use cratezip::{
    ArchiveWriteOptions, CreateEncryption, Format, create, create_with_options, extract,
    extract_here, inspect, test,
};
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
fn supplied_password_does_not_change_plain_listing_or_allow_extraction() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("payload.txt");
    let data = b"synthetic stream payload";
    fs::write(&source, data).unwrap();
    let archive = root.path().join("payload.txt.gz");
    create(&[source], &archive).unwrap();

    let info = cratezip::inspect_with_password(&archive, Some(b"fixture")).unwrap();
    assert_eq!(info.format, Format::Gzip);
    assert_eq!(info.entries[0].size, data.len() as u64);
    let error = cratezip::test_with_password(&archive, Some(b"fixture")).unwrap_err();
    assert_eq!(
        error.to_string(),
        "This archive format does not use passwords"
    );

    let output = root.path().join("out");
    let error = cratezip::extract_with_password(&archive, &output, Some(b"fixture")).unwrap_err();
    assert_eq!(
        error.to_string(),
        "This archive format does not use passwords"
    );
    assert!(!output.exists());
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
fn stream_aliases_and_tar_codec_levels_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let input = root.join("payload.txt");
    let data = b"archive settings".repeat(32);
    fs::write(&input, &data).unwrap();
    for (suffix, format, level) in [
        ("TGZ", Format::TarGzip, Some(0)),
        ("tbz2", Format::TarBzip2, Some(1)),
        ("tbz", Format::TarBzip2, Some(9)),
        ("txz", Format::TarXz, Some(0)),
        ("tzst", Format::TarZstd, None),
        ("tlz", Format::TarLzip, None),
        ("gzip", Format::Gzip, Some(9)),
        ("bzip2", Format::Bzip2, Some(1)),
    ] {
        let archive = root.join(format!("archive.{suffix}"));
        let settings = ArchiveWriteOptions {
            level,
            ..Default::default()
        };
        assert_eq!(
            create_with_options(
                std::slice::from_ref(&input),
                &archive,
                CreateEncryption::None,
                settings
            )
            .unwrap(),
            1
        );
        let info = inspect(&archive).unwrap();
        assert_eq!(info.format, format);
        let out = root.join(format!("output-{suffix}"));
        assert_eq!(extract(&archive, &out).unwrap(), 1);
        assert_eq!(fs::read(out.join(&info.entries[0].name)).unwrap(), data);
    }
    for (suffix, level) in [
        ("tar.gz", 10),
        ("tar.bz2", 0),
        ("tar.xz", 10),
        ("tar.zst", 0),
        ("tar.lz", 0),
    ] {
        let archive = root.join(format!("invalid.{suffix}"));
        let settings = ArchiveWriteOptions {
            level: Some(level),
            ..Default::default()
        };
        assert!(
            create_with_options(
                std::slice::from_ref(&input),
                &archive,
                CreateEncryption::None,
                settings
            )
            .is_err()
        );
        assert!(!archive.exists());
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
fn tar_accepts_complete_zero_padding_and_rejects_invalid_tail_blocks() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = root.join("data.txt");
    let payload = b"padded TAR member";
    fs::write(&source, payload).unwrap();
    let archive = root.join("padded.tar");
    create(&[source], &archive).unwrap();
    let mut bytes = fs::read(&archive).unwrap();
    bytes.extend([0; 1024]);
    fs::write(&archive, &bytes).unwrap();
    assert_eq!(
        inspect(&archive).unwrap().entries[0].size,
        payload.len() as u64
    );
    assert_eq!(test(&archive).unwrap(), 1);
    let output = root.join("out");
    extract(&archive, &output).unwrap();
    assert_eq!(fs::read(output.join("data.txt")).unwrap(), payload);

    *bytes.last_mut().unwrap() = 1;
    fs::write(&archive, &bytes).unwrap();
    let invalid = root.join("invalid");
    assert_eq!(
        test(&archive).unwrap_err().to_string(),
        "Unexpected data after TAR end marker"
    );
    assert!(extract(&archive, &invalid).is_err());
    assert!(!invalid.exists());

    bytes.pop();
    fs::write(&archive, bytes).unwrap();
    assert!(test(&archive).is_err());
    assert!(extract(&archive, &invalid).is_err());
    assert!(!invalid.exists());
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
fn zstd_skippable_prefix_preserves_raw_and_tar_payload_detection() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let input = root.join("data.txt");
    let payload = b"skippable frame payload";
    fs::write(&input, payload).unwrap();
    for (name, format) in [
        ("data.txt.zst", Format::Zstd),
        ("bundle.tar.zst", Format::TarZstd),
    ] {
        let archive = root.join(name);
        create(std::slice::from_ref(&input), &archive).unwrap();
        let mut framed = vec![0x50, 0x2a, 0x4d, 0x18];
        framed.extend_from_slice(&4u32.to_le_bytes());
        framed.extend_from_slice(b"skip");
        framed.extend(fs::read(&archive).unwrap());
        fs::write(&archive, framed).unwrap();
        assert_eq!(inspect(&archive).unwrap().format, format);
        assert_eq!(test(&archive).unwrap(), 1);
        let output = root.join(format!("{name}-out"));
        assert_eq!(extract(&archive, &output).unwrap(), 1);
        assert_eq!(fs::read(output.join("data.txt")).unwrap(), payload);
    }
}

#[test]
fn legacy_lzma_reader_and_declared_tar_mismatch_are_preserved() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let payload = b"legacy LZMA data";
    let lzma = root.join("data.txt.lzma");
    let options = liblzma::stream::LzmaOptions::new_preset(3).unwrap();
    let stream = liblzma::stream::Stream::new_lzma_encoder(&options).unwrap();
    let mut writer = liblzma::write::XzEncoder::new_stream(Vec::new(), stream);
    writer.write_all(payload).unwrap();
    fs::write(&lzma, writer.finish().unwrap()).unwrap();
    assert_eq!(inspect(&lzma).unwrap().format, Format::Lzma);
    assert_eq!(test(&lzma).unwrap(), 1);
    let output = root.join("lzma-out");
    assert_eq!(extract(&lzma, &output).unwrap(), 1);
    assert_eq!(fs::read(output.join("data.txt")).unwrap(), payload);

    let hidden = root.join(".LZMA");
    fs::copy(&lzma, &hidden).unwrap();
    assert_eq!(inspect(&hidden).unwrap().format, Format::Lzma);
    assert_eq!(test(&hidden).unwrap(), 1);

    let raw = root.join("data.txt");
    fs::write(&raw, payload).unwrap();
    let gzip = root.join("data.gz");
    create(&[raw], &gzip).unwrap();
    let declared = root.join("data.tar.gz");
    fs::rename(gzip, &declared).unwrap();
    let rejected = root.join("rejected");
    assert!(inspect(&declared).is_err());
    assert!(test(&declared).is_err());
    assert!(extract(&declared, &rejected).is_err());
    assert!(!rejected.exists());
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
        cratezip::EntryKind::Special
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
    let result = Command::new(env!("CARGO_BIN_EXE_cratezip"))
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

#[test]
fn streamed_tar_listing_retains_mode_and_timestamp() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("metadata.tar");
    let file = fs::File::create(&archive).unwrap();
    let mut builder = tar::Builder::new(file);
    let mut header = tar::Header::new_gnu();
    header.set_mode(0o641);
    header.set_mtime(123_456);
    header.set_size(3);
    header.set_cksum();
    builder
        .append_data(&mut header, "payload", b"abc".as_slice())
        .unwrap();
    builder.into_inner().unwrap().sync_all().unwrap();

    let entries = inspect(&archive).unwrap().entries;
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, "payload");
    assert_eq!(entries[0].size, 3);
    assert_eq!(entries[0].metadata.mode, Some(0o641));
    assert!(matches!(
        entries[0].metadata.mtime,
        Some(cratezip::MemberTime::Unix(123_456))
    ));
}
