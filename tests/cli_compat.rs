use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn cli(directory: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_cratezip"))
        .current_dir(directory)
        .args(args)
        .output()
        .unwrap()
}

fn succeed(directory: &Path, args: &[&str]) -> String {
    let result = cli(directory, args);
    assert!(
        result.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap()
}

#[test]
fn short_commands_create_list_update_and_extract_with_native_paths() {
    let lab = tempfile::tempdir().unwrap();
    let path = lab.path();
    fs::create_dir(path.join("tree")).unwrap();
    fs::write(path.join("tree/é.txt"), b"first").unwrap();
    succeed(path, &["a", "sample", "-tzip", "tree"]);
    assert!(succeed(path, &["l", "-slt", "sample.zip"]).contains("Path = tree/é.txt"));
    fs::write(path.join("tree/é.txt"), b"modified").unwrap();
    succeed(path, &["u", "sample.zip", "tree"]);
    succeed(path, &["rn", "sample.zip", "tree/é.txt", "tree/日本語.txt"]);
    succeed(path, &["t", "sample.zip"]);
    succeed(path, &["x", "sample.zip", "-ooutput", "tree/日本語.txt"]);
    assert_eq!(
        fs::read(path.join("output/tree/日本語.txt")).unwrap(),
        b"modified"
    );
    succeed(path, &["e", "sample.zip", "-ooutput", "*.txt", "-r"]);
    assert_eq!(
        fs::read(path.join("output/日本語.txt")).unwrap(),
        b"modified"
    );
    succeed(path, &["e", "sample.zip", "tree/日本語.txt"]);
    assert_eq!(fs::read(path.join("日本語.txt")).unwrap(), b"modified");
    fs::write(path.join("日本語.txt"), b"occupied").unwrap();
    assert_eq!(
        cli(path, &["e", "sample.zip", "tree/日本語.txt"])
            .status
            .code(),
        Some(2)
    );
    assert_eq!(fs::read(path.join("日本語.txt")).unwrap(), b"occupied");
    succeed(path, &["d", "sample.zip", "tree/日本語.txt"]);
    assert!(!succeed(path, &["l", "sample.zip"]).contains("日本語.txt"));
    assert_eq!(cli(path, &["t", "missing.zip"]).status.code(), Some(2));
    assert_eq!(
        cli(path, &["t", "-unknown", "sample.zip"]).status.code(),
        Some(7)
    );
}

#[test]
fn hashes_match_7zip_26_06_for_all_advertised_algorithms() {
    let lab = tempfile::tempdir().unwrap();
    fs::write(lab.path().join("input"), b"New payload\n").unwrap();
    let digest = succeed(lab.path(), &["h", "-scrc*", "input"]);
    for value in [
        "2F0A95C2",
        "F227A6A8727B8554",
        "c6a1c61e4a1d85f3619e78a32a0bfddc5623216288ca7fa1b8e966e1ae61603c",
        "81ccff7f3780b5bedbcbfd7659050b2d990e062a",
        "24634f453cba126377dc77e5562c3997091e11740e70c7825ad8d3625b501534",
        "eafea844786c335e114361576fcd8342",
        "1573BC98678928BF",
        "19ac8c40890892c7adee20422f12683d27cb1f64c75b8fb08060b5d9d132bbe0a492f50e0b1cb88d7d5d86d7e6080f53",
        "0f67c6177600dbfad088cc3746e55e41f31c185e489168ab47929b8746defb28f23a7cb20a89d17d074271e50992cbde22168bad064bfbdbbb12eb474cbf423c",
        "451289cdc6b8fbd043d969bbf212020044eb79a096bae454cf6fef0c0cfb8a48",
    ] {
        assert!(
            digest.lines().any(|line| line.starts_with(value)),
            "Missing {value}"
        );
    }
}

#[test]
fn short_cli_creates_numbered_siblings_and_streams_selected_data() {
    let lab = tempfile::tempdir().unwrap();
    let path = lab.path();
    let payload: Vec<u8> = (0..2400_u32).map(|n| (n ^ (n >> 3)) as u8).collect();
    fs::write(path.join("payload.bin"), &payload).unwrap();
    succeed(
        path,
        &["a", "split", "-tzip", "-v1k", "-mx0", "payload.bin"],
    );
    assert!(path.join("split.zip.002").is_file());
    let result = cli(path, &["x", "-so", "split.zip.002", "payload.bin"]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(result.stdout, payload);
    assert_eq!(
        cli(
            path,
            &["a", "split", "-tzip", "-v1k", "-mx0", "payload.bin"]
        )
        .status
        .code(),
        Some(2)
    );
    fs::remove_file(path.join("split.zip.002")).unwrap();
    let failed = cli(path, &["x", "-so", "split.zip.001", "payload.bin"]);
    assert_eq!(failed.status.code(), Some(2));
    assert!(failed.stdout.is_empty());
}
