use std::{fs, path::Path, process::Command};

const TWO_IMAGES: &[u8] = include_bytes!("fixtures/wim/two-images.wim");
const EXTENDED: &[u8] = include_bytes!("fixtures/wim/extended.wim");

fn assert_contents(root: &Path, files: &[(&str, &[u8])]) {
    for (name, expected) in files {
        assert_eq!(fs::read(root.join(name)).unwrap(), *expected, "{name}");
    }
}

fn assert_absent(root: &Path, files: &[&str]) {
    for name in files {
        assert!(!root.join(name).exists(), "{name}");
    }
}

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

fn assert_cli_error(arguments: &[&str], directory: &Path, message: &str) {
    let result = run_cli(arguments, directory);
    let error = String::from_utf8_lossy(&result.stderr);
    assert!(
        !result.status.success() && error.contains(message),
        "{arguments:?}: {error}"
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

    assert_contents(
        root,
        &[
            ("extracted/new.txt", b"new file"),
            ("extracted/tree/日本語.txt", b"shared payload"),
            ("extracted/tree/copy.txt", b"replacement"),
        ],
    );
    assert!(root.join("extracted/tree/empty").is_dir());
    assert!(!root.join("extracted/tree/zero.txt").exists());
}

#[test]
fn older_wim_updates_preserve_archive_bytes() {
    use std::time::{Duration, UNIX_EPOCH};

    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let input = root.join("file.txt");
    let archive = root.join("image.wim");
    let write_at = |bytes: &[u8], seconds| {
        fs::write(&input, bytes).unwrap();
        fs::OpenOptions::new()
            .write(true)
            .open(&input)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(seconds))
            .unwrap();
    };
    write_at(b"original", 1_700_000_000);
    cli(&["create", "image.wim", "file.txt"], root);
    let original = fs::read(&archive).unwrap();
    write_at(b"older data", 1_600_000_000);
    cli(&["u", "image.wim", "file.txt"], root);
    assert_eq!(fs::read(&archive).unwrap(), original);
    write_at(b"newer data", 1_800_000_000);
    cli(&["u", "image.wim", "file.txt"], root);
    cli(&["extract", "image.wim", "updated"], root);
    assert_contents(root, &[("updated/file.txt", b"newer data")]);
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
fn uneditable_wim_headers_preserve_the_original_archive() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let archive = root.join("uneditable.wim");
    let flags = u32::from_le_bytes(TWO_IMAGES[0x10..0x14].try_into().unwrap());
    for (offset, value, message) in [
        (
            0x28,
            0x0002_0001, // Part one of two.
            "Editing requires a single-file WIM 1.13 archive",
        ),
        (0x10, flags | 0x04, "This WIM is read-only"),
        (0x10, flags | 0x40, "an update is in progress"),
        (0x78, 3, "Invalid WIM boot index"),
        (0x2c, 1025, "WIM contains too many images to edit"),
    ] {
        let mut bytes = TWO_IMAGES.to_vec();
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        fs::write(&archive, &bytes).unwrap();
        assert_cli_error(
            &["rename", "uneditable.wim", "1/same.txt", "1/renamed.txt"],
            root,
            message,
        );
        assert_eq!(fs::read(&archive).unwrap(), bytes);
        assert_eq!(fs::read_dir(root).unwrap().count(), 1);
    }
}

#[test]
fn unsupported_wim_member_edits_preserve_the_original_archive() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(root.join("extended.wim"), EXTENDED).unwrap();
    fs::write(root.join("replacement.txt"), b"replacement").unwrap();
    let deep_name = format!("{}renamed.txt", "folder/".repeat(129));
    for (args, message) in [
        (
            ["rename", "extended.wim", "regular.txt", &deep_name],
            "Unsupported WIM member path",
        ),
        (
            ["update", "extended.wim", "link.txt", "replacement.txt"],
            "Replacing a WIM reparse point is unsupported",
        ),
    ] {
        assert_cli_error(&args, root, message);
        assert_contents(root, &[("extended.wim", EXTENDED)]);
        assert_eq!(fs::read_dir(root).unwrap().count(), 2);
    }
}

