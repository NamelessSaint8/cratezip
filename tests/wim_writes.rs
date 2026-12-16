use std::{fs, path::Path, process::Command};

fn cli(arguments: &[&str], directory: &Path) {
    let result = Command::new(env!("CARGO_BIN_EXE_cratezip"))
        .args(arguments)
        .current_dir(directory)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{arguments:?}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn wim_create_and_edit_preserve_the_expected_tree() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    fs::create_dir_all(root.join("tree/empty")).unwrap();
    fs::write(root.join("tree/é.txt"), b"shared payload").unwrap();
    fs::write(root.join("tree/copy.txt"), b"shared payload").unwrap();
    fs::write(root.join("tree/zero.txt"), b"").unwrap();
    fs::write(root.join("new.txt"), b"new file").unwrap();
    fs::write(root.join("replacement.txt"), b"replacement").unwrap();

    cli(&["create", "image.wim", "tree"], root);
    cli(&["add", "image.wim", "new.txt"], root);
    cli(
        &["update", "image.wim", "tree/copy.txt", "replacement.txt"],
        root,
    );
    cli(
        &["rename", "image.wim", "tree/é.txt", "tree/日本語.txt"],
        root,
    );
    cli(&["delete", "image.wim", "tree/zero.txt"], root);
    cli(&["test", "image.wim"], root);
    cli(&["extract", "image.wim", "extracted"], root);

    assert_eq!(
        fs::read(root.join("extracted/new.txt")).unwrap(),
        b"new file"
    );
    assert_eq!(
        fs::read(root.join("extracted/tree/日本語.txt")).unwrap(),
        b"shared payload"
    );
    assert_eq!(
        fs::read(root.join("extracted/tree/copy.txt")).unwrap(),
        b"replacement"
    );
    assert!(root.join("extracted/tree/empty").is_dir());
    assert!(!root.join("extracted/tree/zero.txt").exists());
}

#[test]
fn failed_wim_edit_keeps_the_archive_bytes() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    fs::write(root.join("existing.txt"), b"original").unwrap();
    cli(&["create", "image.wim", "existing.txt"], root);
    let archive = root.join("image.wim");
    let original = fs::read(&archive).unwrap();

    let result = Command::new(env!("CARGO_BIN_EXE_cratezip"))
        .args(["rename", "image.wim", "existing.txt", "../outside.txt"])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert_eq!(fs::read(archive).unwrap(), original);
    assert_eq!(fs::read_dir(root).unwrap().count(), 2);
}
