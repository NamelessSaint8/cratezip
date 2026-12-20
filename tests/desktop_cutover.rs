#[path = "support/phase3.rs"]
mod support;

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Output,
};
use support::*;

const SCALE_PASSWORD: &str = "PhaseFourSynthetic";

fn assert_listing(stdout: &[u8], expected: &str, volumes: usize, case: &str) {
    let listing = std::str::from_utf8(stdout).unwrap();
    let mut lines = listing.lines();
    let header = lines.next().unwrap();
    assert!(
        header.contains(&format!(" · {volumes} volume(s)")),
        "{case}: {header}"
    );
    let mut listed: Vec<_> = lines
        .map(|line| {
            let (kind, details) = line.split_once(' ').unwrap();
            let (size, name) = details.trim_start().split_once("  ").unwrap();
            (name.trim_end_matches('/'), kind, size)
        })
        .collect();
    let mut entries: Vec<_> = expected
        .lines()
        .map(|line| {
            let mut fields = line.split('\t');
            let name = fields.next().unwrap();
            match fields.next().unwrap() {
                "directory" => (name, "folder", "0"),
                "file" => (name, "file", fields.next().unwrap()),
                kind => panic!("{case}: unexpected fixture entry kind {kind}"),
            }
        })
        .collect();
    listed.sort_unstable();
    entries.sort_unstable();
    assert_eq!(listed, entries, "{case} listing");
}

struct ReplayCase<'a> {
    binary: &'a Path,
    case: &'a str,
    work: PathBuf,
    archive: String,
    expected: String,
    checksums: String,
}

impl<'a> ReplayCase<'a> {
    fn prepare(binary: &'a Path, corpus: &Path, sandbox: &Path, case: &'a str) -> Self {
        let input = corpus.join(case);
        let work = sandbox.join(case);
        fs::create_dir(&work).unwrap();
        let archive = fs::read_to_string(input.join("entry.txt")).unwrap();
        let expected = fs::read_to_string(input.join("manifest.txt")).unwrap();
        let checksums = fs::read_to_string(input.join("sha256.txt")).unwrap();
        for line in checksums.lines() {
            let (hash, name) = line.split_once("  ").unwrap();
            let source = input.join(name);
            assert_eq!(file_hash(&source), hash, "{case} input");
            fs::copy(source, work.join(name)).unwrap();
        }
        Self {
            binary,
            case,
            work,
            archive,
            expected,
            checksums,
        }
    }

    fn invoke(&self, action: &str, destination: Option<&str>, password: Option<&str>) -> Output {
        let mut args = vec![action];
        if password.is_some() {
            args.push("--password-stdin");
        }
        args.push(self.archive.trim());
        args.extend(destination);
        run(self.binary, &self.work, &args, password)
    }

    fn replay(&self) {
        let protected = self.case == "SCALE";
        let password = protected.then_some(SCALE_PASSWORD);
        let listed = self.invoke("list", None, password);
        pass(&listed, self.case);
        let volumes = if protected {
            self.checksums.lines().count()
        } else {
            1
        };
        assert_listing(&listed.stdout, &self.expected, volumes, self.case);
        pass(&self.invoke("test", None, password), self.case);
        if protected {
            self.replay_protected(password);
        } else {
            pass(&self.invoke("extract", Some("output"), None), self.case);
            assert_eq!(
                manifest(&self.work.join("output")),
                self.expected.trim_end(),
                "{} extraction",
                self.case
            );
        }
        self.verify_inputs();
        println!("case_id=DESK-P4-{} status=pass", self.case);
    }

