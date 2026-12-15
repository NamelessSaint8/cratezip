#[path = "support/phase3.rs"]
mod support;

use std::{
    env, fs,
    path::{Path, PathBuf},
};
use support::*;

const RAR_PASSWORD: &str = "SYNTHETIC";

fn manifest(root: &Path) -> String {
    fn entries(root: &Path, dir: &Path, rows: &mut Vec<String>) {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let name = path
                .strip_prefix(root)
                .unwrap()
                .to_str()
                .unwrap()
                .replace('\\', "/");
            let kind = entry.file_type().unwrap();
            if kind.is_dir() {
                rows.push(format!("{name}\tdirectory"));
                entries(root, &path, rows);
            } else {
                assert!(kind.is_file());
                rows.push(format!(
                    "{name}\tfile\t{}\t{}",
                    entry.metadata().unwrap().len(),
                    file_hash(&path)
                ));
            }
        }
    }
    let mut rows = Vec::new();
    entries(root, root, &mut rows);
    rows.sort();
    rows.join("\n")
}

fn expect_case(root: &Path, archive: &str, output: &str, expected: &str, password: Option<&str>) {
    let invoke = |operation, rest: &[&str]| {
        let mut args = vec![operation];
        if password.is_some() {
            args.push("--password-stdin");
        }
        args.push(archive);
        args.extend(rest);
        cli(root, &args, password)
    };
    let listed = invoke("list", &[]);
    pass(&listed, archive);
    for row in expected.lines() {
        let name = row.split_once('\t').unwrap().0;
        assert!(has_text(&listed, name), "{archive} listing omitted {name}");
    }
    pass(&invoke("test", &[]), archive);
    pass(&invoke("extract", &[output]), archive);
    assert_eq!(manifest(&root.join(output)), expected, "{archive}");
}

fn export_case(
    root: &Path,
    id: &str,
    archive: &str,
    files: &[String],
    expected: &str,
    password: bool,
) {
    let Some(target) = env::var_os("CRATEZIP_PHASE3_FIXTURES") else {
        return;
    };
    let folder = PathBuf::from(target).join(id);
    fs::create_dir_all(&folder).unwrap();
    for file in files {
        fs::copy(root.join(file), folder.join(file)).unwrap();
    }
    fs::write(folder.join("manifest.txt"), expected).unwrap();
    fs::write(folder.join("entry.txt"), archive).unwrap();
    fs::write(
        folder.join("protected.txt"),
        if password { "true" } else { "false" },
    )
    .unwrap();
    let hashes: String = files
        .iter()
        .map(|f| format!("{}  {f}\n", file_hash(&root.join(f))))
        .collect();
    fs::write(folder.join("sha256.txt"), hashes).unwrap();
}

fn record(id: &str, expected: &str) {
    assert!(!expected.contains(RAR_PASSWORD));
    println!(
        "case_id=FMT-P3-{id} status=pass manifest_sha256={} entries={}",
        digest(expected.as_bytes()),
        expected.lines().count()
    );
}

