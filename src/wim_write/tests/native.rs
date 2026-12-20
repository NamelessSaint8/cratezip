use crate::WimCaptureOptions;
use std::{fs, path::Path};

fn fixture_protected_dacl(path: &Path) -> Vec<u8> {
    use windows_sys::Win32::Storage::FileSystem::FILE_ALL_ACCESS;
    // Protected DACL granting full access only on this disposable test file.
    let mut descriptor = vec![1, 0, 4, 0x90];
    descriptor.extend_from_slice(&[0; 12]);
    descriptor.extend_from_slice(&20u32.to_le_bytes());
    descriptor.extend_from_slice(&[2, 0, 28, 0, 1, 0, 0, 0, 0, 0, 20, 0]);
    descriptor.extend_from_slice(&FILE_ALL_ACCESS.to_le_bytes());
    descriptor.extend_from_slice(&[1, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0]); // Everyone.
    let mut acls = crate::wim_native::RestoreAcls::default();
    acls.prepare(path, &descriptor, false).unwrap();
    acls.apply(|| Ok(())).unwrap();
    acls.commit();
    captured_dacl(path)
}

fn captured_dacl(path: &Path) -> Vec<u8> {
    let file = crate::wim_native::open_source(path, false, true).unwrap();
    let descriptor = crate::wim_native::capture_security(&file).unwrap();
    let offset = u32::from_le_bytes(descriptor[16..20].try_into().unwrap()) as usize;
    let len = u16::from_le_bytes(descriptor[offset + 2..offset + 4].try_into().unwrap()) as usize;
    descriptor[offset..offset + len].to_vec()
}

fn write_named_stream(path: &Path, name: &str, bytes: &[u8]) {
    fs::write(
        crate::archive_paths::stream_path(path, name).unwrap(),
        bytes,
    )
    .unwrap();
}

fn assert_named_stream(path: &Path, name: &str, bytes: &[u8]) {
    assert_eq!(
        fs::read(crate::archive_paths::stream_path(path, name).unwrap()).unwrap(),
        bytes
    );
}

#[test]
fn native_wim_captures_and_restores_ntfs_streams_hard_links_and_permissions() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let tree = root.join("tree");
    fs::create_dir(&tree).unwrap();
    fs::create_dir(tree.join("empty-directory")).unwrap();
    let source = tree.join("file.txt");
    fs::write(&source, b"primary data").unwrap();
    let dacl = fixture_protected_dacl(&source);
    fs::hard_link(&source, tree.join("alias.txt")).unwrap();
    write_named_stream(&source, "details", b"named stream payload");
    write_named_stream(&source, "empty", b"");
    write_named_stream(&tree, "directory-note", b"directory stream");

    let archive = root.join("native.wim");
    crate::create_with_options(
        &[tree],
        &archive,
        crate::CreateEncryption::None,
        crate::ArchiveWriteOptions {
            wim_capture: WimCaptureOptions {
                hard_links: true,
                streams: true,
                security: true,
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .unwrap();
    crate::test(&archive).unwrap();

    let output = root.join("out");
    crate::extract_with_options(
        &archive,
        &output,
        crate::ArchiveReadOptions {
            wim_streams: true,
            wim_security: true,
            ..Default::default()
        },
    )
    .unwrap();
    let file = output.join("tree/file.txt");
    let alias = output.join("tree/alias.txt");
    assert_eq!(fs::read(&file).unwrap(), b"primary data");
    assert_eq!(captured_dacl(&file), dacl);
    assert!(output.join("tree/empty-directory").is_dir());
    assert_named_stream(&file, "details", b"named stream payload");
    assert_named_stream(&alias, "details", b"named stream payload");
    assert_named_stream(&file, "empty", b"");
    assert_named_stream(&output.join("tree"), "directory-note", b"directory stream");
    fs::write(&alias, b"modified through hard link").unwrap();
    assert_eq!(fs::read(file).unwrap(), b"modified through hard link");
}

#[test]
fn editing_numbered_wim_root_replaces_its_named_streams() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let image = root.join("1");
    fs::create_dir(&image).unwrap();
    fs::write(image.join("file.txt"), b"payload").unwrap();
    write_named_stream(&image, "root-note", b"old root stream");
    let archive = root.join("root.wim");
    let options = crate::WimImageOptions {
        show_number: true,
        ..Default::default()
    };
    let capture = WimCaptureOptions {
        streams: true,
        ..Default::default()
    };
    crate::create_with_options(
        std::slice::from_ref(&image),
        &archive,
        crate::CreateEncryption::None,
        crate::ArchiveWriteOptions {
            wim: Some(options),
            wim_capture: capture,
            ..Default::default()
        },
    )
    .unwrap();
    write_named_stream(&image, "root-note", b"new root stream");
    crate::edit_wim_with_capture(
        &archive,
        crate::ArchiveEdit::AddOrReplace(&[image]),
        options,
        capture,
    )
    .unwrap();
    crate::test(&archive).unwrap();
    let output = root.join("out");
    crate::extract_with_options(
        &archive,
        &output,
        crate::ArchiveReadOptions {
            wim: Some(options),
            wim_streams: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_named_stream(&output.join("1"), "root-note", b"new root stream");
    assert_eq!(fs::read(output.join("1/file.txt")).unwrap(), b"payload");
}

#[test]
fn native_wim_captures_and_restores_relative_symbolic_links() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let tree = root.join("tree");
    fs::create_dir(&tree).unwrap();
    fs::write(tree.join("file.txt"), b"link target").unwrap();
    std::os::windows::fs::symlink_file("file.txt", tree.join("link.txt")).unwrap();

    let archive = root.join("links.wim");
    crate::create_with_options(
        &[tree],
        &archive,
        crate::CreateEncryption::None,
        crate::ArchiveWriteOptions {
            wim_capture: WimCaptureOptions {
                symlinks: true,
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .unwrap();
    let output = root.join("out");
    crate::extract_with_options(
        &archive,
        &output,
        crate::ArchiveReadOptions {
            wim_links: true,
            ..Default::default()
        },
    )
    .unwrap();
    let link = output.join("tree/link.txt");
    assert_eq!(fs::read_link(&link).unwrap(), Path::new("file.txt"));
    assert_eq!(fs::read(link).unwrap(), b"link target");
}
