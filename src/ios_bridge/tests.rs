use super::*;
use std::{fs, path::PathBuf, ptr};

struct Control(*mut ExtractionControl);

impl Control {
    fn new() -> Self {
        let control = seven_ios_control_new();
        assert!(!control.is_null());
        Self(control)
    }

    fn run(&self, mode: i32, source: &Path, destination: &Path) -> String {
        let source = path_string(source);
        let destination = path_string(destination);
        message(unsafe { seven_ios_run_request(&self.request(mode, &source, &destination)) })
    }

    fn request(&self, mode: i32, source: &CStr, destination: &CStr) -> CrateZipArchiveRequest {
        CrateZipArchiveRequest {
            mode,
            source: source.as_ptr(),
            destination: destination.as_ptr(),
            password: c"".as_ptr(),
            control: self.0,
        }
    }

    fn cancel(&self) {
        unsafe { seven_ios_control_cancel(self.0) };
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        unsafe { seven_ios_control_free(self.0) };
    }
}

fn path_string(path: &Path) -> CString {
    CString::new(path.to_str().unwrap()).unwrap()
}

fn message(value: *mut c_char) -> String {
    assert!(!value.is_null());
    let text = unsafe { CStr::from_ptr(value) }.to_str().map(str::to_owned);
    unsafe { seven_ios_free(value) };
    text.unwrap()
}

struct Fixture {
    lab: tempfile::TempDir,
    source: PathBuf,
    archive: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let lab = tempfile::tempdir().unwrap();
        let source = lab.path().join("input");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("alpha.txt"), b"actual archive payload\0\xff").unwrap();
        fs::write(source.join("日本語.txt"), b"another file").unwrap();
        let archive = lab.path().join("Archive.zip");
        Self {
            lab,
            source,
            archive,
        }
    }

    fn create(&self) {
        assert_eq!(
            Control::new().run(1, &self.source, &self.archive),
            "Finished: 2 entries"
        );
        assert!(self.archive.is_file());
    }

    fn verify_payload(&self, output: &Path) {
        for name in ["alpha.txt", "日本語.txt"] {
            assert_eq!(
                fs::read(output.join(name)).unwrap(),
                fs::read(self.source.join(name)).unwrap()
            );
        }
    }
}

#[test]
fn ios_abi_creates_browses_and_extracts_real_archive() {
    let fixture = Fixture::new();
    fixture.create();
    let output = fixture.lab.path().join("Extracted");
    let listed = Control::new().run(2, &fixture.archive, &output);
    assert_eq!(listed, "ZIP · 1 volume(s)\nalpha.txt\n日本語.txt");
    assert_eq!(
        Control::new().run(0, &fixture.archive, &output),
        "Extracted 2 entries"
    );
    fixture.verify_payload(&output);

    let original = fs::read(&fixture.archive).unwrap();
    let existing = Control::new().run(1, &fixture.source, &fixture.archive);
    assert!(existing.starts_with("Error:"), "{existing}");
    assert_eq!(fs::read(&fixture.archive).unwrap(), original);
    let invalid = Control::new().run(1, &fixture.archive, &fixture.lab.path().join("invalid.zip"));
    assert!(invalid.starts_with("Error:"), "{invalid}");
    assert!(!fixture.lab.path().join("invalid.zip").exists());
}

#[test]
fn ios_abi_cancelled_extraction_does_not_publish() {
    let fixture = Fixture::new();
    fixture.create();
    let original = fs::read(&fixture.archive).unwrap();
    let output = fixture.lab.path().join("Cancelled");
    let control = Control::new();
    control.cancel();
    let cancelled = control.run(0, &fixture.archive, &output);
    assert!(
        cancelled.starts_with("Error:") && cancelled.contains("cancelled"),
        "{cancelled}"
    );
    assert!(!output.exists());
    assert_eq!(fs::read(&fixture.archive).unwrap(), original);
    assert!(fs::read_dir(fixture.lab.path()).unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".seven-extract-")
    }));
}

