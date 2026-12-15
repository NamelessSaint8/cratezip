#![allow(dead_code)] // Each integration test binary uses a subset of these fixtures.

#[path = "phase2.rs"]
mod prior;

#[allow(unused_imports)]
pub use prior::{digest, file_hash, has_text, no_staging, pass, payload, reference_tool, run};
use std::{env, path::Path, process::Output};

pub fn cli(root: &Path, args: &[&str], password: Option<&str>) -> Output {
    let bin = env::var_os("CRATEZIP_PHASE3_CLI")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_seven-rust").into());
    run(Path::new(&bin), root, args, password)
}

pub fn identity() {
    let bin = env::var_os("CRATEZIP_PHASE3_CLI")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_seven-rust").into());
    println!(
        "cratezip_version={} seven_rust_sha256={} desktop_feature={}",
        env!("CARGO_PKG_VERSION"),
        file_hash(Path::new(&bin)),
        cfg!(feature = "desktop"),
    );
}
