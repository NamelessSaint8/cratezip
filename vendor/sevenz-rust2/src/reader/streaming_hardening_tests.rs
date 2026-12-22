use std::io::Cursor;

use super::*;

fn copy_archive(declared_size: u64, payload: &[u8]) -> (Archive, Cursor<Vec<u8>>) {
    let mut coder = Coder::default();
    coder.id_size = EncoderMethod::ID_COPY.len();
    coder.num_in_streams = 1;
    coder.num_out_streams = 1;
    coder
        .decompression_method_id_mut()
        .copy_from_slice(EncoderMethod::ID_COPY);

    let block = Block {
        coders: vec![coder],
        total_input_streams: 1,
        total_output_streams: 1,
        packed_streams: vec![0],
        unpack_sizes: vec![declared_size],
        num_unpack_sub_streams: 1,
        ..Default::default()
    };
    let mut entry = ArchiveEntry::new_file("payload");
    entry.size = declared_size;
    let archive = Archive {
        pack_sizes: vec![payload.len() as u64],
        blocks: vec![block],
        files: vec![entry],
        stream_map: StreamMap {
            block_first_pack_stream_index: vec![0],
            pack_stream_offsets: vec![0],
            block_first_file_index: vec![0],
            block_end_file_index: vec![1],
            block_first_sub_stream_index: vec![0],
            file_block_index: vec![Some(0)],
        },
        ..Default::default()
    };
    let mut source = vec![0; SIGNATURE_HEADER_SIZE as usize];
    source.extend_from_slice(payload);
    (archive, Cursor::new(source))
}

fn two_block_copy_archive(first: &[u8], second: &[u8]) -> (Archive, Cursor<Vec<u8>>) {
    let copy_coder = || {
        let mut coder = Coder::default();
        coder.id_size = EncoderMethod::ID_COPY.len();
        coder.num_in_streams = 1;
        coder.num_out_streams = 1;
        coder
            .decompression_method_id_mut()
            .copy_from_slice(EncoderMethod::ID_COPY);
        coder
    };
    let block = |size| Block {
        coders: vec![copy_coder()],
        total_input_streams: 1,
        total_output_streams: 1,
        packed_streams: vec![0],
        unpack_sizes: vec![size],
        num_unpack_sub_streams: 1,
        ..Default::default()
    };
    let entry = |name, size| {
        let mut entry = ArchiveEntry::new_file(name);
        entry.size = size;
        entry
    };
    let archive = Archive {
        pack_sizes: vec![first.len() as u64, second.len() as u64],
        blocks: vec![block(first.len() as u64), block(second.len() as u64)],
        files: vec![
            entry("oversized", first.len() as u64),
            entry("later", second.len() as u64),
        ],
        stream_map: StreamMap {
            block_first_pack_stream_index: vec![0, 1],
            pack_stream_offsets: vec![0, first.len() as u64],
            block_first_file_index: vec![0, 1],
            block_end_file_index: vec![1, 2],
            block_first_sub_stream_index: vec![0, 1],
            file_block_index: vec![Some(0), Some(1)],
        },
        ..Default::default()
    };
    let mut source = vec![0; SIGNATURE_HEADER_SIZE as usize];
    source.extend_from_slice(first);
    source.extend_from_slice(second);
    (archive, Cursor::new(source))
}

#[test]
fn next_header_allocation_obeys_memory_limit() {
    let mut start_header = Vec::new();
    start_header.extend_from_slice(&0u64.to_le_bytes());
    start_header.extend_from_slice(&2048u64.to_le_bytes());
    start_header.extend_from_slice(&0u32.to_le_bytes());

    let mut archive = Vec::new();
    archive.extend_from_slice(SEVEN_Z_SIGNATURE);
    archive.extend_from_slice(&[0, 4]);
    archive.extend_from_slice(&crc32fast::hash(&start_header).to_le_bytes());
    archive.extend_from_slice(&start_header);
    archive.resize(SIGNATURE_HEADER_SIZE as usize + 2048, 0);

    let result = Archive::read_with_memory_limit(&mut Cursor::new(archive), &Password::empty(), 1);
    assert!(matches!(result, Err(Error::MaxMemLimited { .. })));
}

