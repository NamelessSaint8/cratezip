#[path = "support/phase3.rs"]
mod support;

use std::{
    env, fs,
    path::{Path, PathBuf},
};
use support::*;

const RAR_PASSWORD: &str = "SYNTHETIC";

struct ArchiveCase<'a> {
    root: &'a Path,
    archive: &'a str,
    password: Option<&'a str>,
}

impl<'a> ArchiveCase<'a> {
    fn new(root: &'a Path, archive: &'a str, password: Option<&'a str>) -> Self {
        Self {
            root,
            archive,
            password,
        }
    }

    fn expect(&self, output: &str, expected: &str) {
        let invoke = |operation, rest: &[&str]| {
            let mut args = vec![operation];
            if self.password.is_some() {
                args.push("--password-stdin");
            }
            args.push(self.archive);
            args.extend(rest);
            cli(self.root, &args, self.password)
        };
        let listed = invoke("list", &[]);
        pass(&listed, self.archive);
        for row in expected.lines() {
            let name = row.split_once('\t').unwrap().0;
            assert!(
                has_text(&listed, name),
                "{} listing omitted {name}",
                self.archive
            );
        }
        pass(&invoke("test", &[]), self.archive);
        pass(&invoke("extract", &[output]), self.archive);
        assert_eq!(
            manifest(&self.root.join(output)),
            expected,
            "{}",
            self.archive
        );
    }

    fn assert_refused(&self, output: &str) {
        let mut args = vec!["extract"];
        if self.password.is_some() {
            args.push("--password-stdin");
        }
        args.extend([self.archive, output]);
        assert!(!cli(self.root, &args, self.password).status.success());
        assert!(!self.root.join(output).exists());
    }

    fn export(&self, id: &str, files: &[String], expected: &str) {
        let Some(target) = env::var_os("CRATEZIP_PHASE3_FIXTURES") else {
            return;
        };
        let folder = PathBuf::from(target).join(id);
        fs::create_dir_all(&folder).unwrap();
        for file in files {
            fs::copy(self.root.join(file), folder.join(file)).unwrap();
        }
        fs::write(folder.join("manifest.txt"), expected).unwrap();
        fs::write(folder.join("entry.txt"), self.archive).unwrap();
        fs::write(
            folder.join("protected.txt"),
            if self.password.is_some() {
                "true"
            } else {
                "false"
            },
        )
        .unwrap();
        let hashes: String = files
            .iter()
            .map(|f| format!("{}  {f}\n", file_hash(&self.root.join(f))))
            .collect();
        fs::write(folder.join("sha256.txt"), hashes).unwrap();
    }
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
    identify_producers(root);
    let expected_dir = prepare_tree(root);
    let expected = manifest(&expected_dir);
    round_trip_tree(root, &seven, &expected_dir, &expected);
    let stream_manifest = round_trip_streams(root);
    zip64_oracle(root, &seven, &stream_manifest);
    nested_oracle(root, &seven, &expected);
    mixed_solid_oracle(root, &seven, &expected_dir);
    println!("credential_scan=pass");
}

fn identify_producers(root: &Path) {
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
}

fn prepare_tree(root: &Path) -> PathBuf {
    let fixture = root.join("tree");
    fs::create_dir_all(fixture.join("empty-dir")).unwrap();
    fs::write(fixture.join("empty"), []).unwrap();
    fs::write(fixture.join("one.txt"), b"repeated line\n".repeat(300)).unwrap();
    fs::write(fixture.join("two.txt"), payload(2048)).unwrap();
    fs::write(root.join("stream"), payload(4096)).unwrap();
    let expected_dir = root.join("expected");
    fs::create_dir(&expected_dir).unwrap();
    fs::rename(&fixture, expected_dir.join("tree")).unwrap();
    expected_dir
}

fn round_trip_tree(root: &Path, seven: &Path, expected_dir: &Path, expected: &str) {
    let oracle = TreeOracle {
        root,
        seven,
        expected_dir,
        expected,
    };
    for (id, ext, flags) in [
        ("TARGZ", "tar.gz", "-czf"),
        ("TAR", "tar", "-cf"),
        ("TARBZ2", "tar.bz2", "-cjf"),
        ("TARXZ", "tar.xz", "-cJf"),
        ("7Z", "7z", ""),
        ("ZIP", "zip", ""),
    ] {
        oracle.round_trip(id, ext, flags);
    }
}

struct TreeOracle<'a> {
    root: &'a Path,
    seven: &'a Path,
    expected_dir: &'a Path,
    expected: &'a str,
}

