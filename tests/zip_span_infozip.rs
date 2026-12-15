use std::{fs, process::Command};

#[test]
fn infozip_physical_volumes_extract_from_first_later_and_final_disk() {
    // Info-ZIP is a test fixture producer, never a runtime dependency.
    if Command::new("zip").arg("-v").output().is_err() {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let bytes: Vec<u8> = (0..180_000).map(|n| (n % 251) as u8).collect();
    fs::write(root.join("payload.bin"), &bytes).unwrap();
    let status = Command::new("zip")
        .current_dir(root)
        .args(["-q", "-0", "-s", "64k", "span.zip", "payload.bin"])
        .status()
        .unwrap();
    assert!(status.success(), "Info-ZIP split fixture generation failed");
    let app = env!("CARGO_BIN_EXE_seven-rust");
    for (n, name) in ["span.z01", "span.z02", "span.zip"].into_iter().enumerate() {
        let output = Command::new(app)
            .current_dir(root)
            .args(["list", name])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("3 volume(s)"));
        let out = format!("output-{n}");
        let output = Command::new(app)
            .current_dir(root)
            .args(["extract", name, &out])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            fs::read(root.join(&out).join("payload.bin")).unwrap(),
            bytes
        );
    }
    fs::remove_file(root.join("span.z01")).unwrap();
    let output = Command::new(app)
        .current_dir(root)
        .args(["extract", "span.z02", "must-not-publish"])
        .output()
        .unwrap();
    assert!(!output.status.success() && !root.join("must-not-publish").exists());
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
