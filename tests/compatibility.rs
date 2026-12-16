use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Instant;

const CRATEZIP: &str = env!("CARGO_BIN_EXE_cratezip");
const REFERENCE_VERSION: &str = "26.06";

fn run(root: &Path, case: &str, program: &Path, args: &[&str], expected: i32) -> Output {
    let mut command = if cfg!(target_os = "macos") {
        let mut timer = Command::new("/usr/bin/time");
        timer.arg("-l").arg(program);
        timer
    } else if cfg!(target_os = "linux") && Path::new("/usr/bin/time").is_file() {
        let mut timer = Command::new("/usr/bin/time");
        timer.args(["-f", "peak_rss_kib=%M"]).arg(program);
        timer
    } else {
        Command::new(program)
    };
    let started = Instant::now();
    let output = command
        .args(args)
        .current_dir(root)
        .env("LC_ALL", "C.UTF-8")
        .env("TZ", "UTC")
        .stdin(Stdio::null())
        .output()
        .unwrap_or_else(|error| panic!("{case} {args:?}: {error}"));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let peak_bytes = stderr.lines().find_map(|line| {
        if let Some(kib) = line.strip_prefix("peak_rss_kib=") {
            return kib.parse::<u64>().ok().map(|value| value * 1024);
        }
        line.trim()
            .strip_suffix("maximum resident set size")?
            .trim()
            .parse()
            .ok()
    });
    let root_text = root.to_string_lossy();
    println!(
        "{case} tool={:?} args={args:?} status={} elapsed_us={} peak_rss_bytes={} stdout={:?} stderr={:?}",
        program.file_name().unwrap(),
        output.status,
        started.elapsed().as_micros(),
        peak_bytes.map_or_else(|| "unavailable".into(), |bytes| bytes.to_string()),
        stdout.replace(root_text.as_ref(), "<fixture>"),
        stderr.replace(root_text.as_ref(), "<fixture>")
    );
    assert_eq!(output.status.code(), Some(expected), "{case} {args:?}");
    output
}

fn sha256(path: &Path) -> String {
    format!("{:x}", Sha256::digest(fs::read(path).unwrap()))
}

// A missing hash identifies a directory, including explicitly empty directories.
type Manifest = BTreeMap<String, Option<String>>;

fn manifest(root: &Path) -> Manifest {
    fn visit(root: &Path, directory: &Path, entries: &mut Manifest) {
        for entry in fs::read_dir(directory).unwrap() {
            let entry = entry.unwrap();
            let kind = entry.file_type().unwrap();
            let path = entry.path();
            let name = path.strip_prefix(root).unwrap().to_str().unwrap();
            let name = name.replace(std::path::MAIN_SEPARATOR, "/");
            if kind.is_dir() {
                entries.insert(name, None);
                visit(root, &path, entries);
            } else {
                assert!(kind.is_file(), "unexpected entry type for {name}");
                entries.insert(name, Some(sha256(&path)));
            }
        }
    }

    let mut entries = Manifest::new();
    visit(root, root, &mut entries);
    entries
}

fn cratezip_read(root: &Path, case: &str, name: &str, destination: &str, expected: &Manifest) {
    let program = Path::new(CRATEZIP);
    let listed = run(root, case, program, &["list", name], 0);
    let stdout = String::from_utf8(listed.stdout).unwrap();
    assert_eq!(
        stdout.lines().count(),
        expected.len() + 1,
        "{case} listing length"
    );
    let names: BTreeSet<_> = stdout
        .lines()
        .skip(1)
        .map(|line| {
            let mut fields = line.split_whitespace();
            let kind = fields.next().unwrap();
            fields.next().unwrap().parse::<u64>().unwrap();
            let path = fields.next().unwrap();
            assert!(fields.next().is_none(), "unexpected listing: {line}");
            let path = if kind == "folder" {
                path.trim_end_matches('/')
            } else {
                path
            };
            (path, kind)
        })
        .collect();
    let expected_names = expected
        .iter()
        .map(|(name, hash)| {
            (
                name.as_str(),
                if hash.is_some() { "file" } else { "folder" },
            )
        })
        .collect();
    assert_eq!(names, expected_names, "{case} listed paths");
    run(root, case, program, &["test", name], 0);
    run(root, case, program, &["extract", name, destination], 0);
    let output = root.join(destination);
    assert_eq!(
        &manifest(&output),
        expected,
        "{case} extracted paths and hashes"
    );
    fs::write(output.join("preexisting.txt"), b"preserve this file").unwrap();
    let occupied = manifest(&output);
    run(root, case, program, &["extract", name, destination], 1);
    assert_eq!(
        manifest(&output),
        occupied,
        "{case} occupied output changed"
    );
}

