use burnout_wim::{Header, Resource, parse_blobs};
use std::{fs, path::Path};

const TWO_IMAGES: &[u8] = include_bytes!("fixtures/wim/two-images.wim");
const BLOB_BYTES: usize = 50;
const SOLID_RESOURCE: u64 = 1 << 32;

fn table_range(bytes: &[u8]) -> std::ops::Range<usize> {
    let table = Header::parse(bytes, "fixture.wim").unwrap().offset_table;
    assert!(!table.is_compressed());
    let start = table.offset as usize;
    start..start + table.stored_bytes as usize
}

fn write_resource_header(record: &mut [u8], resource: Resource) {
    record[..8].copy_from_slice(&resource.stored_bytes.to_le_bytes());
    record[7] = resource.flags;
    record[8..16].copy_from_slice(&resource.offset.to_le_bytes());
    record[16..24].copy_from_slice(&resource.original_bytes.to_le_bytes());
}

fn replace_table(bytes: &mut Vec<u8>, table: &[u8]) {
    let offset = bytes.len() as u64;
    let len = table.len() as u64;
    bytes.extend_from_slice(table);
    write_resource_header(
        &mut bytes[0x30..0x48],
        Resource {
            flags: Resource::METADATA,
            offset,
            stored_bytes: len,
            original_bytes: len,
        },
    );
}

fn split_fixture() -> [Vec<u8>; 2] {
    let mut primary = TWO_IMAGES.to_vec();
    primary[0x2a..0x2c].copy_from_slice(&2u16.to_le_bytes());
    let table = table_range(&primary);
    // Metadata is on part one. The lookup tables on both parts name file
    // resources on part two, at the original offsets in the fixture.
    for blob in primary[table].as_chunks_mut::<BLOB_BYTES>().0 {
        if blob[7] & Resource::METADATA == 0 {
            blob[24..26].copy_from_slice(&2u16.to_le_bytes());
        }
    }
    let mut second = primary.clone();
    second[0x28..0x2a].copy_from_slice(&2u16.to_le_bytes());
    [primary, second]
}

fn assert_error<T>(result: anyhow::Result<T>, message: &str) {
    let error = result.err().expect("expected archive rejection");
    assert!(format!("{error:#}").contains(message), "{error:#}");
}

#[test]
fn split_wim_names_and_resources_resolve_from_either_part() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let [primary, secondary] = split_fixture();
    let first = root.join("split.swm");
    let second = root.join("split2.swm");
    fs::write(&first, primary).unwrap();
    fs::write(&second, secondary).unwrap();
    for path in [&first, &second] {
        assert_eq!(cratezip::inspect(path).unwrap().volumes, 2);
        assert_eq!(
            cratezip::suggested_destination(path).unwrap(),
            root.join("split")
        );
        cratezip::test(path).unwrap();
    }
    let destination = root.join("output");
    cratezip::extract(&second, &destination).unwrap();
    assert_eq!(
        fs::read(destination.join("1/same.txt")).unwrap(),
        b"first\n"
    );
    assert_eq!(
        fs::read(destination.join("2/same.txt")).unwrap(),
        b"second\n"
    );
}

#[test]
fn split_wim_xml_listing_omits_parts_without_xml() {
    let temp = tempfile::tempdir().unwrap();
    let [primary, mut secondary] = split_fixture();
    secondary[0x48..0x60].fill(0);
    let first = temp.path().join("split.swm");
    let second = temp.path().join("split2.swm");
    fs::write(&first, primary).unwrap();
    fs::write(&second, secondary).unwrap();
    let options = cratezip::ArchiveReadOptions {
        wim: Some(cratezip::WimImageOptions {
            number: None,
            show_number: true,
        }),
        wim_xml: true,
        ..Default::default()
    };
    let info = cratezip::inspect_with_options(&second, options).unwrap();
    let xml = info
        .entries
        .iter()
        .filter(|entry| entry.name.ends_with(".xml"))
        .map(|entry| entry.name.as_str())
        .collect::<Vec<_>>();
    assert_eq!(xml, ["[1].xml"]);
    assert_eq!(
        cratezip::test_with_options(&second, options).unwrap(),
        info.entries.len()
    );
}

#[test]
fn split_wim_rejects_missing_foreign_and_misnamed_parts() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let [mut primary, secondary] = split_fixture();
    let first = root.join("split.swm");
    let second = root.join("split2.swm");
    fs::write(&second, &secondary).unwrap();
    assert_error(cratezip::inspect(&second), "Open SWM part 1");
    primary[0x18] ^= 1;
    fs::write(&first, primary).unwrap();
    assert_error(
        cratezip::inspect(&second),
        "belongs to a different image set",
    );
    let wrong = root.join("wrong.swm");
    fs::write(&wrong, secondary).unwrap();
    assert_error(
        cratezip::inspect(&wrong),
        "SWM filename does not match its part number",
    );
}

