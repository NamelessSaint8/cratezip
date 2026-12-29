use std::{fs, path::Path};

const VOLUMES: [(&str, &[u8]); 3] = [
    ("span.z01", include_bytes!("fixtures/zip_span/span.z01")),
    ("span.z02", include_bytes!("fixtures/zip_span/span.z02")),
    ("span.zip", include_bytes!("fixtures/zip_span/span.zip")),
];

fn write_span(root: &Path) {
    for (name, bytes) in VOLUMES {
        fs::write(root.join(name), bytes).unwrap();
    }
}

#[test]
fn infozip_physical_volumes_extract_from_first_later_and_final_disk() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    write_span(root);
    let bytes: Vec<u8> = (0..131_200).map(|n| (n % 251) as u8).collect();
    for (n, (name, _)) in VOLUMES.into_iter().enumerate() {
        let selected = root.join(name);
        let info = cratezip::inspect(&selected).unwrap();
        assert_eq!(info.format, cratezip::Format::Zip);
        assert_eq!(info.volumes, 3);
        assert_eq!(info.entries.len(), 1);
        assert_eq!(info.entries[0].name, "payload.bin");
        assert_eq!(cratezip::test(&selected).unwrap(), 1);
        let out = format!("output-{n}");
        assert_eq!(cratezip::extract(&selected, &root.join(&out)).unwrap(), 1);
        assert_eq!(
            fs::read(root.join(&out).join("payload.bin")).unwrap(),
            bytes
        );
        let cli_out = format!("cli-{n}");
        check_cli_span(root, name, &cli_out, &bytes);
    }
    for (name, original) in VOLUMES {
        assert_eq!(fs::read(root.join(name)).unwrap(), original);
    }
}

#[test]
fn classic_span_accepts_uppercase_volume_suffixes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for (name, bytes) in VOLUMES {
        let (_, suffix) = name.rsplit_once('.').unwrap();
        let path = root.join(format!("span.{}", suffix.to_ascii_uppercase()));
        fs::write(path, bytes).unwrap();
    }
    for name in ["span.Z01", "span.Z02", "span.ZIP"] {
        let selected = root.join(name);
        assert_eq!(cratezip::inspect(&selected).unwrap().volumes, 3);
        assert_eq!(cratezip::test(&selected).unwrap(), 1);
    }
    let output = root.join("out");
    assert_eq!(
        cratezip::extract(&root.join("span.Z02"), &output).unwrap(),
        1
    );
    let expected: Vec<u8> = (0..131_200).map(|n| (n % 251) as u8).collect();
    assert_eq!(fs::read(output.join("payload.bin")).unwrap(), expected);
}

#[test]
fn classic_span_discovery_ignores_unrelated_names_and_rejects_duplicate_disks() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    write_span(root);
    for name in ["span.z00", "span.z12345", "span.other.z01", "span.001"] {
        fs::write(root.join(name), b"unrelated").unwrap();
    }
    let selected = root.join("span.z02");
    assert_eq!(cratezip::inspect(&selected).unwrap().volumes, 3);
    fs::copy(root.join("span.z01"), root.join("span.z001")).unwrap();
    assert_eq!(
        cratezip::inspect(&selected).err().unwrap().to_string(),
        "Duplicate ZIP disk 1"
    );
    let destination = root.join("not-published");
    assert!(cratezip::extract(&selected, &destination).is_err());
    assert!(!destination.exists());
}

#[test]
fn classic_span_invalid_volume_rolls_back_extraction() {
    for (disk, length) in [
        ("span.z01", None),
        ("span.z01", Some(0)),
        ("span.z02", Some(64)),
        ("span.zip", Some(251)),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        write_span(root);
        let path = root.join(disk);
        match length {
            Some(length) => fs::File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_len(length)
                .unwrap(),
            None => fs::remove_file(path).unwrap(),
        }
        let output = root.join("must-not-publish");
        assert!(
            cratezip::extract(&root.join("span.z02"), &output).is_err(),
            "{disk}"
        );
        check_cli_span_failure(root, "span.z02", "must-not-publish", None);
    }
}