#[test]
#[ignore = "requires pinned external archive producers"]
fn phase3_format_oracle_acceptance() {
    let seven = reference_tool();
    identity();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for (name, version) in [
        ("bsdtar", "--version"),
        ("gzip", "--version"),
        ("bzip2", "--version"),
        ("xz", "--version"),
        ("python3", "--version"),
    ] {
        let result = run(Path::new(name), root, &[version], None);
        pass(&result, name);
        let path = env::split_paths(&env::var_os("PATH").unwrap())
            .map(|folder| folder.join(name))
            .find(|file| file.is_file())
            .unwrap();
        let stdout = String::from_utf8_lossy(&result.stdout);
        let stderr = String::from_utf8_lossy(&result.stderr);
        let banner = stderr
            .lines()
            .chain(stdout.lines())
            .find(|line| !line.is_empty())
            .unwrap();
        println!(
            "reference={name} sha256={} version={banner}",
            file_hash(&path)
        );
    }
    let fixture = root.join("tree");
    fs::create_dir_all(fixture.join("empty-dir")).unwrap();
    fs::write(fixture.join("empty"), []).unwrap();
    fs::write(fixture.join("one.txt"), b"repeated line\n".repeat(300)).unwrap();
    fs::write(fixture.join("two.txt"), payload(2048)).unwrap();
    fs::write(root.join("stream"), payload(4096)).unwrap();
    let expected_dir = root.join("expected");
    fs::create_dir(&expected_dir).unwrap();
    fs::rename(&fixture, expected_dir.join("tree")).unwrap();
    let expected = manifest(&expected_dir);
    for (id, ext, flags) in [
        ("TARGZ", "tar.gz", "-czf"),
        ("TAR", "tar", "-cf"),
        ("TARBZ2", "tar.bz2", "-cjf"),
        ("TARXZ", "tar.xz", "-cJf"),
        ("7Z", "7z", ""),
        ("ZIP", "zip", ""),
    ] {
        let input = format!("reference.{ext}");
        let local = format!("cratezip.{ext}");
        if flags.is_empty() {
            let destination = root.join(&input);
            pass(
                &run(
                    &seven,
                    &expected_dir,
                    &["a", destination.to_str().unwrap(), "tree"],
                    None,
                ),
                id,
            );
        } else {
            pass(
                &run(
                    Path::new("bsdtar"),
                    root,
                    &[flags, &input, "--no-mac-metadata", "-C", "expected", "tree"],
                    None,
                ),
                id,
            );
        }
        expect_case(root, &input, &format!("{id}-out"), &expected, None);
        pass(&cli(root, &["create", &local, "expected/tree"], None), id);
        let out = format!("{id}-oracle-out");
        if flags.is_empty() {
            pass(&run(&seven, root, &["t", &local], None), id);
            pass(
                &run(&seven, root, &["x", &local, &format!("-o{out}")], None),
                id,
            );
            if id == "ZIP" {
                let bytes = fs::read(root.join(&local)).unwrap();
                assert!(
                    bytes.windows(4).any(|w| w == [1, 0, 16, 0]),
                    "ZIP64 local extra missing"
                );
            }
        } else {
            fs::create_dir(root.join(&out)).unwrap();
            pass(
                &run(
                    Path::new("bsdtar"),
                    root,
                    &["-xf", &local, "-C", &out],
                    None,
                ),
                id,
            );
            if id == "TAR" {
                for (name, mtime, mode) in [(&input, false, 0), (&local, true, 0o644)] {
                    let mut archive = tar::Archive::new(fs::File::open(root.join(name)).unwrap());
                    let entry = archive
                        .entries()
                        .unwrap()
                        .map(Result::unwrap)
                        .find(|e| e.path().unwrap().ends_with("one.txt"))
                        .unwrap();
                    let actual_time = entry.header().mtime().unwrap();
                    let actual_mode = entry.header().mode().unwrap() & 0o777;
                    if mtime {
                        assert_eq!((actual_time, actual_mode), (0, mode));
                    } else {
                        let source_time = fs::metadata(expected_dir.join("tree/one.txt"))
                            .unwrap()
                            .modified()
                            .unwrap()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap()
                            .as_secs();
                        assert_eq!(actual_time, source_time);
                    }
                    println!(
                        "case_id=FMT-P3-TAR-METADATA producer={name} mtime={actual_time} mode={actual_mode:o}"
                    );
                }
            }
        }
        assert_eq!(manifest(&root.join(out)), expected);
        export_case(
            root,
            id,
            &input,
            &[input.clone(), local.clone()],
            &expected,
            false,
        );
        record(id, &expected);
    }

    let stream = fs::read(root.join("stream")).unwrap();
    let stream_manifest = format!("stream\tfile\t{}\t{}", stream.len(), digest(&stream));
    for (id, tool, ext) in [
        ("GZIP", "gzip", "gz"),
        ("BZIP2", "bzip2", "bz2"),
        ("XZ", "xz", "xz"),
    ] {
        let input = format!("stream.{ext}");
        let result = run(Path::new(tool), root, &["-c", "stream"], None);
        pass(&result, id);
        fs::write(root.join(&input), result.stdout).unwrap();
        expect_case(root, &input, &format!("{id}-out"), &stream_manifest, None);
        let out = format!("{id}.{ext}");
        pass(&cli(root, &["create", &out, "stream"], None), id);
        let decoded = run(Path::new(tool), root, &["-dc", &out], None);
        pass(&decoded, id);
        assert_eq!(decoded.stdout, stream);
        export_case(root, id, &input, &[input.clone()], &stream_manifest, false);
        record(id, &stream_manifest);
    }

    let zip64 = "python64.zip";
    pass(
        &run(
            Path::new("python3"),
            root,
            &[
                "-c",
                "import zipfile; zipfile.ZIP64_LIMIT = 128\nwith zipfile.ZipFile('python64.zip','w') as z: z.write('stream')",
            ],
            None,
        ),
        "Python ZIP64",
    );
    let bytes = fs::read(root.join(zip64)).unwrap();
    for record in [[b'P', b'K', 6, 6], [b'P', b'K', 6, 7]] {
        assert!(
            bytes.windows(4).any(|w| w == record),
            "ZIP64 end record missing"
        );
    }
    pass(&run(&seven, root, &["t", zip64], None), "ZIP64 reference");
    expect_case(root, zip64, "ZIP64-out", &stream_manifest, None);
    export_case(
        root,
        "ZIP64",
        zip64,
        &[zip64.into()],
        &stream_manifest,
        false,
    );
    record("ZIP64", &stream_manifest);

    let inner = "reference.tar.gz";
    pass(
        &run(&seven, root, &["a", "nested.zip", inner], None),
        "nested fixture",
    );
    let inner_path = root.join(inner);
    let nested = format!(
        "{inner}\tfile\t{}\t{}",
        fs::metadata(&inner_path).unwrap().len(),
        file_hash(&inner_path)
    );
    expect_case(root, "nested.zip", "nested-out", &nested, None);
    expect_case(
        &root.join("nested-out"),
        inner,
        "inner-out",
        &expected,
        None,
    );
    if let Some(dest) = env::var_os("CRATEZIP_PHASE3_FIXTURES") {
        let dest = PathBuf::from(dest).join("NESTED");
        fs::create_dir_all(&dest).unwrap();
        fs::write(dest.join("inner-manifest.txt"), &expected).unwrap();
    }
    export_case(
        root,
        "NESTED",
        "nested.zip",
        &["nested.zip".into()],
        &nested,
        false,
    );
    record("NESTED", &nested);

    let mixed = root.join("mixed.7z");
    let archive = mixed.to_str().unwrap();
    let tree = expected_dir.join("tree");
    pass(
        &run(
            &seven,
            &tree,
            &["a", "-ms=on", archive, "one.txt", "two.txt"],
            None,
        ),
        "solid block",
    );
    pass(
        &run(
            &seven,
            &tree,
            &["a", "-ms=off", "-m0=Copy", archive, "empty", "empty-dir"],
            None,
        ),
        "empty entries",
    );
    pass(
        &run(
            &seven,
            root,
            &["a", "-ms=off", "-m0=Copy", "mixed.7z", "stream"],
            None,
        ),
        "separate block",
    );
    let listing = run(&seven, root, &["l", "-slt", "mixed.7z"], None);
    pass(&listing, "mixed solid listing");
    assert!(has_text(&listing, "Solid = +") && has_text(&listing, "Blocks = 2"));
    pass(
        &run(&seven, root, &["x", "mixed.7z", "-omixed-oracle"], None),
        "mixed solid oracle",
    );
    let mixed_manifest = manifest(&root.join("mixed-oracle"));
    assert!(mixed_manifest.contains("empty-dir\tdirectory"));
    expect_case(root, "mixed.7z", "mixed-out", &mixed_manifest, None);
    export_case(
        root,
        "MIXED-SOLID",
        "mixed.7z",
        &["mixed.7z".into()],
        &mixed_manifest,
        false,
    );
    record("MIXED-SOLID", &mixed_manifest);
    println!("credential_scan=pass");
}