struct SolidFixture {
    bytes: Vec<u8>,
    resource_offset: usize,
    first_stream: usize,
}

fn solid_fixture(root: &Path) -> SolidFixture {
    let first = root.join("one.txt");
    let second = root.join("two.txt");
    fs::write(&first, b"first payload across chunks").unwrap();
    fs::write(&second, b"another solid stream").unwrap();
    let source = root.join("plain.wim");
    cratezip::create(&[first, second], &source).unwrap();
    let mut bytes = fs::read(source).unwrap();
    let mut table = bytes[table_range(&bytes)].to_vec();
    let blobs = parse_blobs(&table, "plain.wim").unwrap();
    let mut packed = Vec::new();
    for (blob, record) in blobs.iter().zip(table.as_chunks_mut::<BLOB_BYTES>().0) {
        if !blob.is_metadata() {
            let resource = blob.resource;
            let offset = resource.offset as usize;
            let len = resource.stored_bytes as usize;
            write_resource_header(
                record,
                Resource {
                    flags: Resource::SOLID,
                    offset: packed.len() as u64,
                    stored_bytes: len as u64,
                    original_bytes: 0,
                },
            );
            packed.extend_from_slice(&bytes[offset..offset + len]);
        }
    }
    let resource_offset = bytes.len();
    // A solid resource may hold uncompressed chunks. Store the data as
    // multiple chunks so the parser checks their entire size table.
    const CHUNK_BYTES: usize = 16;
    bytes.extend_from_slice(&(packed.len() as u64).to_le_bytes());
    bytes.extend_from_slice(&(CHUNK_BYTES as u32).to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    for chunk in packed.chunks(CHUNK_BYTES) {
        bytes.extend_from_slice(&(chunk.len() as u32).to_le_bytes());
    }
    bytes.extend_from_slice(&packed);
    let mut marker = [0; BLOB_BYTES];
    write_resource_header(
        &mut marker,
        Resource {
            flags: Resource::SOLID | Resource::COMPRESSED,
            offset: resource_offset as u64,
            stored_bytes: (bytes.len() - resource_offset) as u64,
            original_bytes: SOLID_RESOURCE,
        },
    );
    marker[24..26].copy_from_slice(&1u16.to_le_bytes());
    table.extend(marker);
    replace_table(&mut bytes, &table);
    let first_stream = table_range(&bytes).start;
    SolidFixture {
        bytes,
        resource_offset,
        first_stream,
    }
}

#[test]
fn solid_wim_reads_streams_across_chunks() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let fixture = solid_fixture(root);
    let archive = root.join("solid.wim");
    fs::write(&archive, fixture.bytes).unwrap();
    cratezip::test(&archive).unwrap();
    let output = root.join("out");
    cratezip::extract(&archive, &output).unwrap();
    assert_eq!(
        fs::read(output.join("one.txt")).unwrap(),
        b"first payload across chunks"
    );
    assert_eq!(
        fs::read(output.join("two.txt")).unwrap(),
        b"another solid stream"
    );
}

#[test]
fn malformed_solid_resources_fail_before_publication() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let fixture = solid_fixture(root);
    let archive = root.join("solid.wim");
    let destination = root.join("out");
    let table = table_range(&fixture.bytes);
    let metadata = fixture.bytes[table.clone()]
        .as_chunks::<BLOB_BYTES>()
        .0
        .iter()
        .position(|record| record[7] & Resource::METADATA != 0)
        .unwrap();
    let metadata_flags = table.start + metadata * BLOB_BYTES + 7;
    for (offset, replacement, message) in [
        (
            fixture.resource_offset + 8,
            3u32.to_le_bytes().to_vec(),
            "Unsupported WIM chunk size",
        ),
        (
            fixture.resource_offset + 16,
            0u32.to_le_bytes().to_vec(),
            "Invalid WIM solid chunk size",
        ),
        (
            fixture.first_stream + 8,
            u64::MAX.to_le_bytes().to_vec(),
            "WIM file exceeds its solid resources",
        ),
        (
            metadata_flags,
            vec![fixture.bytes[metadata_flags] | Resource::SOLID],
            "Unsupported solid WIM directory metadata",
        ),
    ] {
        let mut bytes = fixture.bytes.clone();
        bytes[offset..offset + replacement.len()].copy_from_slice(&replacement);
        fs::write(&archive, &bytes).unwrap();
        assert_error(cratezip::extract(&archive, &destination), message);
        assert!(!destination.exists());
        assert_eq!(fs::read(&archive).unwrap(), bytes);
    }
}

