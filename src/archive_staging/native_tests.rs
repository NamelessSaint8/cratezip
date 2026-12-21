#![cfg(windows)]

use super::*;
use crate::ExtractionControl;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_READ_ATTRIBUTES, READ_CONTROL, SYNCHRONIZE, WRITE_DAC,
};

#[test]
fn cancelled_publication_restores_directory_access_before_cleanup() {
    let temp = tempfile::tempdir().unwrap();
    let directory = tempfile::tempdir_in(temp.path()).unwrap();
    let path = directory.path().to_owned();
    fs::write(path.join("member"), b"staged data").unwrap();
    let mut staging = StagedExtraction {
        acls: wim_native::RestoreAcls::default(),
        directory,
        member_paths: HashSet::new(),
    };
    // Protected discretionary ACL permitting rollback, but not directory enumeration.
    let mut descriptor = vec![1, 0, 4, 0x90];
    descriptor.extend_from_slice(&[0; 12]);
    descriptor.extend_from_slice(&20u32.to_le_bytes());
    descriptor.extend_from_slice(&[2, 0, 28, 0, 1, 0, 0, 0, 0, 0, 20, 0]);
    descriptor.extend_from_slice(
        &(WRITE_DAC | READ_CONTROL | FILE_READ_ATTRIBUTES | SYNCHRONIZE).to_le_bytes(),
    );
    descriptor.extend_from_slice(&[1, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0]);
    staging.acls.prepare(&path, &descriptor, false).unwrap();
    staging.acls.apply(|| Ok(())).unwrap();
    let denied = fs::read_dir(&path)
        .and_then(|mut entries| entries.next().transpose())
        .unwrap_err();
    assert_eq!(denied.kind(), std::io::ErrorKind::PermissionDenied);

    let control = ExtractionControl::default();
    assert!(control.cancel());
    let destination = temp.path().join("published");
    let error = control.publish(staging.path(), &destination).unwrap_err();
    assert_eq!(error.to_string(), "Extraction cancelled before publication");
    drop(staging);
    assert!(!path.try_exists().unwrap());
    assert!(!destination.try_exists().unwrap());
}