#[test]
fn invalid_numbered_wim_sources_do_not_publish_an_archive() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir(root.join("1")).unwrap();
    fs::write(root.join("1/file.txt"), b"numbered source").unwrap();
    fs::write(root.join("2"), b"a file instead of an image directory").unwrap();
    for (args, message) in [
        (
            &["a", "invalid.wim", "-mim=1025", "2"][..],
            "WIM image number exceeds the write limit",
        ),
        (
            &["a", "invalid.wim", "-mim=2", "-mis", "1/file.txt"],
            "Edit paths must stay in the selected WIM image",
        ),
        (
            &["a", "invalid.wim", "-mis", "2"],
            "A numbered WIM image root must be a directory",
        ),
    ] {
        assert_cli_error(args, root, message);
        assert_absent(root, &["invalid.wim"]);
    }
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
    let shared = b"shared compressed payload\n".repeat(4096);
    assert_contents(
        &output,
        &[
            ("1/same.txt", b"first\n"),
            ("2/renamed.txt", b"replacement"),
            ("2/nested/added.txt", b"added"),
            ("1/shared.txt", &shared),
            ("2/shared.txt", &shared),
        ],
    );
    assert!(output.join("1/empty").is_dir());
    assert_absent(&output, &["2/remove.txt", "2/same.txt"]);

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
    fs::create_dir(root.join("1025")).unwrap();
    fs::write(root.join("1025/new.txt"), b"image number exceeds the limit").unwrap();
    fs::write(root.join("unscoped.txt"), b"no image").unwrap();

    for arguments in [
        &["a", "multi.wim", "unscoped.txt"][..],
        &["a", "multi.wim", "1025/new.txt"],
        &["rename", "multi.wim", "2", "7"],
        &["rename", "multi.wim", "2/same.txt", "1/same.txt"],
        &["rename", "multi.wim", "2/same.txt", "1025/crossed.txt"],
    ] {
        let result = run_cli(arguments, root);
        assert!(!result.status.success(), "{arguments:?}");
        assert_eq!(fs::read(&archive).unwrap(), TWO_IMAGES);
        assert_eq!(fs::read_dir(root).unwrap().count(), 3);
    }
}

#[test]
fn numbered_wim_rename_moves_members_between_images() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    fs::write(root.join("multi.wim"), TWO_IMAGES).unwrap();
    cli(
        &["rn", "multi.wim", "-mis", "2/same.txt", "1/moved.txt"],
        root,
    );
    cli(
        &["rn", "multi.wim", "-mis", "1/empty", "3/tree/empty"],
        root,
    );
    cli(&["x", "multi.wim", "-mis", "-ooutput"], root);
    assert_eq!(
        fs::read(root.join("output/1/moved.txt")).unwrap(),
        b"second\n"
    );
    assert_absent(root, &["output/2/same.txt", "output/1/empty"]);
    assert!(root.join("output/3/tree/empty").is_dir());
    let bytes = fs::read(root.join("multi.wim")).unwrap();
    assert_eq!(&bytes[0x78..0x7c], &2u32.to_le_bytes());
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
    let max_selector = format!("-mim={}", u32::MAX);
    for selector in ["-mim=9", max_selector.as_str()] {
        cli(&["x", "multi.wim", selector, "-omissing"], root);
        assert!(!root.join("missing").exists());
    }

    // The Rust API supports the full nonzero usize range, including a
    // requested image beyond the actual count with optional XML output.
    for show_number in [false, true] {
        let info = cratezip::inspect_with_options(
            &root.join("multi.wim"),
            cratezip::ArchiveReadOptions {
                wim: Some(cratezip::WimImageOptions {
                    number: std::num::NonZeroUsize::new(usize::MAX),
                    show_number,
                }),
                wim_xml: true,
                ..Default::default()
            },
        )
        .unwrap();
        let names: Vec<_> = info
            .entries
            .iter()
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(names, if show_number { vec!["[1].xml"] } else { vec![] });
    }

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
        &["a", "multi.wim", "-mim=1025", "added.txt"][..],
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

#[test]
fn wim_can_create_append_clear_and_remove_images_and_extract_xml() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    for number in [1, 3] {
        let input = root.join(number.to_string());
        fs::create_dir(&input).unwrap();
        fs::write(input.join("added.txt"), format!("image {number}")).unwrap();
    }
    let reference = root.join("existing.wim");
    fs::write(&reference, TWO_IMAGES).unwrap();
    cli(&["a", "new.wim", "-mis", "1", "3/added.txt"], root);
    cli(&["x", "new.wim", "-ocreated"], root);
    assert_contents(
        root,
        &[
            ("created/1/added.txt", b"image 1"),
            ("created/3/added.txt", b"image 3"),
        ],
    );
    assert!(root.join("created/2").is_dir());
    assert!(
        fs::read(root.join("created/[1].xml"))
            .unwrap()
            .starts_with(&[0xff, 0xfe])
    );

    cli(&["a", "existing.wim", "-mim=3", "3/added.txt"], root);
    assert_eq!(
        &fs::read(&reference).unwrap()[0x78..0x7c],
        &2u32.to_le_bytes()
    );
    cli(&["d", "existing.wim", "1"], root);
    cli(&["x", "existing.wim", "-mim=1", "-mis", "-ocleared"], root);
    assert_eq!(fs::read_dir(root.join("cleared/1")).unwrap().count(), 0);
    cli(&["wim-delete-image", "existing.wim", "1"], root);
    assert_eq!(
        &fs::read(&reference).unwrap()[0x78..0x7c],
        &1u32.to_le_bytes()
    );
    cli(&["wim-delete-image", "existing.wim", "2"], root);
    cli(&["x", "existing.wim", "-mis", "-ocompacted"], root);
    assert_eq!(
        fs::read(root.join("compacted/1/same.txt")).unwrap(),
        b"second\n"
    );
    let xml = fs::read(root.join("compacted/[1].xml")).unwrap();
    let xml = String::from_utf16(
        &xml[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&unit| u16::from_le_bytes(unit))
            .collect::<Vec<_>>(),
    )
    .unwrap();
    assert!(xml.contains("<IMAGE INDEX=\"1\">") && xml.contains("<NAME>Second image</NAME>"));
    assert!(!xml.contains("First image") && !xml.contains("<IMAGE INDEX=\"2\">"));
    cli(&["wim-delete-image", "existing.wim", "1"], root);
    cli(&["test", "existing.wim"], root);
    assert_eq!(
        &fs::read(&reference).unwrap()[0x2c..0x30],
        &0u32.to_le_bytes()
    );
}