impl TreeOracle<'_> {
    fn reference_create(&self, id: &str, input: &str, flags: &str) {
        let result = if flags.is_empty() {
            let destination = self.root.join(input);
            run(
                self.seven,
                self.expected_dir,
                &["a", destination.to_str().unwrap(), "tree"],
                None,
            )
        } else {
            run(
                Path::new("bsdtar"),
                self.root,
                &[flags, input, "--no-mac-metadata", "-C", "expected", "tree"],
                None,
            )
        };
        pass(&result, id);
    }

    fn reference_extract(&self, id: &str, local: &str, tar: bool) {
        let out = format!("{id}-oracle-out");
        if tar {
            fs::create_dir(self.root.join(&out)).unwrap();
            pass(
                &run(
                    Path::new("bsdtar"),
                    self.root,
                    &["-xf", local, "-C", &out],
                    None,
                ),
                id,
            );
        } else {
            pass(&run(self.seven, self.root, &["t", local], None), id);
            pass(
                &run(
                    self.seven,
                    self.root,
                    &["x", local, &format!("-o{out}")],
                    None,
                ),
                id,
            );
        }
        assert_eq!(manifest(&self.root.join(out)), self.expected);
    }

    fn round_trip(&self, id: &str, ext: &str, flags: &str) {
        let input = format!("reference.{ext}");
        let local = format!("cratezip.{ext}");
        self.reference_create(id, &input, flags);
        let case = ArchiveCase::new(self.root, &input, None);
        case.expect(&format!("{id}-out"), self.expected);
        pass(
            &cli(self.root, &["create", &local, "expected/tree"], None),
            id,
        );
        self.reference_extract(id, &local, !flags.is_empty());
        match id {
            "ZIP" => {
                let bytes = fs::read(self.root.join(&local)).unwrap();
                assert!(
                    bytes.windows(4).any(|w| w == [1, 0, 16, 0]),
                    "ZIP64 local extra missing"
                );
            }
            "TAR" => verify_tar_metadata(self.root, self.expected_dir, &input, &local),
            _ => {}
        }
        case.export(id, &[input.clone(), local.clone()], self.expected);
        record(id, self.expected);
    }
}

fn verify_tar_metadata(root: &Path, expected_dir: &Path, input: &str, local: &str) {
    for (name, mtime, mode) in [(input, false, 0), (local, true, 0o644)] {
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

fn round_trip_streams(root: &Path) -> String {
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
        let case = ArchiveCase::new(root, &input, None);
        case.expect(&format!("{id}-out"), &stream_manifest);
        let out = format!("{id}.{ext}");
        pass(&cli(root, &["create", &out, "stream"], None), id);
        let decoded = run(Path::new(tool), root, &["-dc", &out], None);
        pass(&decoded, id);
        assert_eq!(decoded.stdout, stream);
        case.export(id, &[input.clone()], &stream_manifest);
        record(id, &stream_manifest);
    }

    stream_manifest
}

fn zip64_oracle(root: &Path, seven: &Path, stream_manifest: &str) {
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
    pass(&run(seven, root, &["t", zip64], None), "ZIP64 reference");
    let case = ArchiveCase::new(root, zip64, None);
    case.expect("ZIP64-out", stream_manifest);
    case.export("ZIP64", &[zip64.into()], stream_manifest);
    record("ZIP64", stream_manifest);
}

fn nested_oracle(root: &Path, seven: &Path, expected: &str) {
    let inner = "reference.tar.gz";
    pass(
        &run(seven, root, &["a", "nested.zip", inner], None),
        "nested fixture",
    );
    let inner_path = root.join(inner);
    let nested = format!(
        "{inner}\tfile\t{}\t{}",
        fs::metadata(&inner_path).unwrap().len(),
        file_hash(&inner_path)
    );
    let case = ArchiveCase::new(root, "nested.zip", None);
    case.expect("nested-out", &nested);
    ArchiveCase::new(&root.join("nested-out"), inner, None).expect("inner-out", expected);
    if let Some(dest) = env::var_os("CRATEZIP_PHASE3_FIXTURES") {
        let dest = PathBuf::from(dest).join("NESTED");
        fs::create_dir_all(&dest).unwrap();
        fs::write(dest.join("inner-manifest.txt"), expected).unwrap();
    }
    case.export("NESTED", &["nested.zip".into()], &nested);
    record("NESTED", &nested);
}

fn mixed_solid_oracle(root: &Path, seven: &Path, expected_dir: &Path) {
    let mixed = root.join("mixed.7z");
    let archive = mixed.to_str().unwrap();
    let tree = expected_dir.join("tree");
    pass(
        &run(
            seven,
            &tree,
            &["a", "-ms=on", archive, "one.txt", "two.txt"],
            None,
        ),
        "solid block",
    );
    pass(
        &run(
            seven,
            &tree,
            &["a", "-ms=off", "-m0=Copy", archive, "empty", "empty-dir"],
            None,
        ),
        "empty entries",
    );
    pass(
        &run(
            seven,
            root,
            &["a", "-ms=off", "-m0=Copy", "mixed.7z", "stream"],
            None,
        ),
        "separate block",
    );
    let listing = run(seven, root, &["l", "-slt", "mixed.7z"], None);
    pass(&listing, "mixed solid listing");
    assert!(has_text(&listing, "Solid = +") && has_text(&listing, "Blocks = 2"));
    pass(
        &run(seven, root, &["x", "mixed.7z", "-omixed-oracle"], None),
        "mixed solid oracle",
    );
    let mixed_manifest = manifest(&root.join("mixed-oracle"));
    assert!(mixed_manifest.contains("empty-dir\tdirectory"));
    let case = ArchiveCase::new(root, "mixed.7z", None);
    case.expect("mixed-out", &mixed_manifest);
    case.export("MIXED-SOLID", &["mixed.7z".into()], &mixed_manifest);
    record("MIXED-SOLID", &mixed_manifest);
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
        rar_round_trip(root, &unrar, &fixtures, (id, input, encrypted));
    }
    println!("credential_scan=pass");
}

