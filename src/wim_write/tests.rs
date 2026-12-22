use super::*;
use crate::{ArchiveEdit, ArchiveSource, edit_wim_archive};
use std::{fs, path::Path};

fn descriptor(rid: u8) -> Vec<u8> {
    // Self-relative Windows descriptor with a single owner SID, S-1-5-<rid>.
    let mut bytes = vec![1, 0, 0, 0x80];
    for offset in [20u32, 0, 0, 0] {
        bytes.extend_from_slice(&offset.to_le_bytes());
    }
    bytes.extend_from_slice(&[1, 1, 0, 0, 0, 0, 0, 5, rid, 0, 0, 0]);
    bytes
}

fn security_table(descriptors: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = vec![0; 4];
    bytes.extend_from_slice(&(descriptors.len() as u32).to_le_bytes());
    for descriptor in descriptors {
        bytes.extend_from_slice(&(descriptor.len() as u64).to_le_bytes());
    }
    for descriptor in descriptors {
        bytes.extend_from_slice(descriptor);
    }
    bytes.resize(bytes.len().next_multiple_of(8), 0);
    let len = bytes.len() as u32;
    bytes[..4].copy_from_slice(&len.to_le_bytes());
    bytes
}

fn add_fixture_file(writer: &mut WimWriter<'_>, image: usize, path: &Path, previous: EditDentry) {
    let member = previous.entry.path.clone();
    let metadata = path.metadata().unwrap();
    let item = InputEntry {
        path: path.to_owned(),
        name: member.clone(),
        directory: false,
        symlink: false,
        size: metadata.len(),
        modified: metadata.modified().ok(),
    };
    writer
        .add(
            MemberPath {
                image,
                name: &member,
            },
            &item,
            Some(previous),
        )
        .unwrap();
}