#[test]
#[ignore = "requires RARLab UnRAR 7.30 and the pinned legacy fixture"]
fn phase3_rar_oracle_acceptance() {
    let unrar = PathBuf::from(env::var_os("CRATEZIP_REFERENCE_UNRAR").unwrap());
    let legacy = PathBuf::from(env::var_os("CRATEZIP_LEGACY_RAR").unwrap());
    assert_eq!(
        file_hash(&legacy),
        "fccf458e9a70e1d5b814cfbad81de52092ff865c07c82471b9ef68d8f1bc129f"
    );
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let info = run(&unrar, root, &["-iver"], None);
    assert!(has_text(&info, "7.30"));
    println!("reference=UnRAR version=7.30 sha256={}", file_hash(&unrar));
    identity();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rar");
    fs::copy(legacy, root.join("legacy.rar")).unwrap();
    for (id, input, encrypted) in [
        ("RAR-LEGACY", "legacy.rar", false),
        ("RAR5-SOLID", "solid.rar", false),
        ("RAR5-DATA", "data-encrypted.rar", true),
        ("RAR5-HEADER", "headers-encrypted.rar", true),
        ("RAR5-MULTIPART", "numbered.part1.rar", true),
    ] {
        let files: Vec<String> = if id.ends_with("MULTIPART") {
            (1..=5).map(|n| format!("numbered.part{n}.rar")).collect()
        } else {
            vec![input.into()]
        };
        for file in &files {
            if file != "legacy.rar" {
                fs::copy(fixtures.join(file), root.join(file)).unwrap();
            }
        }
        let before: Vec<_> = files.iter().map(|f| file_hash(&root.join(f))).collect();
        let passarg = if encrypted {
            format!("-p{RAR_PASSWORD}")
        } else {
            "-p-".into()
        };
        let list = run(&unrar, root, &["l", &passarg, input], None);
        pass(&list, id);
        pass(&run(&unrar, root, &["t", &passarg, input], None), id);
        let dest = format!("{id}-oracle");
        fs::create_dir(root.join(&dest)).unwrap();
        pass(
            &run(
                &unrar,
                root,
                &["x", &passarg, input, &format!("{dest}/")],
                None,
            ),
            id,
        );
        let expected = manifest(&root.join(dest));
        for line in expected.lines() {
            assert!(has_text(&list, line.split_once('\t').unwrap().0));
        }
        let selected = if id.ends_with("MULTIPART") {
            "numbered.part2.rar"
        } else {
            input
        };
        expect_case(
            root,
            selected,
            &format!("{id}-out"),
            &expected,
            encrypted.then_some(RAR_PASSWORD),
        );
        if encrypted {
            for password in [None, Some("incorrect-fixture-credential")] {
                let args = if password.is_none() {
                    vec!["extract", selected, "bad"]
                } else {
                    vec!["extract", "--password-stdin", selected, "bad"]
                };
                assert!(!cli(root, &args, password).status.success());
                assert!(!root.join("bad").exists());
            }
        }
        assert_eq!(
            before,
            files
                .iter()
                .map(|f| file_hash(&root.join(f)))
                .collect::<Vec<_>>()
        );
        export_case(root, id, selected, &files, &expected, encrypted);
        if id.ends_with("MULTIPART") {
            fs::remove_file(root.join("numbered.part3.rar")).unwrap();
            assert!(
                !cli(
                    root,
                    &["extract", "--password-stdin", selected, "bad"],
                    Some(RAR_PASSWORD)
                )
                .status
                .success()
            );
            assert!(!root.join("bad").exists());
        }
        record(id, &expected);
    }
    println!("credential_scan=pass");
}

