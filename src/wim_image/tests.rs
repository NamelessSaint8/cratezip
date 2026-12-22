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

#[test]
fn wim_decoder_packets_are_bounded() {
    let payload = vec![0x5a; MEMBER_WRITE_BYTES + 1];
    let (send, receive) = sync_channel(2);
    let mut writer = PacketWriter(&send);
    writer.write_all(&payload).unwrap();
    writer.flush().unwrap();
    for expected in payload.chunks(MEMBER_WRITE_BYTES) {
        let MemberPacket::Data(bytes) = receive.recv().unwrap().unwrap() else {
            panic!("expected decoded packet");
        };
        assert_eq!(bytes, expected);
    }
    assert!(receive.try_recv().is_err());
}

#[test]
fn wim_packet_reader_rejects_a_missing_completion() {
    let (send, receive) = sync_channel(1);
    PacketWriter(&send).write_all(b"partial file").unwrap();
    drop(send);
    let mut output = Vec::new();
    let error = receive_member(&receive, &mut output).unwrap_err();
    assert_eq!(output, b"partial file");
    assert_eq!(
        error.downcast_ref::<io::Error>().unwrap().kind(),
        io::ErrorKind::UnexpectedEof
    );
}

#[test]
fn wim_output_limits_and_cancellation_leave_no_destination() {
    use crate::{ExtractionControl, Selection};
    use std::sync::{Arc, Mutex};

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let source = root.join("large.bin");
    fs::write(&source, vec![0x5a; MEMBER_WRITE_BYTES * 3]).unwrap();
    let archive = root.join("large.wim");
    crate::create(&[source], &archive).unwrap();

    let error = crate::test_with_password(&archive, Some(b"fixture")).unwrap_err();
    assert!(format!("{error:#}").contains("WIM images do not use passwords"));

    let limited = root.join("limited");
    let error =
        crate::extract_with_output_limit(&archive, &limited, Default::default(), 4096).unwrap_err();
    assert!(format!("{error:#}").contains("output size limit"));
    assert!(!limited.exists());

    let state = Arc::new(Mutex::new((None::<ExtractionControl>, 0)));
    let callback = Arc::downgrade(&state);
    let control = ExtractionControl::with_progress(move |bytes| {
        let state = callback.upgrade().unwrap();
        let mut state = state.lock().unwrap();
        state.1 = bytes;
        assert!(state.0.as_ref().unwrap().cancel());
    });
    state.lock().unwrap().0 = Some(control.clone());
    let cancelled = root.join("cancelled");
    let error = crate::extract_selected_controlled(
        &archive,
        Some(&cancelled),
        Default::default(),
        &Selection::default(),
        false,
        &control,
    )
    .unwrap_err();
    assert!(format!("{error:#}").contains("cancelled"));
    assert!(!cancelled.exists());
    assert!((1..=MEMBER_WRITE_BYTES as u64).contains(&state.lock().unwrap().1));
    assert!(fs::read_dir(root).unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".seven-extract-")
    }));
}
