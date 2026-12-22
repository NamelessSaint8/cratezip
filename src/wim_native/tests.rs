use super::*;
use std::{fs, path::PathBuf};

#[test]
fn native_junction_requires_a_local_drive_and_resolves_an_existing_directory() {
    let temp = tempfile::tempdir().unwrap();
    let target = temp.path().join("target");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("file.txt"), b"junction payload").unwrap();
    let junction = temp.path().join("junction");
    for invalid in [
        Path::new("relative"),
        Path::new(r"\\server\share\directory"),
    ] {
        let error = create_junction(invalid, &junction).unwrap_err();
        assert!(format!("{error:#}").contains("WIM junction target must use a local drive"));
        assert!(!junction.exists());
    }

    // Exercise the ordinary drive-prefix path as well as the verbatim
    // canonical path used when publishing an archived junction.
    let canonical = target.canonicalize().unwrap();
    let target = canonical.to_string_lossy();
    let target = PathBuf::from(target.strip_prefix(r"\\?\").unwrap_or(&target));
    create_junction(&target, &junction).unwrap();
    assert_eq!(
        fs::read(junction.join("file.txt")).unwrap(),
        b"junction payload"
    );
    assert_eq!(junction.canonicalize().unwrap(), canonical);
    fs::remove_dir(junction).unwrap();
    assert_eq!(
        fs::read(canonical.join("file.txt")).unwrap(),
        b"junction payload"
    );
}

#[test]
fn named_stream_enumeration_reports_nonexistent_source() {
    let temp = tempfile::tempdir().unwrap();
    assert!(named_streams(&temp.path().join("absent")).is_err());
}