#[test]
fn wim_xml_member_is_the_exact_stored_bytes() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    fs::write(root.join("existing.wim"), TWO_IMAGES).unwrap();
    let offset = u64::from_le_bytes(TWO_IMAGES[0x50..0x58].try_into().unwrap()) as usize;
    let length = u64::from_le_bytes(TWO_IMAGES[0x58..0x60].try_into().unwrap()) as usize;
    let xml = run_cli(&["x", "existing.wim", "-so", "[1].xml"], root);
    assert!(xml.status.success());
    assert_eq!(xml.stdout, TWO_IMAGES[offset..offset + length]);
}

#[test]
fn invalid_wim_xml_keeps_the_original_archive() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let archive = root.join("invalid.wim");
    let original = burnout_wim::Header::parse(TWO_IMAGES, "fixture.wim").unwrap();
    let start = original.xml.offset as usize;
    let xml_bytes = |xml: &str| xml.encode_utf16().flat_map(u16::to_le_bytes).collect();
    for (xml, message) in [
        (Vec::new(), "WIM XML is missing image metadata"),
        (vec![b'<'], "Invalid WIM XML byte length"),
        (
            xml_bytes(r#"<WIM><IMAGE INDEX="0"></IMAGE></WIM>"#),
            "Invalid WIM XML image index",
        ),
        (
            xml_bytes("<WIM><TOTALBYTES><VALUE>1</VALUE></TOTALBYTES></WIM>"),
            "Invalid WIM XML structure",
        ),
    ] {
        let mut bytes = TWO_IMAGES.to_vec();
        let len = xml.len() as u64;
        let stored = (u64::from(original.xml.flags) << 56) | len;
        bytes[0x48..0x50].copy_from_slice(&stored.to_le_bytes());
        bytes[0x58..0x60].copy_from_slice(&len.to_le_bytes());
        bytes[start..start + xml.len()].copy_from_slice(&xml);
        fs::write(&archive, &bytes).unwrap();
        assert_cli_error(
            &["rename", "invalid.wim", "1/same.txt", "1/renamed.txt"],
            root,
            message,
        );
        assert_contents(root, &[("invalid.wim", &bytes)]);
        assert_eq!(fs::read_dir(root).unwrap().count(), 1);
    }
}

#[test]
fn wim_edits_keep_integrity_and_restore_selected_hard_links() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let archive = root.join("extended.wim");
    fs::write(&archive, EXTENDED).unwrap();
    cli(
        &["rn", "extended.wim", "replace.txt", "unrelated.txt"],
        root,
    );
    cli(&["test", "extended.wim"], root);
    cli(
        &[
            "x",
            "extended.wim",
            "alias.txt",
            "regular.txt",
            "-ohardlinks",
        ],
        root,
    );
    let first = root.join("hardlinks/alias.txt");
    let second = root.join("hardlinks/regular.txt");
    assert_eq!(fs::read(&first).unwrap(), b"shared file content\n");
    assert_eq!(
        fs::metadata(&first)
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs(),
        1_735_805_040
    );
    fs::write(&first, b"updated hard link").unwrap();
    assert_eq!(fs::read(second).unwrap(), b"updated hard link");

    let mut bytes = fs::read(&archive).unwrap();
    let offset = u64::from_le_bytes(bytes[0x84..0x8c].try_into().unwrap()) as usize;
    assert!(offset > 0);
    bytes[offset + 12] ^= 1;
    fs::write(&archive, &bytes).unwrap();
    let failed = run_cli(&["rn", "extended.wim", "unrelated.txt", "again.txt"], root);
    assert!(!failed.status.success());
    assert!(String::from_utf8_lossy(&failed.stderr).contains("WIM integrity checksum mismatch"));
    assert_eq!(fs::read(archive).unwrap(), bytes);
}