fn write_fixture<T>(
    archive: &Path,
    images: Vec<EditImage>,
    capture: WimCaptureOptions,
    populate: impl FnOnce(&mut WimWriter<'_>) -> T,
) -> T {
    let mut file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(archive)
        .unwrap();
    let mut writer = WimWriter::new(
        &mut file,
        EditMetadata {
            guid: [7; 16],
            flags: 0,
            boot_index: 0,
            integrity: false,
            xml: Vec::new(),
            images,
        },
        capture,
    )
    .unwrap();
    let result = populate(&mut writer);
    writer.finish().unwrap();
    result
}

#[test]
fn moved_hard_links_translate_and_deduplicate_security_descriptors() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path();
    let first = path.join("first");
    let second = path.join("second");
    fs::write(&first, b"source payload").unwrap();
    fs::hard_link(&first, &second).unwrap();
    let retained = path.join("retained");
    let twin = path.join("twin");
    fs::write(&retained, b"destination payload").unwrap();
    fs::hard_link(&retained, &twin).unwrap();

    let shared = descriptor(18);
    let other = descriptor(19);
    let mut source_image = empty_image();
    source_image.security = security_table(&[shared.clone(), other.clone()]);
    let mut destination_image = empty_image();
    destination_image.security = security_table(std::slice::from_ref(&shared));
    let archive = path.join("secured.wim");
    write_fixture(
        &archive,
        vec![source_image, destination_image],
        WimCaptureOptions {
            hard_links: true,
            ..Default::default()
        },
        |writer| {
            for (image, path, member, id) in [
                (0, &first, "folder/first", 1),
                (0, &second, "folder/second", 1),
                (0, &retained, "folder/shared", 0),
                (1, &retained, "retained", 0),
                (1, &twin, "twin", 0),
            ] {
                let mut record = entry(member.to_owned(), false, 0);
                record.entry.security_id = Some(id);
                add_fixture_file(writer, image, path, record);
            }
        },
    );

    edit_wim_archive(
        &archive,
        ArchiveEdit::Rename {
            from: "1/folder",
            to: "2/moved",
        },
        WimImageOptions {
            show_number: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_moved_security_and_links(&archive, &[shared, other]);

    let out = path.join("extract");
    crate::extract(&archive, &out).unwrap();
    fs::write(out.join("2/moved/first"), b"changed").unwrap();
    assert_eq!(fs::read(out.join("2/moved/second")).unwrap(), b"changed");
    assert_eq!(
        fs::read(out.join("2/retained")).unwrap(),
        b"destination payload"
    );
}

fn assert_moved_security_and_links(archive: &Path, descriptors: &[Vec<u8>]) {
    let (_, metadata) =
        WimArchive::open_for_edit(ArchiveSource::open(archive).unwrap(), archive).unwrap();
    let destination = &metadata.images[1];
    assert_eq!(destination.security, security_table(descriptors));
    let find = |name: &str| {
        &destination
            .items
            .iter()
            .find(|item| item.entry.path == name)
            .unwrap()
            .entry
    };
    let first = find("moved/first");
    let second = find("moved/second");
    let retained = find("retained");
    assert_eq!(first.security_id, Some(1));
    assert_eq!(second.security_id, Some(1));
    assert_eq!(find("moved/shared").security_id, Some(0));
    assert_eq!(first.hard_link_group, second.hard_link_group);
    assert_ne!(first.hard_link_group, retained.hard_link_group);
    assert_eq!(retained.hard_link_group, find("twin").hard_link_group);
}

#[test]
fn editing_unnamed_data_preserves_an_archived_named_stream() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let input = root.join("file.txt");
    fs::write(&input, b"before").unwrap();
    let archive = root.join("streams.wim");
    let stream = b"named stream payload";
    let hash = write_fixture(
        &archive,
        vec![empty_image()],
        WimCaptureOptions::default(),
        |writer| {
            let hash = writer
                .store_file(stream.as_slice(), stream.len() as u64)
                .unwrap();
            let mut previous = entry("file.txt".to_owned(), false, 0);
            previous.entry.streams.push(burnout_wim::ExtraStream {
                name: "details".to_owned(),
                hash,
            });
            add_fixture_file(writer, 0, &input, previous);
            hash
        },
    );

    fs::write(&input, b"updated").unwrap();
    edit_wim_archive(
        &archive,
        ArchiveEdit::Update {
            member: "file.txt",
            input: &input,
        },
        WimImageOptions::default(),
    )
    .unwrap();
    let (mut reader, metadata) =
        WimArchive::open_for_edit(ArchiveSource::open(&archive).unwrap(), &archive).unwrap();
    let record = &metadata.images[0].items[0].entry;
    assert_eq!(record.hash, [0; 20]);
    assert_eq!(record.streams.len(), 2);
    assert_eq!(record.streams[0].name, "");
    assert_eq!(record.streams[1].name, "details");
    assert_eq!(record.streams[1].hash, hash);
    let mut restored = Vec::new();
    let copied = reader.copy_edit_blob(&hash, &mut restored, u64::MAX);
    assert_eq!(copied.unwrap(), stream.len() as u64);
    assert_eq!(restored, stream);
    let out = root.join("out");
    let options = crate::ArchiveReadOptions {
        wim_streams: true,
        ..Default::default()
    };
    let extracted = crate::extract_with_options(&archive, &out, options);
    #[cfg(windows)]
    {
        extracted.unwrap();
        assert_eq!(
            fs::read(out.join("file.txt:details:$DATA")).unwrap(),
            stream
        );
    }
    #[cfg(not(windows))]
    {
        assert!(
            format!("{:#}", extracted.unwrap_err())
                .contains("NTFS stream and ACL extraction requires Windows")
        );
        assert!(!out.exists());
    }
}

#[cfg(unix)]
#[test]
fn capture_replaces_unix_tag_without_discarding_other_tags() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let input = root.join("file.txt");
    fs::write(&input, b"before").unwrap();
    fs::set_permissions(&input, fs::Permissions::from_mode(0o640)).unwrap();
    let archive = root.join("tags.wim");
    let capture = WimCaptureOptions {
        unix_data: true,
        ..Default::default()
    };
    let other_tag = [1, 2, 3, 4, 4, 0, 0, 0, 9, 8, 7, 6, 0, 0, 0, 0];
    write_fixture(&archive, vec![empty_image()], capture, |writer| {
        let mut previous = entry("file.txt".to_owned(), false, 0);
        previous.extra.tagged.extend(other_tag);
        add_fixture_file(writer, 0, &input, previous);
    });

    fs::set_permissions(&input, fs::Permissions::from_mode(0o600)).unwrap();
    crate::edit_wim_with_capture(
        &archive,
        ArchiveEdit::Update {
            member: "file.txt",
            input: &input,
        },
        WimImageOptions::default(),
        capture,
    )
    .unwrap();
    let (_, metadata) =
        WimArchive::open_for_edit(ArchiveSource::open(&archive).unwrap(), &archive).unwrap();
    let tagged = &metadata.images[0].items[0].extra.tagged;
    assert_eq!(&tagged[..other_tag.len()], &other_tag);
    let unix = &tagged[other_tag.len()..];
    assert_eq!(unix.len(), 24);
    assert_eq!(&unix[..4], &0x337d_d873u32.to_le_bytes());
    assert_eq!(
        u32::from_le_bytes(unix[16..20].try_into().unwrap()) & 0o777,
        0o600
    );
}