#[test]
fn classic_span_reports_missing_final_and_numbered_disks() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    write_span(root);
    fs::remove_file(root.join("span.zip")).unwrap();
    assert_eq!(
        span_rejection(root, Path::new("span.z02")),
        "Expected one final .zip disk for span"
    );

    write_span(root);
    fs::remove_file(root.join("span.z02")).unwrap();
    assert_eq!(
        span_rejection(root, Path::new("span.z02")),
        "Selected ZIP disk does not exist"
    );
    assert_eq!(
        span_rejection(root, Path::new("span.z01")),
        "Missing ZIP disk .z02"
    );
}

#[test]
fn classic_span_validates_final_disk_directory_metadata() {
    // The fixture has no ZIP archive comment.
    let end = VOLUMES[2].1.len() - 22;
    for (offset, value, expected) in [
        (6, 3, "Invalid classic ZIP disk metadata"),
        (10, 0, "ZIP central directory entry count does not match"),
        (10, 2, "Truncated ZIP directory"),
        (10, u16::MAX, "Spanned ZIP64 is not supported"),
    ] {
        assert_eq!(
            final_disk_rejection(&[(end + offset, &value.to_le_bytes())]),
            expected
        );
    }
    assert_eq!(
        final_disk_rejection(&[(end + 4, &[1, 0, 1, 0])]),
        "Selected part is outside the ZIP disk set"
    );
    assert_eq!(
        final_disk_rejection(&[(end + 12, &0u32.to_le_bytes())]),
        "Unexpected classic ZIP central directory layout"
    );
}

#[test]
fn classic_span_validates_member_disk_and_local_header_offset() {
    let central = VOLUMES[2]
        .1
        .windows(4)
        .rposition(|bytes| bytes == b"PK\x01\x02")
        .unwrap();
    let first_disk_len = VOLUMES[0].1.len() as u32;
    for (offset, expected) in [
        (first_disk_len, "ZIP entry offset is outside its disk"),
        (5, "ZIP disk or member offset does not match"),
    ] {
        assert_eq!(
            final_disk_rejection(&[(central + 42, &offset.to_le_bytes())]),
            expected
        );
    }
    assert_eq!(
        final_disk_rejection(&[(central + 34, &u16::MAX.to_le_bytes())]),
        "Spanned ZIP64 is not supported"
    );
    assert_eq!(
        final_disk_rejection(&[
            (central + 34, &2u16.to_le_bytes()),
            (central + 42, &(central as u32).to_le_bytes()),
        ]),
        "ZIP local header is outside the data area"
    );
}

fn final_disk_rejection(changes: &[(usize, &[u8])]) -> String {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    write_span(root);
    let (name, original) = VOLUMES[2];
    let mut bytes = original.to_vec();
    for &(offset, replacement) in changes {
        bytes[offset..offset + replacement.len()].copy_from_slice(replacement);
    }
    fs::write(root.join(name), bytes).unwrap();
    span_rejection(root, Path::new("span.z02"))
}

fn span_rejection(root: &Path, selected: &Path) -> String {
    let result = cratezip::inspect(&root.join(selected));
    let error = result.err().expect("malformed span was accepted");
    check_cli_span_failure(root, selected.to_str().unwrap(), "must-not-publish", None);
    error.to_string()
}

#[test]
fn classic_span_occupied_destination_is_preserved() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    write_span(root);
    let output = root.join("occupied");
    fs::create_dir(&output).unwrap();
    fs::write(output.join("keep"), b"sentinel").unwrap();
    assert!(cratezip::extract(&root.join("span.zip"), &output).is_err());
    assert_eq!(fs::read(output.join("keep")).unwrap(), b"sentinel");
    assert_eq!(fs::read_dir(output).unwrap().count(), 1);
    check_cli_span_failure(root, "span.zip", "occupied", Some(("keep", b"sentinel")));
}

