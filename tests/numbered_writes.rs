use seven_rust::{CreateEncryption, create_numbered, extract_with_password, inspect};
use std::{fs, process::Command};

#[test]
fn creates_complete_numbered_sets_and_can_open_later_volumes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut state = 28571u32;
    let bytes: Vec<_> = (0..8192)
        .map(|_| {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            (state >> 24) as u8
        })
        .collect();
    let source = root.join("source");
    fs::write(&source, &bytes).unwrap();
    for (name, hide_names) in [("input.7z", true), ("input.zip", false)] {
        let output = root.join(format!("{name}.parts"));
        let pass = b"synthetic volume pass";
        let encryption = CreateEncryption::Password {
            password: pass,
            hide_names,
        };
        let (count, volumes) =
            create_numbered(&[source.clone()], &output, name, 1500, encryption).unwrap();
        assert_eq!(count, 1);
        assert!(volumes > 2);
        assert_eq!(fs::read_dir(&output).unwrap().count(), volumes);
        assert!(create_numbered(&[source.clone()], &output, name, 1500, encryption).is_err());
        if let Ok(tool) = std::env::var("CRATEZIP_REFERENCE_7ZZ") {
            let first = output.join(format!("{name}.001"));
            let result = Command::new(tool)
                .args(["t", "-psynthetic volume pass"])
                .arg(first)
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
        }
        let later = output.join(format!("{name}.002"));
        assert_eq!(inspect(&later).unwrap().volumes, volumes);
        let extracted = root.join(format!("{name}-out"));
        assert!(extract_with_password(&later, &extracted, Some(b"wrong")).is_err());
        assert!(!extracted.exists());
        extract_with_password(&later, &extracted, Some(pass)).unwrap();
        assert_eq!(fs::read(extracted.join("source")).unwrap(), bytes);
    }
    let missing = root.join("not-created");
    assert!(create_numbered(&[source], &missing, "any.7z", 1, CreateEncryption::None).is_err());
    assert!(!missing.exists());
}

#[test]
fn cli_accepts_a_private_password_for_numbered_writes() {
    use std::io::Write;
    use std::process::Stdio;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(root.join("source.txt"), b"private fixture").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_seven-rust"))
        .current_dir(root)
        .args([
            "create-split",
            "--password-stdin",
            "--encrypt-names",
            "parts",
            "output.7z",
            "1024",
            "source.txt",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"fixture password\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let first = root.join("parts/output.7z.001");
    assert!(inspect(&first).unwrap().entries.is_empty());
    assert_eq!(
        seven_rust::test_with_password(&first, Some(b"fixture password")).unwrap(),
        1
    );
}