#[test]
fn conflicting_archived_hard_link_data_is_not_published() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let archive = root.join("conflicting.wim");
    write_fixture(
        &archive,
        vec![empty_image()],
        WimCaptureOptions::default(),
        |writer| {
            for (name, bytes) in [
                ("first", b"first payload".as_slice()),
                ("second", b"second payload"),
            ] {
                let mut record = entry(name.to_owned(), false, 0);
                record.entry.hard_link_group = 1;
                record.entry.hash = writer.store_file(bytes, bytes.len() as u64).unwrap();
                writer.images[0].insert_member(record, name).unwrap();
            }
        },
    );
    let output = root.join("out");
    let error = crate::extract(&archive, &output).unwrap_err();
    assert!(
        format!("{error:#}").contains("Conflicting WIM hard-link data"),
        "{error:#}"
    );
    assert!(!output.exists());
}

#[test]
fn archived_junction_restoration_respects_platform_support() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let source = root.join("file.txt");
    fs::write(&source, b"junction target").unwrap();
    let archive = root.join("junction.wim");
    write_fixture(
        &archive,
        vec![empty_image()],
        WimCaptureOptions::default(),
        |writer| {
            writer.flags = crate::wim_image::REPARSE_FIXUP;
            add_fixture_file(
                writer,
                0,
                &source,
                entry("directory/file.txt".to_owned(), false, 0),
            );
            // Mount-point reparse data contains an 8-byte name header and the
            // substitute name using WIM's image-relative drive fixup.
            let target: Vec<_> = "\\??\\C:\\directory"
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect();
            let length = target.len() as u16;
            let mut data = vec![0; 8];
            data[2..4].copy_from_slice(&length.to_le_bytes());
            data.extend(target);
            let hash = writer
                .store_file(data.as_slice(), data.len() as u64)
                .unwrap();
            for name in ["junction", "junction-alias"] {
                let mut record = entry(name.to_owned(), false, 0);
                record.entry.attributes = burnout_wim::ATTRIBUTE_REPARSE_POINT;
                record.entry.reparse_tag = Some(crate::wim_links::JUNCTION_TAG);
                record.entry.hash = hash;
                writer.images[0].insert_member(record, name).unwrap();
            }
        },
    );
    let output = root.join("out");
    let result = crate::extract_with_options(
        &archive,
        &output,
        crate::ArchiveReadOptions {
            wim_links: true,
            ..Default::default()
        },
    );
    #[cfg(windows)]
    {
        result.unwrap();
        let target = output.join("directory").canonicalize().unwrap();
        for name in ["junction", "junction-alias"] {
            assert_eq!(output.join(name).canonicalize().unwrap(), target);
            assert_eq!(
                fs::read(output.join(name).join("file.txt")).unwrap(),
                b"junction target"
            );
        }
    }
    #[cfg(not(windows))]
    {
        let error = result.unwrap_err();
        assert!(
            format!("{error:#}").contains("WIM junction restoration requires Windows"),
            "{error:#}"
        );
        assert!(!output.exists());
    }
}

