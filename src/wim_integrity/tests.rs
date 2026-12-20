use super::*;
use burnout_wim::sha1::sha1;
use std::io::Cursor;

#[test]
fn verifies_independent_integrity_chunks_and_checks_cancellation() {
    let payload = b"two chunks";
    let mut source = Cursor::new([vec![0; HEADER_BYTES], payload.to_vec()].concat());
    let end = source.get_ref().len() as u64;
    let chunk = 5u32;
    let count = payload.len().div_ceil(chunk as usize) as u32;
    let size = TABLE_HEADER_SIZE as u32 + count * CHECKSUM_BYTES as u32;
    let mut table = Vec::new();
    for field in [size, count, chunk] {
        table.extend_from_slice(&field.to_le_bytes());
    }
    for part in payload.chunks(chunk as usize) {
        table.extend_from_slice(&sha1(part));
    }
    let mut checks = 0;
    verify(&mut source, end, &table, || {
        checks += 1;
        Ok(())
    })
    .unwrap();
    assert_eq!(checks, count as usize);
    let cancelled = verify(&mut source, end, &table, || anyhow::bail!("cancelled")).unwrap_err();
    assert_eq!(cancelled.to_string(), "cancelled");

    table[TABLE_HEADER_SIZE + CHECKSUM_BYTES] ^= 1;
    assert!(
        verify(&mut source, end, &table, || Ok(()))
            .unwrap_err()
            .to_string()
            .contains("checksum mismatch in chunk 2")
    );
}

#[test]
fn rejects_invalid_integrity_range_and_zero_chunk_size() {
    let mut source = Cursor::new(vec![0; HEADER_BYTES + 1]);
    let end = source.get_ref().len() as u64;
    let mut table = create(&mut source, end).unwrap();
    assert!(verify(&mut source, (HEADER_BYTES - 1) as u64, &table, || Ok(())).is_err());
    table[8..12].fill(0);
    assert!(verify(&mut source, end, &table, || Ok(())).is_err());
    let empty = create(&mut source, HEADER_BYTES as u64).unwrap();
    assert_eq!(empty.len(), TABLE_HEADER_SIZE);
    verify(&mut source, HEADER_BYTES as u64, &empty, || Ok(())).unwrap();
}