#[test]
#[ignore = "explicit compatibility check requires the pinned upstream 7-Zip binary"]
fn pinned_upstream_round_trips() {
    let upstream = std::env::var_os("CRATEZIP_UPSTREAM_7ZZ")
        .map(PathBuf::from)
        .expect("Set CRATEZIP_UPSTREAM_7ZZ to the path of the 7-Zip 26.06 binary");
    let upstream = upstream.canonicalize().unwrap();
    let cratezip = Path::new(CRATEZIP);
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();

    let banner = run(root, "BASE-VERSION", &upstream, &["i", "-sccUTF-8"], 0);
    let banner = String::from_utf8(banner.stdout).unwrap();
    let version = banner
        .lines()
        .find_map(|line| line.strip_prefix("7-Zip "))
        .and_then(|line| line.split_whitespace().find(|word| !word.starts_with('(')));
    assert_eq!(version, Some(REFERENCE_VERSION), "unexpected 7-Zip version");
    run(root, "BASE-VERSION", cratezip, &["--version"], 0);
    println!(
        "BASE-VERSION host={}/{} desktop_features={} reference_sha256={}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        cfg!(feature = "desktop"),
        sha256(&upstream)
    );

    fs::create_dir_all(root.join("source/payload/nested")).unwrap();
    fs::create_dir(root.join("source/payload/empty-dir")).unwrap();
    fs::write(root.join("source/payload/empty.txt"), []).unwrap();
    fs::write(
        root.join("source/payload/nested/雪.txt"),
        b"synthetic payload\n",
    )
    .unwrap();
    let source = root.join("source");
    let expected = manifest(&source);
    let directories = expected.values().filter(|hash| hash.is_none()).count();
    assert_eq!(directories, 3);
    assert_eq!(expected.len(), 5);
    println!("BASE-FIXTURE directories={directories} entries={expected:?}");

    for (extension, forward, reverse) in [
        ("zip", "BASE-ZIP-UPSTREAM", "BASE-ZIP-CRATEZIP"),
        ("7z", "BASE-7Z-UPSTREAM", "BASE-7Z-CRATEZIP"),
    ] {
        let reference_path = format!("../reference.{extension}");
        let mut add = vec!["a", "-sccUTF-8", "-bd", "-y", &reference_path, "payload"];
        if extension == "zip" {
            add.insert(1, "-mcu=on");
        }
        run(&source, forward, &upstream, &add, 0);
        let reference_archive = format!("reference.{extension}");
        let reference_hash = sha256(&root.join(&reference_archive));
        let output = format!("cratezip-out-{extension}");
        cratezip_read(root, forward, &reference_archive, &output, &expected);
        assert_eq!(sha256(&root.join(&reference_archive)), reference_hash);
        println!("{forward} result=pass archive_sha256={reference_hash}");

        let produced_path = format!("../cratezip.{extension}");
        let create = ["create", &produced_path, "payload"];
        run(&source, reverse, cratezip, &create, 0);
        let archive = format!("cratezip.{extension}");
        let archive_hash = sha256(&root.join(&archive));
        run(&source, reverse, cratezip, &create, 1);
        let listed = run(
            root,
            reverse,
            &upstream,
            &["l", "-sccUTF-8", "-slt", "-ba", &archive],
            0,
        );
        let paths: Vec<_> = String::from_utf8(listed.stdout)
            .unwrap()
            .lines()
            .filter_map(|line| line.strip_prefix("Path = "))
            .map(|path| path.replace('\\', "/").trim_end_matches('/').to_owned())
            .collect();
        assert_eq!(paths.len(), expected.len(), "{reverse} listing length");
        assert_eq!(
            paths.into_iter().collect::<BTreeSet<_>>(),
            expected.keys().cloned().collect(),
            "{reverse} listed paths"
        );
        run(
            root,
            reverse,
            &upstream,
            &["t", "-sccUTF-8", "-bd", &archive],
            0,
        );
        let destination = format!("reference-out-{extension}");
        let extract = [
            "x",
            "-sccUTF-8",
            "-bd",
            "-aos",
            &format!("-o{destination}"),
            &archive,
        ];
        run(root, reverse, &upstream, &extract, 0);
        let output = root.join(destination);
        assert_eq!(
            manifest(&output),
            expected,
            "{reverse} extracted paths and hashes"
        );
        fs::write(output.join("payload/empty.txt"), b"preserve this file").unwrap();
        let occupied = manifest(&output);
        run(root, reverse, &upstream, &extract, 0);
        assert_eq!(
            manifest(&output),
            occupied,
            "{reverse} upstream -aos replaced a file"
        );
        assert_eq!(sha256(&root.join(&archive)), archive_hash);
        println!("{reverse} result=pass archive_sha256={archive_hash}");
    }

    let case = "BASE-7Z-LATER-VOLUME";
    run(
        &source,
        case,
        &upstream,
        &[
            "a",
            "-sccUTF-8",
            "-bd",
            "-y",
            "-v64b",
            "../numbered.7z",
            "payload",
        ],
        0,
    );
    let part_hashes = || {
        manifest(root)
            .into_iter()
            .filter(|(path, _)| path.starts_with("numbered.7z."))
            .collect::<Manifest>()
    };
    let parts = part_hashes();
    assert!(parts.contains_key("numbered.7z.002"));
    run(
        root,
        case,
        &upstream,
        &["t", "-sccUTF-8", "-bd", "numbered.7z.001"],
        0,
    );
    cratezip_read(root, case, "numbered.7z.002", "numbered-out", &expected);
    assert_eq!(parts, part_hashes());
    println!("{case} result=pass part_sha256={parts:?}");
    assert_eq!(manifest(&source), expected, "original fixture changed");

    let case = "BASE-ZIP-UPDATE-CLI";
    fs::copy(root.join("reference.zip"), root.join("update.zip")).unwrap();
    fs::write(root.join("added.txt"), b"synthetic update\n").unwrap();
    run(
        root,
        case,
        &upstream,
        &["u", "-sccUTF-8", "-bd", "-y", "update.zip", "added.txt"],
        0,
    );
    run(
        root,
        case,
        &upstream,
        &["t", "-sccUTF-8", "-bd", "update.zip"],
        0,
    );
    let updated = sha256(&root.join("update.zip"));
    let rejected = run(
        root,
        case,
        cratezip,
        &["update", "update.zip", "added.txt"],
        1,
    );
    assert!(rejected.stdout.is_empty());
    assert_eq!(sha256(&root.join("update.zip")), updated);
    println!("{case} result=unsupported archive_sha256={updated}");
}
