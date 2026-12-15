#![allow(dead_code)] // Each integration test binary uses a subset of the shared fixture helpers.

use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::{env, fs};

pub const UNICODE_PASSWORD: &str = "cratezip-fixture-Ω-29";
pub const ASCII_PASSWORD: &str = "cratezip-fixture-ascii-29";
pub const WRONG_PASSWORD: &str = "cratezip-fixture-wrong-29";
pub const LEGACY_PASSWORD: &str = "seven-fixture-password";

pub fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub fn file_hash(path: &Path) -> String {
    let mut hash = Sha256::new();
    std::io::copy(&mut fs::File::open(path).unwrap(), &mut hash).unwrap();
    format!("{:x}", hash.finalize())
}

pub fn payload(len: usize) -> Vec<u8> {
    let mut state = 28571u32;
    (0..len)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8
        })
        .collect()
}

pub fn reference_tool() -> PathBuf {
    let tool =
        PathBuf::from(env::var_os("CRATEZIP_REFERENCE_7ZZ").expect("Set the pinned 7-Zip path"));
    let info = run(&tool, Path::new("."), &["i"], None);
    pass(&info, "reference preflight");
    let banner = String::from_utf8_lossy(&info.stdout);
    let banner = banner
        .lines()
        .find(|line| line.starts_with("7-Zip"))
        .unwrap();
    assert!(banner.split_whitespace().any(|word| word == "26.06"));
    println!(
        "reference_version=26.06 reference_sha256={}",
        file_hash(&tool)
    );
    tool
}

pub fn cli(root: &Path, args: &[&str], password: Option<&str>) -> Output {
    let bin = env::var_os("CRATEZIP_PHASE2_CLI")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_seven-rust").into());
    run(Path::new(&bin), root, args, password)
}

pub fn cli_identity() {
    let bin = env::var_os("CRATEZIP_PHASE2_CLI")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_seven-rust").into());
    println!(
        "cratezip_version={} seven_rust_sha256={} desktop_feature={}",
        env!("CARGO_PKG_VERSION"),
        file_hash(Path::new(&bin)),
        cfg!(feature = "desktop"),
    );
}

pub fn run(exe: &Path, root: &Path, args: &[&str], password: Option<&str>) -> Output {
    let mut child = Command::new(exe)
        .current_dir(root)
        .args(args)
        .stdin(if password.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap_or_else(|error| panic!("Launch {:?} for {}: {error}", exe.file_name(), args[0]));
    if let Some(password) = password {
        writeln!(child.stdin.take().unwrap(), "{password}").unwrap();
    }
    child.wait_with_output().unwrap()
}

pub fn pass(result: &Output, case: &str) {
    assert!(result.status.success(), "{case} returned {}", result.status);
}

pub fn has_text(result: &Output, text: &str) -> bool {
    [&result.stdout, &result.stderr]
        .into_iter()
        .any(|bytes| String::from_utf8_lossy(bytes).contains(text))
}

pub fn record(receipt: &str) {
    for password in [
        UNICODE_PASSWORD,
        ASCII_PASSWORD,
        WRONG_PASSWORD,
        LEGACY_PASSWORD,
    ] {
        assert!(
            !receipt
                .as_bytes()
                .windows(password.len())
                .any(|segment| segment == password.as_bytes()),
            "Fixture credential appeared in the receipt"
        );
    }
    print!("{receipt}");
    println!("credential_scan=pass");
}

pub fn no_staging(root: &Path) {
    assert!(!fs::read_dir(root).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".seven-extract-")
    }));
}