#[test]
fn numbered_wim_link_cannot_resolve_a_target_in_another_image() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let source = root.join("target.txt");
    fs::write(&source, b"other image data").unwrap();
    let archive = root.join("numbered-link.wim");
    write_fixture(
        &archive,
        vec![empty_image(), empty_image()],
        WimCaptureOptions::default(),
        |writer| {
            add_fixture_file(writer, 0, &source, entry("target.txt".to_owned(), false, 0));
            let data =
                crate::wim_links::encode(Path::new("link.txt"), Path::new("target.txt")).unwrap();
            let mut record = entry("link.txt".to_owned(), false, 0);
            record.entry.attributes = burnout_wim::ATTRIBUTE_REPARSE_POINT;
            record.entry.reparse_tag = Some(crate::wim_links::SYMLINK_TAG);
            record.entry.hash = writer
                .store_file(data.as_slice(), data.len() as u64)
                .unwrap();
            writer.images[1].insert_member(record, "link.txt").unwrap();
        },
    );
    let output = root.join("out");
    let error = crate::extract_with_options(
        &archive,
        &output,
        crate::ArchiveReadOptions {
            wim_links: true,
            ..Default::default()
        },
    )
    .unwrap_err();
    assert!(format!("{error:#}").contains("WIM symbolic link target is absent"));
    assert!(!output.exists());
}

#[test]
fn resource_hashing_writer_forwards_flush_without_changing_digest() {
    let mut bytes = Vec::new();
    let mut buffered = io::BufWriter::new(&mut bytes);
    let mut writer = HashingWriter::new(&mut buffered);
    writer.write_all(b"hashed resource").unwrap();
    writer.flush().unwrap();
    let (count, digest) = writer.finish();
    assert!(buffered.buffer().is_empty());
    assert_eq!(count, 15);
    assert_eq!(digest, sha1(b"hashed resource"));
    drop(buffered);
    assert_eq!(bytes, b"hashed resource");
}

#[test]
fn discarded_wim_member_still_verifies_its_checksum() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let source = root.join("payload.txt");
    fs::write(&source, b"original resource payload").unwrap();
    let archive = root.join("corrupt.wim");
    crate::create(&[source], &archive).unwrap();
    let mut bytes = fs::read(&archive).unwrap();
    let table = burnout_wim::Header::parse(&bytes, "corrupt.wim")
        .unwrap()
        .offset_table;
    let entries = burnout_wim::parse_blobs(
        &bytes[table.offset as usize..(table.offset + table.stored_bytes) as usize],
        "corrupt.wim",
    )
    .unwrap();
    let blob = entries.iter().find(|blob| !blob.is_metadata()).unwrap();
    bytes[blob.resource.offset as usize] ^= 1;
    fs::write(&archive, bytes).unwrap();

    let (mut reader, _, _) = WimArchive::open(
        ArchiveSource::open(&archive).unwrap(),
        &archive,
        Default::default(),
        true,
    )
    .unwrap();
    let error = reader.write_members::<io::Sink>(|_| Ok(None)).unwrap_err();
    assert!(
        format!("{error:#}").contains("WIM file checksum or length mismatch"),
        "{error:#}"
    );
    let mut selection = crate::Selection::default();
    selection.add("--member", "unselected").unwrap();
    let error = crate::manifest(&archive, Default::default(), &selection)
        .err()
        .expect("Unselected corrupt WIM member must fail verification");
    assert!(format!("{error:#}").contains("WIM file checksum or length mismatch"));
    let error = crate::test(&archive).unwrap_err();
    assert!(format!("{error:#}").contains("WIM file checksum or length mismatch"));
}

#[test]
fn capture_rejects_a_symlink_source_replaced_by_a_plain_file() {
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("changed");
    fs::write(&input, b"replacement").unwrap();
    let item = InputEntry {
        path: input,
        name: "changed".to_owned(),
        directory: false,
        symlink: true,
        size: 0,
        modified: None,
    };
    let archive = temp.path().join("changed.wim");
    write_fixture(
        &archive,
        vec![empty_image()],
        WimCaptureOptions {
            symlinks: true,
            ..Default::default()
        },
        |writer| {
            let error = writer
                .add(
                    MemberPath {
                        image: 0,
                        name: "changed",
                    },
                    &item,
                    None,
                )
                .unwrap_err();
            assert!(
                format!("{error:#}").contains("WIM source type changed"),
                "{error:#}"
            );
        },
    );
    assert!(
        WimArchive::open_for_edit(ArchiveSource::open(&archive).unwrap(), &archive)
            .unwrap()
            .1
            .images[0]
            .items
            .is_empty()
    );
}

#[cfg(windows)]
mod native;
