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
        let listed = phase2::cli(root, &["list", name], None);
        phase2::pass(&listed, "classic list");
        assert!(phase2::has_text(&listed, "3 volume(s)"));
        let out = format!("output-{n}");
        assert_eq!(cratezip::extract(&selected, &root.join(&out)).unwrap(), 1);
        assert_eq!(
            fs::read(root.join(&out).join("payload.bin")).unwrap(),
            bytes
        );
        let cli_out = format!("cli-{n}");
        phase2::pass(
            &phase2::cli(root, &["extract", name, &cli_out], None),
            "classic extract",
        );
        assert_eq!(
            fs::read(root.join(&cli_out).join("payload.bin")).unwrap(),
            bytes
        );
    }
    for (name, original) in VOLUMES {
        assert_eq!(fs::read(root.join(name)).unwrap(), original);
    }
}

#[test]
fn classic_span_invalid_volume_rolls_back_extraction() {
    for (disk, length) in [
        ("span.z01", None),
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
        let cli = phase2::cli(root, &["extract", "span.z02", "must-not-publish"], None);
        assert!(!cli.status.success(), "{disk}");
        assert!(!output.exists());
        phase2::no_staging(root);
    }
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
        let listed = cli(root, &["list", name], None);
        pass(&listed, "classic list");
        assert!(has_text(&listed, "3 volume(s)"));
        pass(&cli(root, &["test", name], None), "classic test");
        let output = format!("classic-{index}-out");
        pass(
            &cli(root, &["extract", name, &output], None),
            "classic extract",
        );
        assert_eq!(
            fs::read(root.join(output).join("payload.bin")).unwrap(),
            content
        );
        receipt.push_str(&format!(
            "case_id=VOL-CLASSIC-{index} status=pass producer=infozip-3.0 selected={name} payload_sha256={}\n",
            digest(&content),
        ));
    }

    for failure in ["missing", "truncated", "occupied"] {
        fs::create_dir(root.join(failure)).unwrap();
        for name in names {
            if failure == "missing" && name == "span.z01" {
                continue;
            }
            let mut bytes = fs::read(root.join(name)).unwrap();
            if failure == "truncated" && name == "span.zip" {
                bytes.pop().unwrap();
            }
            fs::write(root.join(failure).join(name), bytes).unwrap();
        }
        let output = format!("{failure}-out");
        if failure == "occupied" {
            fs::create_dir(root.join(&output)).unwrap();
            fs::write(root.join(&output).join("sentinel"), b"keep").unwrap();
        }
        let selected = format!("{failure}/span.z02");
        let result = cli(root, &["extract", &selected, &output], None);
        assert!(!result.status.success(), "{failure}");
        if failure == "occupied" {
            assert_eq!(
                fs::read(root.join(&output).join("sentinel")).unwrap(),
                b"keep"
            );
            assert_eq!(fs::read_dir(root.join(&output)).unwrap().count(), 1);
        } else {
            assert!(!root.join(&output).exists());
        }
        no_staging(root);
        receipt.push_str(&format!(
            "case_id=VOL-CLASSIC-{failure} status=pass no_output_published=true\n"
        ));
    }
    assert_eq!(names.map(|name| file_hash(&root.join(name))), before);
    receipt.push_str("case_id=VOL-CLASSIC-ZIP64-READ status=unsupported\n");
    receipt.push_str("case_id=VOL-CLASSIC-WRITE status=unsupported\n");
    record(&receipt);
}
