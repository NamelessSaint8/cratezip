use std::{fs, path::Path, process::Command};

const TWO_IMAGES: &[u8] = include_bytes!("fixtures/wim/two-images.wim");

fn run_cli(arguments: &[&str], directory: &Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_cratezip"))
        .args(arguments)
        .current_dir(directory)
        .output()
        .unwrap()
}

fn cli(arguments: &[&str], directory: &Path) {
    let result = run_cli(arguments, directory);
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

    let result = run_cli(
        &["rename", "image.wim", "existing.txt", "../outside.txt"],
        root,
    );
    assert!(!result.status.success());
    assert_eq!(fs::read(archive).unwrap(), original);
    assert_eq!(fs::read_dir(root).unwrap().count(), 2);
}

#[test]
fn multi_image_wim_edits_preserve_both_trees_and_boot_index() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let archive = root.join("multi.wim");
    fs::write(&archive, TWO_IMAGES).unwrap();
    fs::create_dir_all(root.join("2/nested")).unwrap();
    fs::write(root.join("2/nested/added.txt"), b"added").unwrap();
    fs::write(root.join("replacement.txt"), b"replacement").unwrap();

    cli(&["a", "multi.wim", "2/nested/added.txt"], root);
    cli(
        &["update", "multi.wim", "2/same.txt", "replacement.txt"],
        root,
    );
    cli(&["rn", "multi.wim", "2/same.txt", "2/renamed.txt"], root);
    cli(&["d", "multi.wim", "2/remove.txt"], root);
    cli(&["test", "multi.wim"], root);
    cli(&["extract", "multi.wim", "extracted"], root);

    let output = root.join("extracted");
    assert_eq!(fs::read(output.join("1/same.txt")).unwrap(), b"first\n");
    assert!(output.join("1/empty").is_dir());
    assert_eq!(
        fs::read(output.join("2/renamed.txt")).unwrap(),
        b"replacement"
    );
    assert_eq!(
        fs::read(output.join("2/nested/added.txt")).unwrap(),
        b"added"
    );
    assert!(!output.join("2/remove.txt").exists());
    assert!(!output.join("2/same.txt").exists());
    let shared = b"shared compressed payload\n".repeat(4096);
    assert_eq!(fs::read(output.join("1/shared.txt")).unwrap(), shared);
    assert_eq!(fs::read(output.join("2/shared.txt")).unwrap(), shared);

    let bytes = fs::read(archive).unwrap();
    assert_eq!(&bytes[0x18..0x30], &TWO_IMAGES[0x18..0x30]);
    assert_eq!(&bytes[0x78..0x7c], &2u32.to_le_bytes());
    assert!(
        bytes.len() < shared.len() * 2,
        "shared WIM resource was copied twice"
    );
}

#[test]
fn invalid_multi_image_wim_edits_preserve_the_original() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let archive = root.join("multi.wim");
    fs::write(&archive, TWO_IMAGES).unwrap();
    fs::create_dir(root.join("3")).unwrap();
    fs::write(root.join("3/new.txt"), b"unknown image").unwrap();
    fs::write(root.join("unscoped.txt"), b"no image").unwrap();

    for arguments in [
        &["a", "multi.wim", "unscoped.txt"][..],
        &["a", "multi.wim", "3/new.txt"],
        &["delete", "--recursive", "multi.wim", "2"],
        &["rename", "multi.wim", "2/same.txt", "1/crossed.txt"],
    ] {
        let result = run_cli(arguments, root);
        assert!(!result.status.success(), "{arguments:?}");
        assert_eq!(fs::read(&archive).unwrap(), TWO_IMAGES);
        assert_eq!(fs::read_dir(root).unwrap().count(), 3);
    }
}

#[test]
fn wim_image_switches_select_members_before_listing_and_extraction() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    fs::write(root.join("multi.wim"), TWO_IMAGES).unwrap();

    let listing = run_cli(&["l", "-ba", "-mim=2", "multi.wim"], root);
    assert!(listing.status.success());
    let listing = String::from_utf8(listing.stdout).unwrap();
    assert!(listing.contains("  same.txt") && listing.contains("  remove.txt"));
    assert!(!listing.contains("2/") && !listing.contains("empty"));
    let second = run_cli(&["x", "multi.wim", "-mim=2", "-so", "same.txt"], root);
    assert!(second.status.success());
    assert_eq!(second.stdout, b"second\n");
    cli(&["x", "multi.wim", "-mim=1", "-mis", "-oimage-one"], root);
    assert_eq!(
        fs::read(root.join("image-one/1/same.txt")).unwrap(),
        b"first\n"
    );
    assert!(!root.join("image-one/2").exists());
    cli(&["x", "multi.wim", "-mim=9", "-omissing"], root);
    assert!(!root.join("missing").exists());

    fs::write(root.join("seed.txt"), b"single").unwrap();
    cli(&["a", "single.wim", "-mim=1", "seed.txt"], root);
    cli(&["x", "single.wim", "-mis", "-osingle"], root);
    assert_eq!(fs::read(root.join("single/1/seed.txt")).unwrap(), b"single");
}

#[test]
fn wim_image_switches_scope_edits_and_protect_other_images() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let archive = root.join("multi.wim");
    fs::write(&archive, TWO_IMAGES).unwrap();
    fs::create_dir(root.join("2")).unwrap();
    fs::write(root.join("2/numbered.txt"), b"numbered addition").unwrap();
    fs::write(root.join("added.txt"), b"relative addition").unwrap();
    fs::write(root.join("same.txt"), b"relative replacement").unwrap();
    fs::File::options()
        .write(true)
        .open(root.join("same.txt"))
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_893_456_000))
        .unwrap();

    cli(&["a", "multi.wim", "-mim=2", "added.txt"], root);
    cli(
        &["a", "multi.wim", "-mim=2", "-mis", "2/numbered.txt"],
        root,
    );
    cli(&["u", "multi.wim", "-mim=2", "same.txt"], root);
    cli(
        &["rn", "multi.wim", "-mim=2", "same.txt", "renamed.txt"],
        root,
    );
    cli(&["d", "multi.wim", "-mim=2", "-mis", "2/remove.txt"], root);

    let before = fs::read(&archive).unwrap();
    for arguments in [
        &["a", "multi.wim", "-mim=3", "added.txt"][..],
        &["a", "multi.wim", "-mim=2", "-mis", "added.txt"],
        &[
            "rn",
            "multi.wim",
            "-mim=2",
            "-mis",
            "2/renamed.txt",
            "1/renamed.txt",
        ],
    ] {
        let result = run_cli(arguments, root);
        assert!(!result.status.success(), "{arguments:?}");
        assert_eq!(fs::read(&archive).unwrap(), before);
    }
    assert_eq!(&before[0x78..0x7c], &2u32.to_le_bytes());
    cli(&["extract", "multi.wim", "out"], root);
    for (member, expected) in [
        ("1/same.txt", b"first\n".as_slice()),
        ("2/added.txt", b"relative addition"),
        ("2/numbered.txt", b"numbered addition"),
        ("2/renamed.txt", b"relative replacement"),
    ] {
        assert_eq!(fs::read(root.join("out").join(member)).unwrap(), expected);
    }
    assert!(!root.join("out/2/remove.txt").exists());
    assert!(!root.join("out/1/added.txt").exists());
}
