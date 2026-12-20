use std::io::Cursor;

use super::*;

fn literal_streams(payload: &[u8]) -> [Vec<u8>; 4] {
    // No branch markers: MAIN contains the payload and RC contains only
    // the five-byte range-coder initialization/flush sequence.
    [payload.to_vec(), Vec::new(), Vec::new(), vec![0; 5]]
}

fn archive_with_bcj2_streams(
    declared_size: u64,
    streams: [Vec<u8>; 4],
) -> (Archive, Cursor<Vec<u8>>) {
    let mut coder = Coder::default();
    coder.id_size = EncoderMethod::ID_BCJ2.len();
    coder.num_in_streams = 4;
    coder.num_out_streams = 1;
    coder
        .decompression_method_id_mut()
        .copy_from_slice(EncoderMethod::ID_BCJ2);
    let mut entry = ArchiveEntry::new_file("payload");
    entry.size = declared_size;
    let mut offset = 0;
    let offsets = streams
        .iter()
        .map(|stream| {
            let start = offset;
            offset += stream.len() as u64;
            start
        })
        .collect();
    let archive = Archive {
        pack_sizes: streams.iter().map(|stream| stream.len() as u64).collect(),
        blocks: vec![Block {
            coders: vec![coder],
            total_input_streams: 4,
            total_output_streams: 1,
            packed_streams: vec![0, 1, 2, 3],
            unpack_sizes: vec![declared_size],
            num_unpack_sub_streams: 1,
            ..Default::default()
        }],
        files: vec![entry],
        stream_map: StreamMap {
            block_first_pack_stream_index: vec![0],
            pack_stream_offsets: offsets,
            block_first_file_index: vec![0],
            block_end_file_index: vec![1],
            block_first_sub_stream_index: vec![0],
            file_block_index: vec![Some(0)],
        },
        ..Default::default()
    };
    let mut source = vec![0; SIGNATURE_HEADER_SIZE as usize];
    for stream in streams {
        source.extend_from_slice(&stream);
    }
    (archive, Cursor::new(source))
}

fn decode_block(declared_size: u64, streams: [Vec<u8>; 4]) -> (Vec<u8>, Result<bool, Error>) {
    let (archive, mut source) = archive_with_bcj2_streams(declared_size, streams);
    let password = Password::empty();
    let decoder = BlockDecoder::new(1, 0, &archive, &password, &mut source);
    let mut output = Vec::new();
    let result = decoder.for_each_entries(&mut |_entry, reader| {
        reader.read_to_end(&mut output)?;
        Ok(true)
    });
    (output, result)
}

#[test]
fn bcj2_valid_and_empty_blocks_complete() {
    for payload in [&b""[..], &b"plain payload"[..]] {
        let (output, result) = decode_block(payload.len() as u64, literal_streams(payload));
        assert!(result.unwrap());
        assert_eq!(output, payload);
    }
}

#[test]
fn bcj2_short_declaration_is_rejected_after_framed_output() {
    let payload = b"clean-prefix-hidden-suffix";
    let (output, result) = decode_block(5, literal_streams(payload));
    assert_eq!(output, &payload[..5]);
    assert!(result.is_err());
}

#[test]
fn bcj2_long_declaration_is_rejected_after_available_output() {
    let payload = b"plain payload";
    let (output, result) = decode_block(payload.len() as u64 + 1, literal_streams(payload));
    assert_eq!(output, payload);
    assert!(result.is_err());
}

#[test]
fn bcj2_trailing_data_is_rejected_in_each_input_stream() {
    let payload = b"plain payload";
    for index in 0..4 {
        let mut streams = literal_streams(payload);
        streams[index].extend_from_slice(&[1, 2, 3, 4]);
        let (output, result) = decode_block(payload.len() as u64, streams);
        assert_eq!(output, payload, "stream {index}");
        assert!(result.is_err(), "stream {index}");
    }
}

#[test]
fn bcj2_empty_block_requires_a_complete_range_coder() {
    for size in 0..5 {
        let mut streams = literal_streams(b"");
        streams[3].truncate(size);
        let (output, result) = decode_block(0, streams);
        assert!(output.is_empty());
        assert!(result.is_err(), "RC length {size}");
    }
}