#[test]
#[ignore = "requires oracle-produced fixture corpus"]
fn phase3_reference_replay() {
    identity();
    let corpus = PathBuf::from(env::var_os("CRATEZIP_PHASE3_FIXTURES").unwrap());
    let temp = tempfile::tempdir().unwrap();
    let mut cases = 0;
    for entry in fs::read_dir(corpus).unwrap() {
        let entry = entry.unwrap();
        if !entry.file_type().unwrap().is_dir() {
            continue;
        }
        let id = entry.file_name().into_string().unwrap();
        let root = entry.path();
        let work = temp.path().join(&id);
        fs::create_dir(&work).unwrap();
        let archive = fs::read_to_string(root.join("entry.txt")).unwrap();
        let password = fs::read_to_string(root.join("protected.txt")).unwrap();
        let expected = fs::read_to_string(root.join("manifest.txt")).unwrap();
        for line in fs::read_to_string(root.join("sha256.txt")).unwrap().lines() {
            let (hash, file) = line.split_once("  ").unwrap();
            assert_eq!(file_hash(&root.join(file)), hash);
            fs::copy(root.join(file), work.join(file)).unwrap();
        }
        expect_case(
            &work,
            &archive,
            "replay",
            &expected,
            (password == "true").then_some(RAR_PASSWORD),
        );
        if id == "NESTED" {
            let inner = fs::read_to_string(root.join("inner-manifest.txt")).unwrap();
            expect_case(
                &work.join("replay"),
                "reference.tar.gz",
                "inner",
                &inner,
                None,
            );
        }
        record(&id, &expected);
        cases += 1;
    }
    assert_eq!(cases, 17);
    println!("credential_scan=pass");
}