#[test]
fn ios_abi_rejects_missing_and_invalid_arguments() {
    let fixture = Fixture::new();
    fixture.create();
    let output = fixture.lab.path().join("Untouched");
    let source = path_string(&fixture.archive);
    let destination = path_string(&output);
    let control = Control::new();
    let request = control.request(0, &source, &destination);
    assert_eq!(
        message(unsafe { seven_ios_run_request(ptr::null()) }),
        "Error: Missing archive operation request"
    );
    for missing in [
        CrateZipArchiveRequest {
            source: ptr::null(),
            ..request
        },
        CrateZipArchiveRequest {
            destination: ptr::null(),
            ..request
        },
        CrateZipArchiveRequest {
            password: ptr::null(),
            ..request
        },
    ] {
        let error = message(unsafe { seven_ios_run_request(&missing) });
        assert_eq!(error, "Error: Missing archive operation arguments");
    }
    let invalid = CString::new(vec![0xff]).unwrap();
    for invalid_request in [
        CrateZipArchiveRequest {
            source: invalid.as_ptr(),
            ..request
        },
        CrateZipArchiveRequest {
            destination: invalid.as_ptr(),
            ..request
        },
    ] {
        let error = message(unsafe { seven_ios_run_request(&invalid_request) });
        assert!(
            error.starts_with("Error:") && error.contains("utf-8"),
            "{error}"
        );
    }
    let missing_control = message(unsafe {
        seven_ios_run_request(&CrateZipArchiveRequest {
            control: ptr::null(),
            ..request
        })
    });
    assert_eq!(missing_control, "Error: Missing extraction control");
    assert_eq!(
        control.run(99, &fixture.archive, &output),
        "Error: Unknown operation"
    );
    assert!(!output.exists());
    unsafe {
        seven_ios_control_cancel(ptr::null());
        seven_ios_control_free(ptr::null_mut());
        seven_ios_free(ptr::null_mut());
    }
}

#[test]
fn ios_abi_browses_and_opens_password_protected_archive() {
    let fixture = Fixture::new();
    let archive = fixture.lab.path().join("Protected.7z");
    let password = c"fixture-秘密";
    crate::create_with_encryption(
        &[
            fixture.source.join("alpha.txt"),
            fixture.source.join("日本語.txt"),
        ],
        &archive,
        crate::CreateEncryption::Password {
            password: password.to_bytes(),
            hide_names: true,
        },
    )
    .unwrap();
    let output = fixture.lab.path().join("Decrypted");
    let source = path_string(&archive);
    let destination = path_string(&output);
    let run = |mode, password: &CStr| {
        let control = Control::new();
        let request = CrateZipArchiveRequest {
            password: password.as_ptr(),
            ..control.request(mode, &source, &destination)
        };
        message(unsafe { seven_ios_run_request(&request) })
    };
    let denied = run(0, c"wrong");
    assert!(denied.starts_with("Error:"), "{denied}");
    assert!(!output.exists());
    let listed = run(2, password);
    assert!(
        listed.contains("alpha.txt") && listed.contains("日本語.txt"),
        "{listed}"
    );
    assert_eq!(run(0, password), "Extracted 2 entries");
    fixture.verify_payload(&output);
}

#[test]
fn legacy_ios_abi_remains_compatible_with_real_archives() {
    let fixture = Fixture::new();
    let source = path_string(&fixture.source);
    let archive = path_string(&fixture.archive);
    let output = fixture.lab.path().join("Legacy");
    let destination = path_string(&output);
    let control = Control::new();
    let run = |mode, source: &CStr, destination: &CStr| {
        message(unsafe {
            seven_ios_run(
                mode,
                source.as_ptr(),
                destination.as_ptr(),
                c"".as_ptr(),
                control.0,
            )
        })
    };
    assert_eq!(run(1, &source, &archive), "Finished: 2 entries");
    assert_eq!(
        run(2, &archive, &destination),
        "ZIP · 1 volume(s)\nalpha.txt\n日本語.txt"
    );
    assert_eq!(run(0, &archive, &destination), "Extracted 2 entries");
    fixture.verify_payload(&output);
}

#[test]
fn ios_abi_reports_truncated_archive_listing() {
    let fixture = Fixture::new();
    let mut zip = zip::ZipWriter::new(fs::File::create(&fixture.archive).unwrap());
    let settings =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for index in 0..1026 {
        zip.start_file(format!("member-{index:04}.txt"), settings)
            .unwrap();
    }
    zip.finish().unwrap();
    let listed = Control::new().run(2, &fixture.archive, &fixture.lab.path().join("Unused"));
    assert_eq!(listed.lines().count(), 1026);
    assert!(listed.contains("member-1023.txt"));
    assert!(!listed.contains("member-1024.txt"));
    assert!(listed.ends_with("2 more entries"));
}
