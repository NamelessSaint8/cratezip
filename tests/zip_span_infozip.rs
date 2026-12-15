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