fn check_cli_span(root: &Path, name: &str, output: &str, content: &[u8]) {
    let listed = phase2::cli(root, &["list", name], None);
    phase2::pass(&listed, "classic list");
    assert!(phase2::has_text(&listed, "3 volume(s)"));
    phase2::pass(&phase2::cli(root, &["test", name], None), "classic test");
    phase2::pass(
        &phase2::cli(root, &["extract", name, output], None),
        "classic extract",
    );
    assert_eq!(
        fs::read(root.join(output).join("payload.bin")).unwrap(),
        content
    );
}

fn check_cli_span_failure(
    root: &Path,
    selected: &str,
    output: &str,
    occupied: Option<(&str, &[u8])>,
) {
    let result = phase2::cli(root, &["extract", selected, output], None);
    assert!(!result.status.success(), "{selected}");
    let destination = root.join(output);
    if let Some((name, bytes)) = occupied {
        assert_eq!(fs::read(destination.join(name)).unwrap(), bytes);
        assert_eq!(fs::read_dir(&destination).unwrap().count(), 1);
    } else {
        assert!(!destination.exists());
    }
    phase2::no_staging(root);
}

#[path = "support/phase2.rs"]
mod phase2;

#[test]
#[ignore = "Requires Info-ZIP 3.0"]
fn phase2_classic_span_oracle_acceptance() {
    use phase2::*;
    use std::path::{Path, PathBuf};

    let tool = std::env::var_os("CRATEZIP_REFERENCE_INFOZIP")
        .map_or_else(|| PathBuf::from("zip"), PathBuf::from);
    let version = run(&tool, Path::new("."), &["-v"], None);
    pass(&version, "Info-ZIP preflight");
    assert!(has_text(&version, "Zip 3.0"));

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let content = payload(180_000);
    let names = ["span.z01", "span.z02", "span.zip"];
    fs::write(root.join("payload.bin"), &content).unwrap();
    pass(
        &run(
            &tool,
            root,
            &["-q", "-0", "-s", "64k", "span.zip", "payload.bin"],
            None,
        ),
        "classic creation",
    );
    let before = names.map(|name| file_hash(&root.join(name)));
    let mut receipt = String::new();
    for (index, name) in names.into_iter().enumerate() {
        check_cli_span(root, name, &format!("classic-{index}-out"), &content);
        receipt.push_str(&format!(
            "case_id=VOL-CLASSIC-{index} status=pass producer=infozip-3.0 selected={name} payload_sha256={}\n",
            digest(&content),
        ));
    }

    for failure in ["missing", "truncated", "occupied"] {
        fs::create_dir(root.join(failure)).unwrap();
        for name in names {
            let mut bytes = fs::read(root.join(name)).unwrap();
            match (failure, name) {
                ("missing", "span.z01") => continue,
                ("truncated", "span.zip") => {
                    bytes.pop().unwrap();
                }
                _ => {}
            }
            fs::write(root.join(failure).join(name), bytes).unwrap();
        }
        let output = format!("{failure}-out");
        if failure == "occupied" {
            fs::create_dir(root.join(&output)).unwrap();
            fs::write(root.join(&output).join("sentinel"), b"keep").unwrap();
        }
        let selected = format!("{failure}/span.z02");
        let occupied = (failure == "occupied").then_some(("sentinel", b"keep".as_slice()));
        check_cli_span_failure(root, &selected, &output, occupied);
        receipt.push_str(&format!(
            "case_id=VOL-CLASSIC-{failure} status=pass no_output_published=true\n"
        ));
    }
    assert_eq!(names.map(|name| file_hash(&root.join(name))), before);
    receipt.push_str("case_id=VOL-CLASSIC-ZIP64-READ status=unsupported\n");
    receipt.push_str("case_id=VOL-CLASSIC-WRITE status=unsupported\n");
    record(&receipt);
}
