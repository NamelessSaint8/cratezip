use seven_rust::{EntryKind, Format, create, extract, extract_here, inspect, test};
use std::fs;
use std::process::Command;

#[test]
fn round_trip_both_formats() {
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("source files");
    fs::create_dir_all(input.join("empty folder")).unwrap();
    let bytes = b"LZMA2 and Deflate archive tests.".repeat(10_000);
    fs::write(input.join("résumé.txt"), &bytes).unwrap();
    fs::write(input.join("empty.txt"), []).unwrap();

    for (extension, format) in [("7z", Format::SevenZip), ("zip", Format::Zip)] {
        let file = temp.path().join(format!("archive.{extension}"));
        assert_eq!(create(std::slice::from_ref(&input), &file).unwrap(), 4);
        let info = inspect(&file).unwrap();
        assert_eq!(info.format, format);
        assert!(
            info.entries
                .iter()
                .any(|entry| entry.kind == EntryKind::Directory)
        );
        assert_eq!(test(&file).unwrap(), 4);
        let output = temp.path().join(format!("{extension}-output"));
        assert_eq!(extract(&file, &output).unwrap(), 4);
        let restored = output.join("source files");
        assert_eq!(fs::read(restored.join("résumé.txt")).unwrap(), bytes);
        assert!(restored.join("empty folder").is_dir());
        assert_eq!(fs::metadata(restored.join("empty.txt")).unwrap().len(), 0);
        assert!(extract(&file, &output).is_err());
        assert!(create(std::slice::from_ref(&input), &file).is_err());
    }
}

#[test]
fn extracts_numbered_archives_and_detects_a_gap() {
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("payload.txt");
    let data = b"Research archive\n".repeat(2_000);
    fs::write(&input, &data).unwrap();

    for extension in ["zip", "7z"] {
        let folder_name = format!("{extension} split archive.nup");
        let file = temp.path().join(format!("{folder_name}.{extension}"));
        create(std::slice::from_ref(&input), &file).unwrap();
        let archive = fs::read(&file).unwrap();
        let parts: Vec<_> = archive
            .chunks(19)
            .enumerate()
            .map(|(index, chunk)| {
                let part = file.with_added_extension(format!("{:03}", index + 1));
                fs::write(&part, chunk).unwrap();
                part
            })
            .collect();
        assert_eq!(inspect(&parts[1]).unwrap().volumes, parts.len());
        let (output, count) = extract_here(&parts[1]).unwrap();
        assert_eq!(output, temp.path().join(&folder_name));
        assert_eq!(count, 1);
        assert_eq!(fs::read(output.join("payload.txt")).unwrap(), data);

        let occupied = temp.path().join(format!("{folder_name} 2"));
        fs::write(&occupied, b"existing file").unwrap();
        let (second_output, count) = extract_here(&parts[0]).unwrap();
        assert_eq!(second_output, temp.path().join(format!("{folder_name} 3")));
        assert_eq!(count, 1);
        assert_eq!(fs::read(second_output.join("payload.txt")).unwrap(), data);
        assert_eq!(fs::read(occupied).unwrap(), b"existing file");

        let command = Command::new(env!("CARGO_BIN_EXE_seven-rust"))
            .arg("extract-here")
            .arg(&parts[1])
            .output()
            .unwrap();
        assert!(
            command.status.success(),
            "{}",
            String::from_utf8_lossy(&command.stderr)
        );
        let cli_output = temp.path().join(format!("{folder_name} 4"));
        assert_eq!(fs::read(cli_output.join("payload.txt")).unwrap(), data);

        fs::remove_file(&parts[2]).unwrap();
        let failed = temp.path().join(format!("{extension}-incomplete"));
        let error = extract(&parts[0], &failed).unwrap_err();
        assert!(error.to_string().contains("Missing volume 003"));
        assert!(!failed.exists());
    }
}

#[test]
fn extracts_a_7z_archive_with_only_empty_entries() {
    let temp = tempfile::tempdir().unwrap();
    let empty_file = temp.path().join("empty");
    let empty_directory = temp.path().join("empty_dir");
    fs::write(&empty_file, []).unwrap();
    fs::create_dir(&empty_directory).unwrap();

    let archive = temp.path().join("empty.7z");
    create(&[empty_file, empty_directory], &archive).unwrap();
    assert_eq!(test(&archive).unwrap(), 2);
    let output = temp.path().join("output");
    extract(&archive, &output).unwrap();
    assert!(output.join("empty").is_file());
    assert!(output.join("empty_dir").is_dir());
}

#[test]
fn protected_zip_single_and_multipart() {
    for bytes in [
        include_bytes!("fixtures/zipcrypto.zip").as_slice(),
        include_bytes!("fixtures/aes256.zip").as_slice(),
    ] {
        verify_protected_zip(bytes);
    }
}

fn verify_protected_zip(bytes: &[u8]) {
    let temp = tempfile::tempdir().unwrap();
    let single = temp.path().join("protected.zip");
    fs::write(&single, bytes).unwrap();
    let parts: Vec<_> = bytes
        .chunks(43)
        .enumerate()
        .map(|(i, chunk)| {
            let part = temp.path().join(format!("split.zip.{:03}", i + 1));
            fs::write(&part, chunk).unwrap();
            part
        })
        .collect();
    for archive in [&single, &parts[1]] {
        assert!(inspect(archive).unwrap().password_protected);
        let expected = seven_rust::suggested_destination(archive).unwrap();
        assert!(seven_rust::extract_here_with_password(archive, None).is_err());
        assert!(seven_rust::extract_here_with_password(archive, Some(b"wrong")).is_err());
        assert!(
            !expected.exists(),
            "failed decryption published a directory"
        );
        assert!(!fs::read_dir(temp.path()).unwrap().any(|entry| {
            entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".seven-extract-")
        }));
        let mut child = Command::new(env!("CARGO_BIN_EXE_seven-rust"))
            .args(["extract-here", "--password-stdin"])
            .arg(archive)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        use std::io::Write;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"seven-fixture-password\n")
            .unwrap();
        let result = child.wait_with_output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(
            fs::read(expected.join("payload.txt")).unwrap(),
            b"Seven encrypted ZIP fixture\n"
        );
        assert_eq!(
            seven_rust::test_with_password(archive, Some(b"seven-fixture-password")).unwrap(),
            1
        );
    }
}

#[test]
fn encrypted_zip_rejects_a_modified_authentication_tag() {
    let temp = tempfile::tempdir().unwrap();
    let archive = temp.path().join("tampered.zip");
    let mut bytes = include_bytes!("fixtures/aes256.zip").to_vec();
    let (start, size) = {
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(&bytes)).unwrap();
        let file = zip.by_index_raw(0).unwrap();
        (
            file.data_start().expect("packed data offset") as usize,
            file.compressed_size() as usize,
        )
    };
    // WinZip AES puts its authentication code at the end of the packed member.
    bytes[start + size - 1] ^= 1;
    fs::write(&archive, bytes).unwrap();
    assert!(seven_rust::test_with_password(&archive, Some(b"seven-fixture-password")).is_err());
    assert!(
        seven_rust::extract_here_with_password(&archive, Some(b"seven-fixture-password")).is_err()
    );
    assert!(!temp.path().join("tampered").exists());
}
