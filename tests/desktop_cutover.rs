#[path = "support/phase3.rs"]
mod support;

use std::{env, fs, path::PathBuf};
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
        let input = corpus.join(case);
        let work = sandbox.path().join(case);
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
        let protected = case == "SCALE";
        let password = protected.then_some(SCALE_PASSWORD);
        let invoke = |action, destination: Option<&str>, password: Option<&str>| {
            let mut args = vec![action];
            if password.is_some() {
                args.push("--password-stdin");
            }
            args.push(archive.trim());
            args.extend(destination);
            run(&binary, &work, &args, password)
        };

        let listed = invoke("list", None, password);
        pass(&listed, case);
        let volumes = if protected {
            checksums.lines().count()
        } else {
            1
        };
        assert_listing(&listed.stdout, &expected, volumes, case);
        pass(&invoke("test", None, password), case);

        if protected {
            assert!(archive.trim().ends_with(".002"));
            assert!(!invoke("extract", Some("rejected"), None).status.success());
            assert!(
                !invoke("extract", Some("rejected"), Some(WRONG_PASSWORD))
                    .status
                    .success()
            );
            assert!(!work.join("rejected").exists());
            fs::create_dir(work.join("Cutover Scale")).unwrap();
            let sentinel = work.join("Cutover Scale/preserve.txt");
            fs::write(&sentinel, b"existing output").unwrap();
            assert!(
                !invoke("extract", Some("Cutover Scale"), password)
                    .status
                    .success()
            );
            pass(&invoke("extract-here", None, password), "numbered sibling");
            assert_eq!(fs::read(sentinel).unwrap(), b"existing output");
            assert_eq!(manifest(&work.join("Cutover Scale 2")), expected.trim_end());
        } else {
            pass(&invoke("extract", Some("output"), None), case);
            assert_eq!(
                manifest(&work.join("output")),
                expected.trim_end(),
                "{case}"
            );
        }
        no_staging(&work);
        for line in checksums.lines() {
            let (hash, name) = line.split_once("  ").unwrap();
            assert_eq!(file_hash(&work.join(name)), hash, "{case} after extraction");
        }
        println!("case_id=DESK-P4-{case} status=pass");
    }
}
