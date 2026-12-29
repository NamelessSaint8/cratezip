use super::*;

#[test]
fn collected_names_preserve_relative_paths_and_sorted_preorder() {
    let temp = tempfile::tempdir_in(".").unwrap();
    let root = PathBuf::from(temp.path().file_name().unwrap()).join("nested/./tree");
    fs::create_dir_all(root.join("middle")).unwrap();
    fs::write(root.join("z.txt"), b"z").unwrap();
    fs::write(root.join("middle/b.txt"), b"b").unwrap();
    fs::write(root.join("a.txt"), b"a").unwrap();
    let paths = [root.clone()];
    let relative = InputPaths::Relative(&paths).entries(false).unwrap();
    let basenames = InputPaths::Basenames(&paths).entries(false).unwrap();
    let prefix = format!(
        "{}/nested/",
        temp.path().file_name().unwrap().to_str().unwrap()
    );
    let expected = [
        "tree",
        "tree/a.txt",
        "tree/middle",
        "tree/middle/b.txt",
        "tree/z.txt",
    ];
    assert_eq!(
        basenames
            .iter()
            .map(|entry| entry.name.as_str())
            .collect::<Vec<_>>(),
        expected
    );
    for (absolute, relative) in basenames.iter().zip(&relative) {
        assert_eq!(relative.name, format!("{prefix}{}", absolute.name));
        assert_eq!(relative.path, absolute.path);
        assert_eq!(relative.directory, absolute.directory);
        assert_eq!(relative.size, absolute.size);
        assert_eq!(relative.modified, absolute.modified);
    }
    assert_eq!(relative.len(), expected.len());
    assert_eq!(relative[0].path, root);
}

#[test]
fn source_with_no_filename_uses_its_resolved_folder() {
    let temp = tempfile::tempdir().unwrap();
    let child = temp.path().join("child");
    fs::create_dir(&child).unwrap();
    let unresolved = child.join("..");
    assert!(unresolved.file_name().is_none());
    let entries = InputPaths::Basenames(&[unresolved]).entries(false).unwrap();
    let canonical = temp.path().canonicalize().unwrap();
    assert_eq!(entries[0].path, canonical);
    assert_eq!(
        entries[0].name,
        canonical.file_name().unwrap().to_str().unwrap()
    );
    assert_eq!(entries[1].path, canonical.join("child"));
}

#[cfg(unix)]
#[test]
fn source_admission_rejects_non_unicode_relative_components() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    let temp = tempfile::tempdir_in(".").unwrap();
    let root = PathBuf::from(temp.path().file_name().unwrap());
    let directory = root.join(OsString::from_vec(b"invalid-\xff".to_vec()));
    let paths = [directory.join("valid.txt")];
    let error = InputPaths::Relative(&paths).entries(false).err().unwrap();
    assert_eq!(error.to_string(), "Archive names must be valid Unicode");
    #[cfg(target_os = "linux")]
    {
        fs::create_dir(&directory).unwrap();
        fs::write(&paths[0], b"data").unwrap();
        let admitted = InputPaths::Basenames(&paths).entries(false).unwrap();
        assert_eq!(admitted[0].name, "valid.txt");
    }
}

#[cfg(unix)]
#[test]
fn directory_symlink_is_admitted_only_as_a_link() {
    let temp = tempfile::tempdir().unwrap();
    let target = temp.path().join("target");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("child"), b"untouched").unwrap();
    let link = temp.path().join("link");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let paths = [link];
    let inputs = InputPaths::Basenames(&paths);
    assert!(inputs.entries(false).is_err());
    let entries = inputs.entries(true).unwrap();
    assert_eq!(entries.len(), 1);
    assert!(entries[0].symlink);
    assert!(!entries[0].directory);
    assert_eq!(entries[0].path, paths[0]);
}

#[test]
fn copying_input_rejects_changes_to_the_collected_size() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    fs::write(&source, b"abc").unwrap();
    let entries = InputPaths::Basenames(std::slice::from_ref(&source))
        .entries(false)
        .unwrap();
    let mut output = Vec::new();
    entries[0].copy_to(&mut output, None).unwrap();
    assert_eq!(output, b"abc");
    for bytes in [b"ab".as_slice(), b"abcd".as_slice()] {
        fs::write(&source, bytes).unwrap();
        assert!(entries[0].copy_to(&mut io::sink(), None).is_err());
    }
}
