use std::io::Cursor;

use super::*;

#[test]
fn shared_bounded_reader_reads_with_4_gib_remaining() {
    let mut inner = Cursor::new(vec![0x5Au8; 16]);
    let shared = Rc::new(RefCell::new(&mut inner));
    let mut reader = SharedBoundedReader::new(shared, (0, 1 << 32));

    let mut buf = [0u8; 16];
    assert_eq!(reader.read(&mut buf).unwrap(), 16);
    assert_eq!(buf, [0x5A; 16]);
}

/// An archive with an empty header.
fn empty_archive() -> Cursor<Vec<u8>> {
    let header = [K_HEADER, K_END];
    let mut start = Vec::new();
    start.extend_from_slice(&0u64.to_le_bytes());
    start.extend_from_slice(&(header.len() as u64).to_le_bytes());
    start.extend_from_slice(&crc32fast::hash(&header).to_le_bytes());
    let mut bytes = SEVEN_Z_SIGNATURE.to_vec();
    bytes.extend_from_slice(&[0, 4]);
    bytes.extend_from_slice(&crc32fast::hash(&start).to_le_bytes());
    bytes.extend_from_slice(&start);
    bytes.extend_from_slice(&header);
    Cursor::new(bytes)
}

#[test]
fn readers_from_an_archive_keep_its_memory_limit() {
    let mut source = empty_archive();
    let archive = Archive::read_with_memory_limit(&mut source, &Password::empty(), 1024).unwrap();
    let password = Password::empty();

    let block_decoder = BlockDecoder::new(1, 0, &archive, &password, &mut source);
    assert_eq!(block_decoder.request.memory_limit_kb, 1024);

    let reader = ArchiveReader::from_archive(archive, source, Password::empty());
    assert_eq!(reader.memory_limit_kb, 1024);
}