fn rar_round_trip(
    root: &Path,
    unrar: &Path,
    fixtures: &Path,
    (id, input, encrypted): (&str, &str, bool),
) {
    let multipart = id.ends_with("MULTIPART");
    let files = rar_fixture_files(root, fixtures, input, multipart);
    let before: Vec<_> = files.iter().map(|f| file_hash(&root.join(f))).collect();
    let expected = rar_reference_manifest(root, unrar, (id, input, encrypted));
    let selected = if multipart {
        "numbered.part2.rar"
    } else {
        input
    };
    let case = ArchiveCase::new(root, selected, encrypted.then_some(RAR_PASSWORD));
    case.expect(&format!("{id}-out"), &expected);
    if encrypted {
        for password in [None, Some("incorrect-fixture-credential")] {
            ArchiveCase::new(root, selected, password).assert_refused("bad");
        }
    }
    assert_eq!(
        before,
        files
            .iter()
            .map(|f| file_hash(&root.join(f)))
            .collect::<Vec<_>>()
    );
    case.export(id, &files, &expected);
    if multipart {
        fs::remove_file(root.join("numbered.part3.rar")).unwrap();
        case.assert_refused("bad");
    }
    record(id, &expected);
}

fn rar_fixture_files(root: &Path, fixtures: &Path, input: &str, multipart: bool) -> Vec<String> {
    let files: Vec<String> = if multipart {
        (1..=5).map(|n| format!("numbered.part{n}.rar")).collect()
    } else {
        vec![input.into()]
    };
    for file in &files {
        if file != "legacy.rar" {
            fs::copy(fixtures.join(file), root.join(file)).unwrap();
        }
    }
    files
}

fn rar_reference_manifest(
    root: &Path,
    unrar: &Path,
    (id, input, encrypted): (&str, &str, bool),
) -> String {
    let passarg = if encrypted {
        format!("-p{RAR_PASSWORD}")
    } else {
        "-p-".into()
    };
    let list = run(unrar, root, &["l", &passarg, input], None);
    pass(&list, id);
    pass(&run(unrar, root, &["t", &passarg, input], None), id);
    let dest = format!("{id}-oracle");
    fs::create_dir(root.join(&dest)).unwrap();
    pass(
        &run(
            unrar,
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
    expected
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
        ArchiveCase::new(
            &work,
            &archive,
            (password == "true").then_some(RAR_PASSWORD),
        )
        .expect("replay", &expected);
        if id == "NESTED" {
            let inner = fs::read_to_string(root.join("inner-manifest.txt")).unwrap();
            ArchiveCase::new(&work.join("replay"), "reference.tar.gz", None)
                .expect("inner", &inner);
        }
        record(&id, &expected);
        cases += 1;
    }
    assert_eq!(cases, 17);
    println!("credential_scan=pass");
}
