use super::*;

#[test]
fn decoded_length_checks_preserve_read_and_push_writer_results() {
    for (expected, contents, accepted) in [
        (0, b"".as_slice(), true),
        (3, b"abc".as_slice(), true),
        (Entry::UNKNOWN_SIZE, b"abc".as_slice(), true),
        (0, b"abc".as_slice(), false),
        (4, b"abc".as_slice(), false),
    ] {
        let entry = Entry::new("member".into(), EntryKind::File, expected);
        for push in [false, true] {
            let rows = Rc::new(RefCell::new(vec![ArchiveManifestEntry {
                name: entry.name.clone(),
                kind: entry.kind,
                size: entry.size,
                sha256: None,
                metadata: entry.metadata,
            }]));
            let mut sink = DigestSink {
                rows: rows.clone(),
                index: 0,
                hash: Sha256::new(),
                count: 0,
            };
            let result = if push {
                sink.write_all(contents).unwrap();
                sink.flush().map_err(anyhow::Error::from)
            } else {
                entry.write_verified(Some(sink), |out| Ok(io::copy(&mut &*contents, out)?))
            };
            let rows = rows.borrow();
            let row = &rows[0];
            if accepted {
                result.unwrap();
                assert_eq!(row.size, contents.len() as u64);
                assert_eq!(row.sha256, Some(format!("{:x}", Sha256::digest(contents))));
            } else {
                let error = result.unwrap_err();
                assert_eq!(error.to_string(), "Wrong extracted size for member");
                if push {
                    assert_eq!(
                        error.downcast_ref::<io::Error>().unwrap().kind(),
                        io::ErrorKind::Other
                    );
                }
                assert_eq!(row.size, expected);
                assert!(row.sha256.is_none());
            }
        }
    }
}
