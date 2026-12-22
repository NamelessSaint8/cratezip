use sevenz_rust2::{
    Archive, ArchiveEntry, ArchiveReader, ArchiveWriter, EncoderConfiguration, EncoderMethod,
    Password, SourceReader, prepare_block,
};
use std::{fs, io::Cursor, process::Command, sync::Arc};

const SIGNATURE_HEADER_SIZE: usize = 32;

const FIRST: &[u8] = b"first solid file";
const SECOND: &[u8] = b"second solid file";

fn methods() -> Arc<Vec<EncoderConfiguration>> {
    Arc::new(vec![EncoderConfiguration::new(EncoderMethod::LZMA2)])
}

fn inputs() -> (Vec<ArchiveEntry>, Vec<SourceReader<&'static [u8]>>) {
    (
        vec![
            ArchiveEntry::new_file("first"),
            ArchiveEntry::new_directory("empty-dir"),
            ArchiveEntry::new_file("second"),
        ],
        vec![
            SourceReader::new(FIRST),
            SourceReader::new(&[]),
            SourceReader::new(SECOND),
        ],
    )
}

fn archive_bytes(prepared: bool) -> Vec<u8> {
    let mut writer = ArchiveWriter::new(Cursor::new(Vec::new())).unwrap();
    let (entries, readers) = inputs();
    if prepared {
        let block = prepare_block(methods(), entries, readers).unwrap();
        assert_eq!(block.len(), 3);
        assert!(block.compressed_len() > 0);
        writer.push_prepared_block(block).unwrap();
    } else {
        writer.push_archive_entries(entries, readers).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn payloads(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut reader = ArchiveReader::new(Cursor::new(bytes), Password::empty()).unwrap();
    let mut payloads = Vec::new();
    reader
        .for_each_entries(|entry, source| {
            if entry.has_stream {
                let mut data = Vec::new();
                source.read_to_end(&mut data)?;
                assert_eq!(entry.size, data.len() as u64);
                assert_eq!(entry.crc, u64::from(crc32fast::hash(&data)));
                payloads.push((entry.name.clone(), data));
            }
            Ok(true)
        })
        .unwrap();
    payloads
}

fn assert_payloads(bytes: &[u8], expected: &[(&str, &[u8])]) {
    let decoded: Vec<_> = expected
        .iter()
        .map(|(name, data)| ((*name).to_string(), data.to_vec()))
        .collect();
    assert_eq!(payloads(bytes), decoded);
    if let Ok(tool) = std::env::var("CRATEZIP_REFERENCE_7ZZ") {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("archive.7z");
        fs::write(&path, bytes).unwrap();
        for args in [["t", "-y", "archive.7z"], ["x", "-oout", "archive.7z"]] {
            let outcome = Command::new(&tool)
                .current_dir(root.path())
                .args(args)
                .output()
                .unwrap();
            assert!(
                outcome.status.success(),
                "7-Zip {:?}: {}",
                args,
                String::from_utf8_lossy(&outcome.stderr)
            );
        }
        for (name, data) in expected {
            assert_eq!(fs::read(root.path().join("out").join(name)).unwrap(), *data);
        }
    }
}

#[test]
fn prepared_and_streaming_blocks_have_identical_bytes_and_crcs() {
    let streamed = archive_bytes(false);
    assert_eq!(archive_bytes(true), streamed);
    assert_payloads(&streamed, &[("first", FIRST), ("second", SECOND)]);
}

#[test]
fn truncated_raw_block_can_be_retried_without_duplicate_pack_metadata() {
    let bytes = archive_bytes(false);
    let mut source = Cursor::new(&bytes);
    let archive = Archive::read(&mut source, &Password::empty()).unwrap();
    let mut writer = ArchiveWriter::new(Cursor::new(Vec::new())).unwrap();
    let end =
        SIGNATURE_HEADER_SIZE + archive.pack_pos() as usize + archive.pack_sizes()[0] as usize;
    let mut truncated = Cursor::new(&bytes[..end - 1]);
    assert!(
        writer
            .push_raw_block(&archive, 0, &mut truncated, |entry| entry.name.clone())
            .is_err()
    );
    writer
        .push_raw_block(&archive, 0, &mut source, |entry| {
            format!("renamed-{}", entry.name)
        })
        .unwrap();
    let copied = writer.finish().unwrap().into_inner();
    assert_payloads(
        &copied,
        &[("renamed-first", FIRST), ("renamed-second", SECOND)],
    );
}

#[test]
fn nonsolid_copy_tracks_both_stream_crcs_and_sizes() {
    let mut writer = ArchiveWriter::new(Cursor::new(Vec::new())).unwrap();
    writer.set_content_methods(vec![EncoderConfiguration::new(EncoderMethod::COPY)]);
    let entry = writer
        .push_archive_entry(ArchiveEntry::new_file("single"), Some(FIRST))
        .unwrap();
    let crc = u64::from(crc32fast::hash(FIRST));
    assert_eq!(
        (entry.size, entry.compressed_size),
        (FIRST.len() as u64, FIRST.len() as u64)
    );
    assert_eq!((entry.crc, entry.compressed_crc), (crc, crc));
    let bytes = writer.finish().unwrap().into_inner();
    assert_payloads(&bytes, &[("single", FIRST)]);
}