fn assert_declared_size_mismatch(payload: &[u8], declared: u64, expected: &[u8]) {
    let (archive, mut source) = copy_archive(declared, payload);
    let password = Password::empty();
    let decoder = BlockDecoder::new(1, 0, &archive, &password, &mut source);
    let mut observed = Vec::new();
    let result = decoder.for_each_entries(&mut |_entry, reader| {
        reader.read_to_end(&mut observed)?;
        Ok(true)
    });
    assert_eq!(observed, expected);
    assert!(result.is_err());
}

#[test]
fn declared_small_block_rejects_surplus_output() {
    let payload = b"clean-prefix-MALICIOUS-SUFFIX";
    assert_declared_size_mismatch(payload, 5, &payload[..5]);
}

#[test]
fn allowing_surplus_delivers_final_entry_output_before_rejection() {
    let payload = b"clean-prefix-MALICIOUS-SUFFIX";
    let (archive, source) = copy_archive(5, payload);
    let mut reader = ArchiveReader::from_archive(archive, source, Password::empty());
    let mut observed = Vec::new();

    let result = reader.for_each_entries_with_decision_allowing_surplus(|_entry, input| {
        input.read_to_end(&mut observed)?;
        Ok(EntryDecision::Continue)
    });

    assert_eq!(observed, payload);
    assert!(result.is_err());
}

#[test]
fn surplus_output_after_an_empty_entry_in_a_solid_block_is_rejected() {
    let payload = b"firstlastSURPLUS";
    let (mut archive, mut source) = copy_archive(9, payload);
    archive.blocks[0].num_unpack_sub_streams = 2;
    archive.files = vec![
        ArchiveEntry::new_file("first"),
        ArchiveEntry::new_file("empty"),
        ArchiveEntry::new_file("last"),
    ];
    archive.files[0].size = 5;
    archive.files[1].has_stream = false;
    archive.files[2].size = 4;
    archive.stream_map.block_end_file_index = vec![3];
    archive.stream_map.file_block_index = vec![Some(0), None, Some(0)];
    let password = Password::empty();
    let decoder = BlockDecoder::new(1, 0, &archive, &password, &mut source);
    let mut observed = Vec::new();

    let result = decoder.for_each_entries(&mut |_entry, reader| {
        reader.read_to_end(&mut observed)?;
        Ok(true)
    });

    assert_eq!(observed, &payload[..9]);
    assert!(result.is_err());
}

#[test]
fn declared_large_block_is_rejected_after_actual_output_is_observed() {
    let payload = b"complete payload";
    assert_declared_size_mismatch(payload, 10_000, payload);
}

#[test]
fn skipping_one_block_preserves_later_independent_entries() {
    let (archive, source) = two_block_copy_archive(b"too large", b"later malicious entry");
    let mut reader = ArchiveReader::from_archive(archive, source, Password::empty());
    let mut visited = Vec::new();
    let mut later_output = Vec::new();

    reader
        .for_each_entries_with_decision(|entry, input| {
            visited.push(entry.name.clone());
            if entry.name == "oversized" {
                return Ok(EntryDecision::SkipBlock);
            }
            input.read_to_end(&mut later_output)?;
            Ok(EntryDecision::Continue)
        })
        .unwrap();

    assert_eq!(visited, ["oversized", "later"]);
    assert_eq!(later_output, b"later malicious entry");
}

#[test]
fn ordinary_false_decision_skips_the_block() {
    let (archive, source) = two_block_copy_archive(b"first", b"second");
    let mut reader = ArchiveReader::from_archive(archive, source, Password::empty());
    let mut visited = Vec::new();

    reader
        .for_each_entries(|entry, _input| {
            visited.push(entry.name.clone());
            Ok(false)
        })
        .unwrap();

    assert_eq!(visited, ["oversized", "later"]);
}

#[test]
fn checksum_mismatch_is_reported_on_every_read() {
    let payload = b"abc";
    let mut reader = Crc32VerifyingReader::new(
        &payload[..],
        payload.len() as u64,
        (!crc32fast::hash(payload)) as u64,
    );
    assert!(reader.read_to_end(&mut Vec::new()).is_err());
    assert!(reader.read(&mut [0]).is_err());

    let mut reader = Crc32VerifyingPassthroughReader::new(
        &payload[..],
        payload.len() as u64,
        (!crc32fast::hash(payload)) as u64,
    );
    assert_eq!(reader.read(&mut [0; 3]).unwrap(), 3);
    assert!(reader.read(&mut [0]).is_err());
    assert!(reader.read(&mut [0]).is_err());
}

