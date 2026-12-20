use super::*;
use burnout_wim::sha1::sha1;
use std::fs;

#[test]
fn bounded_wim_blob_copy_rejects_oversized_output_before_decoding() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("payload.txt");
    let payload = b"bounded WIM resource";
    fs::write(&source, payload).unwrap();
    let archive = temp.path().join("bounded.wim");
    crate::create(&[source], &archive).unwrap();
    let (mut reader, _) =
        WimArchive::open_for_edit(ArchiveSource::open(&archive).unwrap(), &archive).unwrap();
    let hash = sha1(payload);
    let size = payload.len() as u64;
    let mut output = Vec::new();
    let error = reader
        .copy_edit_blob(&hash, &mut output, size - 1)
        .unwrap_err();
    assert!(error.to_string().contains("exceeds its"));
    assert!(output.is_empty());
    assert_eq!(
        reader.copy_edit_blob(&hash, &mut output, size).unwrap(),
        size
    );
    assert_eq!(output, payload);
}