#[test]
fn malformed_directory_graph_and_path_budgets_fail_before_publication() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("file.txt");
    fs::write(&source, b"payload").unwrap();
    let archive = temp.path().join("tree.wim");
    cratezip::create(&[source], &archive).unwrap();
    let original = fs::read(&archive).unwrap();
    let table = table_range(&original);
    let record = original[table.clone()]
        .as_chunks::<BLOB_BYTES>()
        .0
        .iter()
        .position(|record| record[7] & Resource::METADATA != 0)
        .unwrap();
    let blob = parse_blobs(&original[table.clone()], "tree.wim")
        .unwrap()
        .into_iter()
        .find(|blob| blob.is_metadata())
        .unwrap();
    let start = blob.resource.offset as usize;
    let end = start + blob.resource.stored_bytes as usize;
    let metadata = &original[start..end];
    let root = u32::from_le_bytes(metadata[..4].try_into().unwrap()) as usize;
    let child = u64::from_le_bytes(metadata[root + 0x10..root + 0x18].try_into().unwrap()) as usize;
    let output = temp.path().join("output");
    for (offset, replacement, message) in [
        (
            root + 0x10,
            (root as u64).to_le_bytes().to_vec(),
            "Invalid or repeated WIM directory entry",
        ),
        (
            root + 0x10,
            (root as u64 + 1).to_le_bytes().to_vec(),
            "Invalid WIM directory offset",
        ),
        (
            root + 0x64,
            u16::MAX.to_le_bytes().to_vec(),
            "WIM paths exceed metadata limit",
        ),
        (
            4,
            1_000_001u32.to_le_bytes().to_vec(),
            "Invalid WIM security metadata",
        ),
        (
            child + 0x66 + "file".len() * 2, // Replace the dot in the UTF-16LE member name.
            u16::from(b'\\').to_le_bytes().to_vec(),
            "Invalid or duplicate WIM member",
        ),
    ] {
        let mut bytes = original.clone();
        bytes[start + offset..start + offset + replacement.len()].copy_from_slice(&replacement);
        let digest = burnout_wim::sha1::sha1(&bytes[start..end]);
        let hash = table.start + record * BLOB_BYTES + 30;
        bytes[hash..hash + 20].copy_from_slice(&digest);
        fs::write(&archive, &bytes).unwrap();
        assert_error(cratezip::extract(&archive, &output), message);
        assert!(!output.exists());
        assert_eq!(fs::read(&archive).unwrap(), bytes);
    }
}

#[test]
fn malformed_normal_chunk_offsets_fail_before_publication() {
    let temp = tempfile::tempdir().unwrap();
    let mut bytes = TWO_IMAGES.to_vec();
    let header = Header::parse(&bytes, "normal.wim").unwrap();
    let blobs = burnout_wim::parse_blobs(&bytes[table_range(&bytes)], "normal.wim").unwrap();
    let blob = blobs
        .iter()
        .find(|blob| {
            !blob.is_metadata()
                && blob.resource.is_compressed()
                && blob.resource.original_bytes > u64::from(header.chunk_bytes)
        })
        .unwrap();
    let offset = blob.resource.offset as usize;
    bytes[offset..offset + 4].copy_from_slice(&0u32.to_le_bytes());
    let archive = temp.path().join("normal.wim");
    fs::write(&archive, bytes).unwrap();
    let output = temp.path().join("output");
    assert_error(
        cratezip::extract(&archive, &output),
        "Invalid WIM packed chunk size",
    );
    assert!(!output.exists());
}

#[test]
fn conflicting_wim_blob_lengths_are_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let mut bytes = TWO_IMAGES.to_vec();
    let mut table = bytes[table_range(&bytes)].to_vec();
    let mut duplicate = table
        .as_chunks::<BLOB_BYTES>()
        .0
        .iter()
        .find(|record| record[7] & Resource::METADATA == 0)
        .unwrap()
        .to_vec();
    let original = u64::from_le_bytes(duplicate[16..24].try_into().unwrap());
    duplicate[16..24].copy_from_slice(&(original + 1).to_le_bytes());
    table.extend(duplicate);
    replace_table(&mut bytes, &table);
    let archive = temp.path().join("conflicting.wim");
    fs::write(&archive, bytes).unwrap();
    assert_error(
        cratezip::inspect(&archive),
        "Conflicting WIM resource sizes",
    );
}