    fn replay_protected(&self, password: Option<&str>) {
        assert!(self.archive.trim().ends_with(".002"));
        assert!(
            !self
                .invoke("extract", Some("rejected"), None)
                .status
                .success()
        );
        assert!(
            !self
                .invoke("extract", Some("rejected"), Some(WRONG_PASSWORD))
                .status
                .success()
        );
        assert!(!self.work.join("rejected").exists());
        fs::create_dir(self.work.join("Cutover Scale")).unwrap();
        let sentinel = self.work.join("Cutover Scale/preserve.txt");
        fs::write(&sentinel, b"existing output").unwrap();
        assert!(
            !self
                .invoke("extract", Some("Cutover Scale"), password)
                .status
                .success()
        );
        pass(
            &self.invoke("extract-here", None, password),
            "numbered sibling",
        );
        assert_eq!(fs::read(sentinel).unwrap(), b"existing output");
        assert_eq!(
            manifest(&self.work.join("Cutover Scale 2")),
            self.expected.trim_end()
        );
    }

    fn verify_inputs(&self) {
        no_staging(&self.work);
        for line in self.checksums.lines() {
            let (hash, name) = line.split_once("  ").unwrap();
            assert_eq!(
                file_hash(&self.work.join(name)),
                hash,
                "{} after extraction",
                self.case
            );
        }
    }
}

#[test]
#[ignore = "requires a generated cutover corpus and an installed or portable release"]
fn installed_archive_replay() {
    let binary =
        PathBuf::from(env::var_os("CRATEZIP_CUTOVER_CLI").expect("Set the release CLI path"));
    let corpus = PathBuf::from(
        env::var_os("CRATEZIP_CUTOVER_FIXTURES").expect("Set the generated cutover corpus path"),
    );
    let sandbox = tempfile::tempdir().unwrap();
    println!(
        "release_sha256={} runtime_os={} runtime_arch={}",
        file_hash(&binary),
        env::consts::OS,
        env::consts::ARCH
    );
    for case in ["7Z", "ZIP", "TAR", "TARGZ", "GZIP", "RAR5-SOLID", "SCALE"] {
        ReplayCase::prepare(&binary, &corpus, sandbox.path(), case).replay();
    }
}

fn write_fixture_metadata(case: &Path, archive: &str, expected: &str, names: &[PathBuf]) {
    fs::write(case.join("entry.txt"), archive).unwrap();
    fs::write(case.join("manifest.txt"), expected).unwrap();
    let checksums = names
        .iter()
        .map(|path| {
            format!(
                "{}  {}\n",
                file_hash(path),
                path.file_name().unwrap().to_str().unwrap()
            )
        })
        .collect::<String>();
    fs::write(case.join("sha256.txt"), checksums).unwrap();
}

#[test]
fn cli_replay_checks_generated_zip_and_protected_numbered_archive() {
    let root = tempfile::tempdir().unwrap();
    let corpus = root.path().join("corpus");
    let scratch = root.path().join("scratch");
    let sandbox = root.path().join("sandbox");
    fs::create_dir(&corpus).unwrap();
    fs::create_dir(&scratch).unwrap();
    fs::create_dir(&sandbox).unwrap();
    let data = scratch.join("payload.bin");
    fs::write(&data, payload(8192)).unwrap();
    let expected = manifest(&scratch);
    let zip = corpus.join("ZIP");
    fs::create_dir(&zip).unwrap();
    let archive = zip.join("test.zip");
    cratezip::create(&[data.clone()], &archive).unwrap();
    write_fixture_metadata(&zip, "test.zip", &expected, &[archive]);
    let scale = corpus.join("SCALE");
    cratezip::NumberedDestination {
        volume_folder: &scale,
        archive_name: "Cutover Scale.7z",
        bytes_per_volume: 1024,
    }
    .create(
        &[data],
        cratezip::CreationOptions::new(
            cratezip::CreateEncryption::Password {
                password: SCALE_PASSWORD.as_bytes(),
                hide_names: true,
            },
            Default::default(),
        ),
    )
    .unwrap();
    let mut parts = fs::read_dir(&scale)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect::<Vec<_>>();
    parts.sort();
    assert!(parts.len() > 1);
    write_fixture_metadata(&scale, "Cutover Scale.7z.002", &expected, &parts);
    let binary = Path::new(env!("CARGO_BIN_EXE_cratezip"));
    for case in ["ZIP", "SCALE"] {
        ReplayCase::prepare(binary, &corpus, &sandbox, case).replay();
    }
}
