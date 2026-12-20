#[path = "support/phase3.rs"]
mod support;

use std::{fs, path::Path};
use support::*;

fn check(root: &Path, tool: &Path, case: (&str, &str, &str), files: &[&str]) {
    let (archive, id, method) = case;
    let listing = run(tool, root, &["l", "-slt", archive], None);
    pass(&listing, id);
    assert!(has_text(&listing, method), "{id} archive properties");
    let out = format!("{id}-out");
    pass(&run(tool, root, &["t", archive], None), id);
    pass(
        &run(tool, root, &["x", archive, &format!("-o{out}")], None),
        id,
    );
    for name in files {
        assert_eq!(
            file_hash(&root.join(&out).join(name)),
            file_hash(&root.join(name)),
            "{id}"
        );
    }
    println!("case_id=SET-P3-{id} status=pass");
}

#[test]
#[ignore = "requires 7-Zip 26.06"]
fn phase3_compression_settings_acceptance() {
    let tool = reference_tool();
    identity();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let content = b"compressible sample payload\n".repeat(2000);
    fs::write(root.join("payload"), &content).unwrap();
    fs::write(root.join("second"), &content[300..]).unwrap();
    fs::write(root.join("empty"), []).unwrap();
    fs::create_dir(root.join("directory")).unwrap();
    verify_container_settings(root, &tool);
    verify_stream_settings(root, &tool, &content);
    verify_numbered_settings(root, &tool);
    verify_invalid_settings(root);
}

fn verify_container_settings(root: &Path, tool: &Path) {
    for (level, name, id, method) in [
        ("0", "store.zip", "ZIP-STORE", "Method = Store"),
        ("6", "deflate.zip", "ZIP-DEFLATE", "Method = Deflate"),
    ] {
        pass(
            &cli(root, &["create", "--level", level, name, "payload"], None),
            id,
        );
        check(root, tool, (name, id, method), &["payload"]);
    }
    for (solid, name, id, method) in [
        ("on", "solid.7z", "7Z-SOLID", "Solid = +"),
        ("off", "ordinary.7z", "7Z-NONSOLID", "Solid = -"),
    ] {
        pass(
            &cli(
                root,
                &[
                    "create",
                    "--level",
                    "3",
                    "--solid",
                    solid,
                    name,
                    "payload",
                    "second",
                    "empty",
                    "directory",
                ],
                None,
            ),
            id,
        );
        check(
            root,
            tool,
            (name, id, method),
            &["payload", "second", "empty"],
        );
        assert!(root.join(format!("{id}-out/directory")).is_dir());
    }
    pass(
        &cli(
            root,
            &["create", "--level", "0", "copy.7z", "payload"],
            None,
        ),
        "7z copy",
    );
    check(
        root,
        tool,
        ("copy.7z", "7Z-STORE", "Method = Copy"),
        &["payload"],
    );
}

fn verify_stream_settings(root: &Path, tool: &Path, content: &[u8]) {
    let plain = "stream";
    fs::write(root.join(plain), content).unwrap();
    for (ext, id, low) in [
        ("gz", "GZIP-LEVEL", "0"),
        ("bz2", "BZIP2-LEVEL", "1"),
        ("xz", "XZ-LEVEL", "0"),
    ] {
        let name = format!("{plain}.{ext}");
        pass(
            &cli(root, &["create", "--level", low, &name, plain], None),
            id,
        );
        let low_bytes = fs::read(root.join(&name)).unwrap();
        let high_dir = root.join(format!("{id}-high"));
        fs::create_dir(&high_dir).unwrap();
        fs::write(high_dir.join(plain), content).unwrap();
        pass(
            &cli(&high_dir, &["create", "--level", "6", &name, plain], None),
            id,
        );
        let high_bytes = fs::read(high_dir.join(&name)).unwrap();
        assert_ne!(
            low_bytes, high_bytes,
            "{id} level did not change the archive"
        );
        if ext == "bz2" {
            assert_eq!(
                (&low_bytes[..4], &high_bytes[..4]),
                (b"BZh1".as_slice(), b"BZh6".as_slice())
            );
        }
        for (dir, file) in [(root, &name), (high_dir.as_path(), &name)] {
            let data = run(tool, dir, &["x", "-so", file], None);
            pass(&data, id);
            assert_eq!(data.stdout, content);
        }
        println!("case_id=SET-P3-{id} status=pass");
    }
}

fn verify_numbered_settings(root: &Path, tool: &Path) {
    fs::write(root.join("payload"), payload(4096)).unwrap();
    pass(
        &cli(
            root,
            &[
                "create-split",
                "--level",
                "0",
                "parts",
                "split.zip",
                "1024",
                "payload",
            ],
            None,
        ),
        "numbered store",
    );
    assert!(root.join("parts/split.zip.002").exists());
    pass(
        &run(tool, root, &["t", "parts/split.zip.001"], None),
        "numbered reference",
    );
    let decoded = run(tool, root, &["x", "-so", "parts/split.zip.001"], None);
    pass(&decoded, "numbered reference bytes");
    assert_eq!(decoded.stdout, fs::read(root.join("payload")).unwrap());
    println!("case_id=SET-P3-NUMBERED status=pass");
}

fn verify_invalid_settings(root: &Path) {
    for (option, value, name) in [
        ("--level", "12", "invalid.zip"),
        ("--level", "0", "invalid.bz2"),
        ("--level", "3", "invalid.tar"),
        ("--solid", "on", "invalid.zip"),
    ] {
        assert_eq!(
            cli(root, &["create", option, value, name, "payload"], None)
                .status
                .code(),
            Some(1)
        );
        assert!(!root.join(name).exists());
    }
    println!("case_id=SET-P3-INVALID status=pass");
}