#[test]
fn bcj2_completion_error_repeats_after_output_and_empty_reads() {
    let payload = b"plain payload";
    let mut streams = literal_streams(payload);
    streams[1].extend_from_slice(&[1, 2, 3, 4]);
    let mut reader = Bcj2VerifyingReader::new(
        streams.into_iter().map(Cursor::new).collect(),
        payload.len() as u64,
    );
    let mut output = vec![0; payload.len()];
    reader.read_exact(&mut output).unwrap();
    assert_eq!(output, payload);
    assert_eq!(reader.read(&mut []).unwrap(), 0);
    for _ in 0..3 {
        let error = reader.read(&mut [0]).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(error.to_string(), "trailing BCJ2 input");
    }
}

struct FailingInput<'a> {
    remaining: &'a [u8],
    failure: Option<fn() -> io::Error>,
}

impl Read for FailingInput<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || !self.remaining.is_empty() {
            return self.remaining.read(buf);
        }
        self.failure.map_or(Ok(0), |failure| Err(failure()))
    }
}

fn reader_with_completion_error<'a>(
    streams: &'a [Vec<u8>; 4],
    payload: &[u8],
    failure: fn() -> io::Error,
) -> Bcj2VerifyingReader<FailingInput<'a>> {
    let inputs = streams
        .iter()
        .enumerate()
        .map(|(index, stream)| FailingInput {
            remaining: stream,
            failure: (index == 1).then_some(failure),
        })
        .collect();
    let mut reader = Bcj2VerifyingReader::new(inputs, payload.len() as u64);
    let mut output = vec![0; payload.len()];
    reader.read_exact(&mut output).unwrap();
    assert_eq!(output, payload);
    reader
}

#[test]
fn bcj2_completion_preserves_input_errors() {
    let payload = b"plain payload";
    let streams = literal_streams(payload);
    let mut reader =
        reader_with_completion_error(&streams, payload, || io::Error::from_raw_os_error(5));
    for _ in 0..3 {
        assert_eq!(reader.read(&mut [0]).unwrap_err().raw_os_error(), Some(5));
    }
}

#[test]
fn bcj2_completion_errors_keep_their_type() {
    let payload = b"plain payload";
    let streams = literal_streams(payload);
    let mut reader = reader_with_completion_error(&streams, payload, || {
        io::Error::other(Error::ChecksumVerificationFailed)
    });
    let error = reader.read(&mut [0]).unwrap_err();
    assert!(
        matches!(
            error.get_ref().and_then(|e| e.downcast_ref::<Error>()),
            Some(Error::ChecksumVerificationFailed)
        ),
        "got {error:?}"
    );
    assert_eq!(reader.read(&mut [0]).unwrap_err().kind(), error.kind());
}

#[test]
fn bcj2_trailing_main_data_beyond_the_input_buffer_is_rejected() {
    // Match the BCJ2 reader's 256 KiB input buffer so that the surplus
    // byte remains in the source instead of being buffered already.
    let declared_size = 1 << 18;
    let payload = vec![b'a'; declared_size + 1];
    let (output, result) = decode_block(declared_size as u64, literal_streams(&payload));
    assert_eq!(output, payload[..declared_size]);
    assert!(result.is_err());
}

#[test]
fn bcj2_partially_read_entries_still_validate_completion() {
    let payload = b"plain payload";
    let mut streams = literal_streams(payload);
    streams[2].extend_from_slice(&[1, 2, 3, 4]);
    let (archive, mut source) = archive_with_bcj2_streams(payload.len() as u64, streams);
    let password = Password::empty();
    let decoder = BlockDecoder::new(1, 0, &archive, &password, &mut source);
    let result = decoder.for_each_entries(&mut |_entry, reader| {
        let mut prefix = [0];
        reader.read_exact(&mut prefix)?;
        assert_eq!(prefix[0], payload[0]);
        Ok(true)
    });
    assert!(result.is_err());
}
