use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Instant;

const CRATEZIP: &str = env!("CARGO_BIN_EXE_cratezip");
const REFERENCE_VERSION: &str = "26.06";

struct Case<'a> {
    root: &'a Path,
    id: &'a str,
}

impl<'a> Case<'a> {
    fn new(root: &'a Path, id: &'a str) -> Self {
        Self { root, id }
    }

    fn run(&self, program: &Path, args: &[&str], expected: i32) -> Output {
        let case = self.id;
        let root = self.root;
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

impl Case<'_> {
    fn cratezip_read(&self, name: &str, destination: &str, expected: &Manifest) {
        let case = self.id;
        let program = Path::new(CRATEZIP);
        let listed = self.run(program, &["list", name], 0);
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
        self.run(program, &["test", name], 0);
        self.run(program, &["extract", name, destination], 0);
        let output = self.root.join(destination);
        assert_eq!(
            &manifest(&output),
            expected,
            "{case} extracted paths and hashes"
        );
        fs::write(output.join("preexisting.txt"), b"preserve this file").unwrap();
        let occupied = manifest(&output);
        self.run(program, &["extract", name, destination], 1);
        assert_eq!(
            manifest(&output),
            occupied,
            "{case} occupied output changed"
        );
    }
}

#[test]
#[ignore = "explicit compatibility check requires the pinned upstream 7-Zip binary"]
fn pinned_upstream_round_trips() {
    let upstream = std::env::var_os("CRATEZIP_UPSTREAM_7ZZ")
        .map(PathBuf::from)
        .expect("Set CRATEZIP_UPSTREAM_7ZZ to the path of the 7-Zip 26.06 binary");
    let upstream = upstream.canonicalize().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();

    preflight(root, &upstream);
    let source = prepare_source(root);
    let expected = manifest(&source);
    let directories = expected.values().filter(|hash| hash.is_none()).count();
    assert_eq!(directories, 3);
    assert_eq!(expected.len(), 5);
    println!("BASE-FIXTURE directories={directories} entries={expected:?}");

    let lab = Compatibility {
        root,
        source: &source,
        upstream: &upstream,
        expected: &expected,
    };
    for (extension, forward, reverse) in [
        ("zip", "BASE-ZIP-UPSTREAM", "BASE-ZIP-CRATEZIP"),
        ("7z", "BASE-7Z-UPSTREAM", "BASE-7Z-CRATEZIP"),
    ] {
        lab.reference_writes(extension, forward);
        lab.cratezip_writes(extension, reverse);
    }
    lab.numbered();
    lab.update();
}

fn preflight(root: &Path, upstream: &Path) {
    let case = Case::new(root, "BASE-VERSION");
    let banner = case.run(upstream, &["i", "-sccUTF-8"], 0);
    let banner = String::from_utf8(banner.stdout).unwrap();
    let version = banner
        .lines()
        .find_map(|line| line.strip_prefix("7-Zip "))
        .and_then(|line| line.split_whitespace().find(|word| !word.starts_with('(')));
    assert_eq!(version, Some(REFERENCE_VERSION), "unexpected 7-Zip version");
    case.run(Path::new(CRATEZIP), &["--version"], 0);
    println!(
        "BASE-VERSION host={}/{} desktop_features={} reference_sha256={}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        cfg!(feature = "desktop"),
        sha256(upstream)
    );
}

fn prepare_source(root: &Path) -> PathBuf {
    fs::create_dir_all(root.join("source/payload/nested")).unwrap();
    fs::create_dir(root.join("source/payload/empty-dir")).unwrap();
    fs::write(root.join("source/payload/empty.txt"), []).unwrap();
    fs::write(
        root.join("source/payload/nested/雪.txt"),
        b"synthetic payload\n",
    )
    .unwrap();
    root.join("source")
}

struct Compatibility<'a> {
    root: &'a Path,
    source: &'a Path,
    upstream: &'a Path,
    expected: &'a Manifest,
}

