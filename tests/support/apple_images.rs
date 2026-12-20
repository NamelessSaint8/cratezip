use cratezip::{ArchiveInfo, EntryKind, inspect, test};
use std::{fs, path::Path};

pub fn inspect_tested(image: &Path) -> ArchiveInfo {
    let info = inspect(image).unwrap();
    assert_eq!(test(image).unwrap(), info.entries.len());
    info
}

pub fn assert_alias_listed(info: &ArchiveInfo) {
    assert!(
        info.entries
            .iter()
            .any(|entry| entry.name == "Applications" && entry.kind == EntryKind::Special)
    );
}

pub fn assert_extracted_files(out: &Path, expected: &[u8]) {
    assert_eq!(fs::read(out.join("nested/data.txt")).unwrap(), expected);
    assert_eq!(fs::read(out.join("empty.txt")).unwrap(), b"");
    assert!(fs::symlink_metadata(out.join("Applications")).is_err());
}
