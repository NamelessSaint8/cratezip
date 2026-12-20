use super::*;
use std::{
    fs::{self, File},
    os::unix::{net::UnixStream, process::ExitStatusExt},
    path::Path,
    time::Instant,
};

fn fixture(marker: &Path) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args([
        "--exact",
        "android_worker::tests::worker_fixture",
        "--ignored",
        "--nocapture",
    ]);
    command.env("CRATEZIP_WORKER_MARKER", marker);
    command
}

#[test]
#[ignore = "subprocess for the supervisor tests"]
fn worker_fixture() {
    let marker = std::env::var_os("CRATEZIP_WORKER_MARKER").unwrap();
    fs::write(marker, b"worker started").unwrap();
    if std::env::var_os("CRATEZIP_WORKER_EXIT").is_some() {
        println!("native output");
        eprintln!("native diagnostics");
        std::process::exit(23);
    }
    thread::sleep(Duration::from_secs(15));
    std::process::exit(99);
}

#[test]
fn preserves_child_status_and_streams_without_control_eof() {
    let lab = tempfile::tempdir().unwrap();
    let (reader, writer) = UnixStream::pair().unwrap();
    let mut command = fixture(&lab.path().join("ready"));
    let stdout = lab.path().join("stdout");
    let stderr = lab.path().join("stderr");
    command
        .env("CRATEZIP_WORKER_EXIT", "1")
        .stdout(File::create(&stdout).unwrap())
        .stderr(File::create(&stderr).unwrap());
    let status = supervise(command, reader).unwrap();
    drop(writer);
    assert_eq!(status.code(), Some(23));
    assert!(
        fs::read_to_string(stdout)
            .unwrap()
            .contains("native output")
    );
    assert!(
        fs::read_to_string(stderr)
            .unwrap()
            .contains("native diagnostics")
    );
}

#[test]
fn control_eof_kills_and_reaps_running_child() {
    let lab = tempfile::tempdir().unwrap();
    let marker = lab.path().join("ready");
    let (reader, writer) = UnixStream::pair().unwrap();
    let command = fixture(&marker);
    let worker = thread::spawn(move || supervise(command, reader));
    let deadline = Instant::now() + Duration::from_secs(5);
    while !marker.exists() {
        assert!(Instant::now() < deadline, "Worker did not start");
        thread::sleep(Duration::from_millis(10));
    }
    drop(writer);
    let status = worker.join().unwrap().unwrap();
    assert_eq!(status.signal(), Some(9));
}

#[test]
fn early_control_eof_and_spawn_failure_are_handled() {
    let lab = tempfile::tempdir().unwrap();
    let status = supervise(fixture(&lab.path().join("ready")), io::empty()).unwrap();
    assert_eq!(status.signal(), Some(9));
    let error = supervise(Command::new(lab.path().join("missing")), io::empty()).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
}