impl Compatibility<'_> {
    fn reference_writes(&self, extension: &str, forward: &str) {
        let case = Case::new(self.root, forward);
        let source = Case::new(self.source, forward);
        let reference_path = format!("../reference.{extension}");
        let mut add = vec!["a", "-sccUTF-8", "-bd", "-y", &reference_path, "payload"];
        if extension == "zip" {
            add.insert(1, "-mcu=on");
        }
        source.run(self.upstream, &add, 0);
        let reference_archive = format!("reference.{extension}");
        let reference_hash = sha256(&self.root.join(&reference_archive));
        let output = format!("cratezip-out-{extension}");
        case.cratezip_read(&reference_archive, &output, self.expected);
        assert_eq!(sha256(&self.root.join(&reference_archive)), reference_hash);
        println!("{forward} result=pass archive_sha256={reference_hash}");
    }

    fn cratezip_writes(&self, extension: &str, reverse: &str) {
        let case = Case::new(self.root, reverse);
        let source = Case::new(self.source, reverse);
        let cratezip = Path::new(CRATEZIP);
        let produced_path = format!("../cratezip.{extension}");
        let create = ["create", &produced_path, "payload"];
        source.run(cratezip, &create, 0);
        let archive = format!("cratezip.{extension}");
        let archive_hash = sha256(&self.root.join(&archive));
        source.run(cratezip, &create, 1);
        let listed = case.run(
            self.upstream,
            &["l", "-sccUTF-8", "-slt", "-ba", &archive],
            0,
        );
        let paths: Vec<_> = String::from_utf8(listed.stdout)
            .unwrap()
            .lines()
            .filter_map(|line| line.strip_prefix("Path = "))
            .map(|path| path.replace('\\', "/").trim_end_matches('/').to_owned())
            .collect();
        assert_eq!(paths.len(), self.expected.len(), "{reverse} listing length");
        assert_eq!(
            paths.into_iter().collect::<BTreeSet<_>>(),
            self.expected.keys().cloned().collect(),
            "{reverse} listed paths"
        );
        case.run(self.upstream, &["t", "-sccUTF-8", "-bd", &archive], 0);
        let destination = format!("reference-out-{extension}");
        let extract = [
            "x",
            "-sccUTF-8",
            "-bd",
            "-aos",
            &format!("-o{destination}"),
            &archive,
        ];
        case.run(self.upstream, &extract, 0);
        let output = self.root.join(destination);
        assert_eq!(
            manifest(&output),
            *self.expected,
            "{reverse} extracted paths and hashes"
        );
        fs::write(output.join("payload/empty.txt"), b"preserve this file").unwrap();
        let occupied = manifest(&output);
        case.run(self.upstream, &extract, 0);
        assert_eq!(
            manifest(&output),
            occupied,
            "{reverse} upstream -aos replaced a file"
        );
        assert_eq!(sha256(&self.root.join(&archive)), archive_hash);
        println!("{reverse} result=pass archive_sha256={archive_hash}");
    }

    fn numbered(&self) {
        let id = "BASE-7Z-LATER-VOLUME";
        let case = Case::new(self.root, id);
        Case::new(self.source, id).run(
            self.upstream,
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
            manifest(self.root)
                .into_iter()
                .filter(|(path, _)| path.starts_with("numbered.7z."))
                .collect::<Manifest>()
        };
        let parts = part_hashes();
        assert!(parts.contains_key("numbered.7z.002"));
        case.run(
            self.upstream,
            &["t", "-sccUTF-8", "-bd", "numbered.7z.001"],
            0,
        );
        case.cratezip_read("numbered.7z.002", "numbered-out", self.expected);
        assert_eq!(parts, part_hashes());
        println!("{id} result=pass part_sha256={parts:?}");
        assert_eq!(
            manifest(self.source),
            *self.expected,
            "original fixture changed"
        );
    }

    fn update(&self) {
        let id = "BASE-ZIP-UPDATE-CLI";
        let case = Case::new(self.root, id);
        fs::copy(
            self.root.join("reference.zip"),
            self.root.join("update.zip"),
        )
        .unwrap();
        fs::write(self.root.join("added.txt"), b"synthetic update\n").unwrap();
        case.run(
            self.upstream,
            &["u", "-sccUTF-8", "-bd", "-y", "update.zip", "added.txt"],
            0,
        );
        case.run(self.upstream, &["t", "-sccUTF-8", "-bd", "update.zip"], 0);
        let updated = sha256(&self.root.join("update.zip"));
        let rejected = case.run(
            Path::new(CRATEZIP),
            &["update", "update.zip", "added.txt"],
            1,
        );
        assert!(rejected.stdout.is_empty());
        assert_eq!(sha256(&self.root.join("update.zip")), updated);
        println!("{id} result=unsupported archive_sha256={updated}");
    }
}