#[test]
fn read_file_verifies_the_block_crc_of_a_non_solid_entry() {
    let payload = b"data";
    let (mut archive, source) = copy_archive(4, payload);
    archive.blocks[0].has_crc = true;
    archive.blocks[0].crc = (!crc32fast::hash(payload)) as u64;
    let mut reader = ArchiveReader::from_archive(archive, source, Password::empty());

    let result = reader.read_file("payload");

    assert!(
        matches!(&result, Err(Error::Io(e, _)) if e.to_string().contains("ChecksumVerificationFailed")),
        "a block CRC mismatch must be an error, got {result:?}"
    );
}

fn is_checksum_error(error: &io::Error) -> bool {
    matches!(
        error.get_ref().and_then(|e| e.downcast_ref::<Error>()),
        Some(Error::ChecksumVerificationFailed)
    )
}

#[test]
fn block_errors_keep_their_type() {
    let payload = b"data";
    let (mut archive, mut source) = copy_archive(4, payload);
    archive.blocks[0].has_crc = true;
    archive.blocks[0].crc = (!crc32fast::hash(payload)) as u64;
    let password = Password::empty();
    let decoder = BlockDecoder::new(1, 0, &archive, &password, &mut source);
    let mut errors = Vec::new();

    let _ = decoder.for_each_entries(&mut |_entry, reader| {
        errors.extend(reader.read_to_end(&mut Vec::new()).err());
        errors.extend(reader.read(&mut [0]).err());
        Ok(true)
    });

    let [first, repeated] = errors.as_slice() else {
        panic!("both reads must fail, got {errors:?}");
    };
    assert!(is_checksum_error(first), "got {first:?}");
    assert_eq!(repeated.kind(), first.kind());
}

/// A solid block that declares a first entry of 10 bytes and a last entry of 2 bytes. Its
/// packed stream holds only 6 bytes.
fn truncated_solid_archive() -> (Archive, Cursor<Vec<u8>>) {
    let payload = b"short!";
    let (mut archive, source) = copy_archive(12, payload);
    archive.is_solid = true;
    archive.blocks[0].num_unpack_sub_streams = 2;
    archive.files = vec![
        ArchiveEntry::new_file("first"),
        ArchiveEntry::new_file("last"),
    ];
    archive.files[0].size = 10;
    archive.files[1].size = 2;
    archive.stream_map.block_end_file_index = vec![2];
    archive.stream_map.file_block_index = vec![Some(0), Some(0)];
    (archive, source)
}

#[test]
fn read_file_rejects_a_truncated_entry_before_the_last_one() {
    let (mut archive, source) = truncated_solid_archive();
    archive.files[0].has_crc = true;
    archive.files[0].crc = crc32fast::hash(b"short!") as u64;
    let mut reader = ArchiveReader::from_archive(archive, source, Password::empty());

    let result = reader.read_file("first");

    assert!(
        matches!(&result, Err(Error::Io(e, _)) if e.kind() == io::ErrorKind::UnexpectedEof),
        "a truncated entry must be an error, got {result:?}"
    );
}

#[test]
fn a_truncated_entry_before_the_last_one_is_an_error_for_the_closure() {
    let (archive, mut source) = truncated_solid_archive();
    let password = Password::empty();
    let decoder = BlockDecoder::new(1, 0, &archive, &password, &mut source);
    let mut first = None;

    let _ = decoder.for_each_entries(&mut |_entry, reader| {
        first.get_or_insert(reader.read_to_end(&mut Vec::new()).map_err(|e| e.kind()));
        Ok(false)
    });

    assert_eq!(first, Some(Err(io::ErrorKind::UnexpectedEof)));
}

#[test]
fn block_without_substreams_does_not_build_a_decoder() {
    let (mut archive, mut source) = copy_archive(4, b"data");
    archive.blocks[0].num_unpack_sub_streams = 0;
    let password = Password::empty();
    let decoder = BlockDecoder::new(1, 0, &archive, &password, &mut source);
    let mut called = false;

    let result = decoder.for_each_entries(&mut |_entry, _reader| {
        called = true;
        Ok(true)
    });

    assert!(matches!(result, Ok(true)));
    assert!(!called);
}