#[test]
fn invalid_wim_integrity_headers_preserve_the_original_archive() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let archive = root.join("extended.wim");
    let mut out_of_range = EXTENDED.to_vec();
    out_of_range[0x38..0x40].copy_from_slice(&(EXTENDED.len() as u64).to_le_bytes());
    let header = burnout_wim::Header::parse(EXTENDED, "extended.wim").unwrap();
    let mut short_table = EXTENDED.to_vec();
    let stored = (u64::from(header.integrity.flags) << 56) | 11;
    short_table[0x7c..0x84].copy_from_slice(&stored.to_le_bytes());
    short_table[0x8c..0x94].copy_from_slice(&11u64.to_le_bytes());
    for (bytes, message) in [
        (out_of_range, "WIM integrity range exceeds its part"),
        (short_table, "Incomplete WIM integrity table"),
    ] {
        fs::write(&archive, &bytes).unwrap();
        assert_cli_error(
            &["rename", "extended.wim", "regular.txt", "renamed.txt"],
            root,
            message,
        );
        assert_contents(root, &[("extended.wim", &bytes)]);
        assert_eq!(fs::read_dir(root).unwrap().count(), 1);
    }
}

#[cfg(unix)]
#[test]
fn wim_rebases_fixed_absolute_links_to_the_published_directory() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    fs::write(
        root.join("fixed.wim"),
        include_bytes!("fixtures/wim/absolute-fixed.wim"),
    )
    .unwrap();
    fs::write(
        root.join("unfixed.wim"),
        include_bytes!("fixtures/wim/absolute-unfixed.wim"),
    )
    .unwrap();

    cli(&["x", "fixed.wim", "-snl", "-opublished"], root);
    let target = root.join("published/dir/data.txt").canonicalize().unwrap();
    let link = root.join("published/absolute.txt");
    assert_eq!(fs::read_link(&link).unwrap(), target);
    assert_eq!(fs::read(&link).unwrap(), b"absolute link payload\n");

    let result = run_cli(&["x", "unfixed.wim", "-snl", "-orejected"], root);
    assert!(!result.status.success());
    assert!(!root.join("rejected").exists());
    assert_eq!(fs::read_dir(root).unwrap().count(), 3);
}

#[cfg(unix)]
#[test]
fn wim_captures_hard_links_and_restores_relative_symlinks() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    fs::create_dir_all(root.join("tree/sub")).unwrap();
    fs::write(root.join("tree/plain.txt"), b"original data").unwrap();
    fs::set_permissions(
        root.join("tree/plain.txt"),
        fs::Permissions::from_mode(0o740),
    )
    .unwrap();
    fs::hard_link(root.join("tree/plain.txt"), root.join("tree/twin.txt")).unwrap();
    symlink("../plain.txt", root.join("tree/sub/link.txt")).unwrap();

    cli(
        &[
            "a",
            "capture.wim",
            "tree",
            "-snh",
            "-snl",
            "--wim-unix-data",
        ],
        root,
    );
    symlink("../twin.txt", root.join("tree/sub/added.txt")).unwrap();
    cli(&["a", "capture.wim", "tree/sub/added.txt", "-snl"], root);
    cli(&["x", "capture.wim", "-snl", "-onew"], root);
    assert_eq!(
        fs::read_link(root.join("new/tree/sub/link.txt")).unwrap(),
        Path::new("../plain.txt")
    );
    assert_eq!(
        fs::read_link(root.join("new/tree/sub/added.txt")).unwrap(),
        Path::new("../twin.txt")
    );
    fs::write(root.join("new/tree/twin.txt"), b"changed through hard link").unwrap();
    assert_eq!(
        fs::read(root.join("new/tree/sub/link.txt")).unwrap(),
        b"changed through hard link"
    );

    // A link extracted without its target must not be published by itself.
    let result = run_cli(
        &[
            "x",
            "capture.wim",
            "-snl",
            "-oincomplete",
            "tree/sub/link.txt",
        ],
        root,
    );
    assert!(!result.status.success());
    assert!(!root.join("incomplete").exists());
}

#[test]
fn selecting_a_wim_relative_link_without_its_target_is_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(root.join("extended.wim"), EXTENDED).unwrap();
    for member_args in [vec!["link.txt"], vec!["-mis", "1/link.txt"]] {
        let mut args = vec!["x", "extended.wim", "-snl", "-oincomplete"];
        args.extend(member_args);
        let result = run_cli(&args, root);
        assert!(!result.status.success());
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("WIM symbolic link target is absent"),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(!root.join("incomplete").exists());
    }
}