#[test]
fn invalid_wim_table_metadata_fails_before_publication() {
    let temp = tempfile::tempdir().unwrap();
    let archive = temp.path().join("invalid.wim");
    let output = temp.path().join("output");
    let table = table_range(TWO_IMAGES);
    for (offset, replacement, message) in [
        (
            0x2c,
            3u32.to_le_bytes().to_vec(),
            "WIM image metadata is incomplete",
        ),
        (
            table.start + 24,
            2u16.to_le_bytes().to_vec(),
            "Invalid WIM resource part",
        ),
        (
            0x40,
            ((64u64 << 20) + 1).to_le_bytes().to_vec(),
            "WIM metadata exceeds the 64 MiB limit",
        ),
    ] {
        let mut bytes = TWO_IMAGES.to_vec();
        bytes[offset..offset + replacement.len()].copy_from_slice(&replacement);
        fs::write(&archive, &bytes).unwrap();
        assert_error(cratezip::extract(&archive, &output), message);
        assert!(!output.exists());
        assert_eq!(fs::read(&archive).unwrap(), bytes);
    }
}

#[test]
fn flattened_wim_extract_restores_pre_epoch_file_time() {
    use std::{
        fs::FileTimes,
        time::{Duration, UNIX_EPOCH},
    };
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let source = root.join("directory");
    fs::create_dir(&source).unwrap();
    let member = source.join("file.txt");
    fs::write(&member, b"old timestamp").unwrap();
    let modified = UNIX_EPOCH - Duration::from_secs(86_400);
    fs::OpenOptions::new()
        .write(true)
        .open(&member)
        .unwrap()
        .set_times(FileTimes::new().set_modified(modified))
        .unwrap();
    let archive = root.join("time.wim");
    cratezip::create(&[source], &archive).unwrap();
    let out = root.join("flat");
    cratezip::ExtractionRequest::new(
        Default::default(),
        &Default::default(),
        true,
        &Default::default(),
    )
    .extract(&archive, Some(&out))
    .unwrap();
    let restored = out.join("file.txt");
    assert_eq!(fs::read(&restored).unwrap(), b"old timestamp");
    assert_eq!(restored.metadata().unwrap().modified().unwrap(), modified);
    assert!(!out.join("directory").exists());
}

#[cfg(unix)]
#[test]
fn numbered_wim_link_stays_within_its_image() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let archive = root.join("fixed.wim");
    fs::write(&archive, include_bytes!("fixtures/wim/absolute-fixed.wim")).unwrap();
    let out = root.join("out");
    let options = cratezip::ArchiveReadOptions {
        wim: Some(cratezip::WimImageOptions {
            show_number: true,
            ..Default::default()
        }),
        wim_links: true,
        ..Default::default()
    };
    cratezip::extract_with_options(&archive, &out, options).unwrap();
    let expected = out.join("1/dir/data.txt").canonicalize().unwrap();
    assert_eq!(fs::read_link(out.join("1/absolute.txt")).unwrap(), expected);
    assert_eq!(
        fs::read(out.join("1/absolute.txt")).unwrap(),
        b"absolute link payload\n"
    );
}

#[test]
fn flat_wim_restores_only_the_admitted_member_and_keeps_xml() {
    use std::{
        fs::FileTimes,
        time::{Duration, UNIX_EPOCH},
    };
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut sources = Vec::new();
    let selected_time = UNIX_EPOCH + Duration::from_secs(86_400);
    for (name, modified) in [
        ("first", selected_time),
        ("second", selected_time + Duration::from_secs(86_400)),
    ] {
        let directory = root.join(name);
        fs::create_dir(&directory).unwrap();
        let member = directory.join("same.txt");
        fs::write(&member, name).unwrap();
        fs::OpenOptions::new()
            .write(true)
            .open(&member)
            .unwrap()
            .set_times(FileTimes::new().set_modified(modified))
            .unwrap();
        sources.push(directory);
    }
    let archive = root.join("selection.wim");
    cratezip::create(&sources, &archive).unwrap();
    let mut selection = cratezip::Selection::default();
    selection.add("--member", "1/first/same.txt").unwrap();
    selection.add("--member", "[1].xml").unwrap();
    let options = cratezip::ArchiveReadOptions {
        wim: Some(cratezip::WimImageOptions {
            show_number: true,
            ..Default::default()
        }),
        wim_xml: true,
        ..Default::default()
    };
    let destination = root.join("selected");
    let (actual, report) =
        cratezip::ExtractionRequest::new(options, &selection, true, &Default::default())
            .extract(&archive, Some(&destination))
            .unwrap();
    assert_eq!(actual, destination);
    assert_eq!(report.entries, 2);
    let restored = destination.join("same.txt");
    assert_eq!(fs::read(&restored).unwrap(), b"first");
    assert_eq!(
        restored.metadata().unwrap().modified().unwrap(),
        selected_time
    );
    let xml = Header::parse(&fs::read(&archive).unwrap(), "selection.wim")
        .unwrap()
        .xml;
    let bytes = fs::read(archive).unwrap();
    assert_eq!(
        fs::read(destination.join("[1].xml")).unwrap(),
        bytes[xml.offset as usize..(xml.offset + xml.stored_bytes) as usize]
    );
}
