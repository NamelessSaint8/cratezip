use super::tests::{lzx_header, resource, solid_blob, solid_file};
use super::*;
use std::io::Cursor;

fn small_limits() -> ResourceLimits {
    ResourceLimits {
        max_chunk_bytes: 4,
        max_chunks: 3,
        max_index_entries: 4,
        max_cached_resources: 1,
        ..Default::default()
    }
}

#[test]
fn normal_offsets_include_the_implicit_last_chunk() {
    let header = lzx_header(4);
    let data = b"abcdefghij";
    for offsets in [[4u32, 8], [0, 8], [5, 8], [4, 3], [4, 11], [4, 7]] {
        let mut file: Vec<_> = offsets.into_iter().flat_map(u32::to_le_bytes).collect();
        file.extend(data);
        let blob = resource(0, file.len() as u64, 10, Resource::COMPRESSED);
        let result = ResourceContext::new(&blob, "normal.wim", small_limits())
            .read_resource(&mut Cursor::new(file), &header);
        if offsets == [4, 8] {
            assert_eq!(result.unwrap(), data);
        } else {
            assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("Invalid WIM packed chunk size"),
                "{offsets:?}"
            );
        }
    }
}

#[test]
fn large_normal_resources_use_checked_64_bit_offsets() {
    let chunk = 64 * 1024 * 1024;
    let original = 1u64 << 32;
    let original = original + 1; // More than 4 GiB requires 8-byte offsets.
    let entries = original.div_ceil(chunk) - 1;
    let table: Vec<_> = (1..=entries)
        .flat_map(|index| (index * chunk).to_le_bytes())
        .collect();
    let blob = resource(
        1,
        table.len() as u64 + original,
        original,
        Resource::COMPRESSED,
    );
    let context = ResourceContext::new(&blob, "large.wim", Default::default());
    let layout = || {
        ChunkLayout::new(
            &context,
            ChunkGeometry {
                original,
                chunk,
                table: ChunkTable::Offsets,
            },
            blob.offset + blob.stored_bytes,
        )
        .unwrap()
    };
    let index = layout().read(&context, &mut Cursor::new(&table)).unwrap();
    assert_eq!(
        index.chunk(entries as usize),
        (1 + table.len() as u64 + original - 1, 1, 1)
    );
    let mut corrupt = table;
    corrupt[..8].copy_from_slice(&u64::MAX.to_le_bytes());
    assert!(layout()
        .read(&context, &mut Cursor::new(corrupt))
        .err()
        .unwrap()
        .to_string()
        .contains("Invalid WIM packed chunk size"));
}

#[test]
fn malformed_ranges_and_index_arithmetic_fail_before_output() {
    let header = lzx_header(4);
    let data = vec![0; 32];
    for (blob, message) in [
        (resource(u64::MAX, 2, 2, 0), "WIM resource exceeds its part"),
        (resource(30, 4, 4, 0), "WIM resource exceeds its part"),
        (
            resource(0, 32, u64::MAX, Resource::COMPRESSED),
            "Unsupported WIM chunk count",
        ),
        (
            resource(0, 4, 4, Resource::SPANNED),
            "Unsupported WIM resource flags",
        ),
    ] {
        let mut output = Vec::new();
        let error = ResourceContext::new(&blob, "range.wim", ResourceLimits::default())
            .copy_resource(&mut Cursor::new(&data), &header, &mut output)
            .unwrap_err();
        assert!(error.to_string().contains(message), "{error}");
        assert!(output.is_empty());
    }
    let overflow = solid_file((u64::MAX, 1, 0), &[], b"");
    let blob = solid_blob(overflow.len() as u64, 0, 1);
    let mut decoder = BlobReader::with_limits(ResourceLimits {
        max_chunks: u64::MAX,
        ..Default::default()
    });
    let error = decoder
        .read_blob(
            &mut Cursor::new(overflow),
            BlobRequest {
                header: &header,
                blob: &blob,
                name: "overflow.esd",
            },
        )
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Incomplete WIM solid chunk table"),
        "{error}"
    );
}

#[test]
fn solid_cache_eviction_preserves_cross_resource_streams() {
    let mut first = solid_file((8, 4, 0), &[4, 4], b"abcdefgh");
    first.extend([0; 3]); // Solid resources may contain trailing padding.
    let second = solid_file((4, 4, 0), &[4], b"ijkl");
    let first_resource = resource(
        0,
        first.len() as u64,
        crate::blobs::SOLID_RESOURCE,
        Resource::SOLID,
    );
    let second_resource = resource(
        first.len() as u64,
        second.len() as u64,
        crate::blobs::SOLID_RESOURCE,
        Resource::SOLID,
    );
    let mut blob = solid_blob(0, 2, 9);
    blob.solid = Some(Arc::from([first_resource, second_resource]));
    let mut file = Cursor::new([first, second].concat());
    let header = lzx_header(4);
    for limits in [
        small_limits(),
        ResourceLimits {
            max_index_entries: 10,
            max_cached_resources: 1,
            ..small_limits()
        },
        ResourceLimits {
            max_index_entries: 10,
            max_cached_resources: 0,
            ..small_limits()
        },
    ] {
        let mut decoder = BlobReader::with_limits(limits);
        assert_eq!(
            decoder
                .read_blob(
                    &mut file,
                    BlobRequest {
                        header: &header,
                        blob: &blob,
                        name: "solid.esd"
                    }
                )
                .unwrap(),
            b"cdefghijk"
        );
        assert!(decoder.index_entries + decoder.prefix_entries <= limits.max_index_entries);
        assert_eq!(decoder.indexes.len(), 1);
        blob.resource.offset = 0;
        blob.resource.stored_bytes = 2;
        assert_eq!(
            decoder
                .read_blob(
                    &mut file,
                    BlobRequest {
                        header: &header,
                        blob: &blob,
                        name: "solid.esd"
                    }
                )
                .unwrap(),
            b"ab"
        );
        blob.resource.offset = 2;
        blob.resource.stored_bytes = 9;
    }
}

#[test]
fn solid_run_rejects_duplicate_offsets_and_oversized_chunks() {
    let header = lzx_header(4);
    let file = solid_file((4, 4, 0), &[5], b"abcde");
    let mut blob = solid_blob(file.len() as u64, 0, 1);
    let error = BlobReader::new()
        .read_blob(
            &mut Cursor::new(file),
            BlobRequest {
                header: &header,
                blob: &blob,
                name: "invalid.esd",
            },
        )
        .unwrap_err();
    assert!(error.to_string().contains("Invalid WIM solid chunk size"));
    let file = solid_file((4, 4, 0), &[4], b"abcd");
    let item = resource(
        0,
        file.len() as u64,
        crate::blobs::SOLID_RESOURCE,
        Resource::SOLID,
    );
    blob.solid = Some(Arc::from([item, item]));
    let error = BlobReader::new()
        .read_blob(
            &mut Cursor::new(file),
            BlobRequest {
                header: &header,
                blob: &blob,
                name: "duplicate.esd",
            },
        )
        .unwrap_err();
    assert!(error
        .to_string()
        .contains("Duplicate WIM solid resource offset"));
}

/// A source whose header or table may only be read once for a cached index.
struct OnceIndex {
    file: Cursor<Vec<u8>>,
    index_bytes: usize,
    observed: usize,
}

impl Read for OnceIndex {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let at = self.file.position() as usize;
        let count = self.file.read(output)?;
        if at < self.index_bytes {
            self.observed += count.min(self.index_bytes - at);
            assert!(
                self.observed <= self.index_bytes,
                "decoder reread a validated index"
            );
        }
        Ok(count)
    }
}

impl Seek for OnceIndex {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        self.file.seek(from)
    }
}

#[test]
fn decoder_consumes_the_same_checked_index() {
    let header = lzx_header(4);
    let normal: Vec<_> = [
        4u32.to_le_bytes().as_slice(),
        8u32.to_le_bytes().as_slice(),
        b"abcdefghij",
    ]
    .concat();
    let normal_blob = resource(0, normal.len() as u64, 10, Resource::COMPRESSED);
    let mut normal = OnceIndex {
        file: Cursor::new(normal),
        index_bytes: 8,
        observed: 0,
    };
    assert_eq!(
        ResourceContext::new(&normal_blob, "normal.wim", small_limits())
            .read_resource(&mut normal, &header)
            .unwrap(),
        b"abcdefghij"
    );
    assert_eq!(normal.observed, normal.index_bytes);
    let file = solid_file((8, 4, 0), &[4, 4], b"abcdefgh");
    let mut blob = solid_blob(file.len() as u64, 0, 5);
    let mut reader = OnceIndex {
        file: Cursor::new(file),
        index_bytes: 24,
        observed: 0,
    };
    let mut decoder = BlobReader::with_limits(small_limits());
    assert_eq!(
        decoder
            .read_blob(
                &mut reader,
                BlobRequest {
                    header: &header,
                    blob: &blob,
                    name: "solid.esd"
                }
            )
            .unwrap(),
        b"abcde"
    );
    blob.resource.offset = 5;
    blob.resource.stored_bytes = 3;
    assert_eq!(
        decoder
            .read_blob(
                &mut reader,
                BlobRequest {
                    header: &header,
                    blob: &blob,
                    name: "solid.esd"
                }
            )
            .unwrap(),
        b"fgh"
    );
    assert_eq!(reader.observed, reader.index_bytes);
}

#[test]
fn late_solid_members_skip_evicted_prefix_indexes() {
    let first = solid_file((4, 4, 0), &[4], b"abcd");
    let second = solid_file((4, 4, 0), &[4], b"efgh");
    let third = solid_file((4, 4, 0), &[4], b"ijkl");
    let make =
        |offset, bytes| resource(offset, bytes, crate::blobs::SOLID_RESOURCE, Resource::SOLID);
    let run = Arc::from([
        make(0, first.len() as u64),
        make(first.len() as u64, second.len() as u64),
        make((first.len() + second.len()) as u64, third.len() as u64),
    ]);
    let mut blob = solid_blob(0, 9, 2);
    blob.solid = Some(run);
    let mut source = OnceIndex {
        file: Cursor::new([first, second, third].concat()),
        index_bytes: 20,
        observed: 0,
    };
    let mut decoder = BlobReader::with_limits(ResourceLimits {
        max_index_entries: 10,
        ..small_limits()
    });
    let header = lzx_header(4);
    for _ in 0..2 {
        assert_eq!(
            decoder
                .read_blob(
                    &mut source,
                    BlobRequest {
                        header: &header,
                        blob: &blob,
                        name: "late.esd"
                    }
                )
                .unwrap(),
            b"jk"
        );
    }
    assert_eq!(source.observed, source.index_bytes);
    assert_eq!(decoder.prefix_entries, 3);
}

#[test]
fn a_different_solid_run_at_the_same_offset_cannot_reuse_cached_data() {
    let header = lzx_header(4);
    let mut decoder = BlobReader::with_limits(small_limits());
    for expected in [b"abcd", b"wxyz"] {
        let file = solid_file((4, 4, 0), &[4], expected);
        let blob = solid_blob(file.len() as u64, 0, 4);
        assert_eq!(
            decoder
                .read_blob(
                    &mut Cursor::new(file),
                    BlobRequest {
                        header: &header,
                        blob: &blob,
                        name: "separate.esd"
                    }
                )
                .unwrap(),
            expected
        );
    }
}

#[test]
fn an_evicted_solid_index_must_preserve_its_validated_logical_size() {
    let first = solid_file((8, 4, 0), &[4, 4], b"abcdefgh");
    let second = solid_file((4, 4, 0), &[4], b"ijkl");
    let mut blob = solid_blob(0, 8, 4);
    let one = resource(
        0,
        first.len() as u64,
        crate::blobs::SOLID_RESOURCE,
        Resource::SOLID,
    );
    let two = resource(
        first.len() as u64,
        second.len() as u64,
        crate::blobs::SOLID_RESOURCE,
        Resource::SOLID,
    );
    blob.solid = Some(Arc::from([one, two]));
    let mut source = Cursor::new([first, second].concat());
    let mut decoder = BlobReader::with_limits(ResourceLimits {
        max_index_entries: 10,
        ..small_limits()
    });
    let header = lzx_header(4);
    assert_eq!(
        decoder
            .read_blob(
                &mut source,
                BlobRequest {
                    header: &header,
                    blob: &blob,
                    name: "changed.esd"
                }
            )
            .unwrap(),
        b"ijkl"
    );
    source.get_mut()[..8].copy_from_slice(&7u64.to_le_bytes());
    source.get_mut()[20..24].copy_from_slice(&3u32.to_le_bytes());
    blob.resource.offset = 0;
    let error = decoder
        .read_blob(
            &mut source,
            BlobRequest {
                header: &header,
                blob: &blob,
                name: "changed.esd",
            },
        )
        .unwrap_err();
    assert!(error
        .to_string()
        .contains("WIM solid resource size changed after validation"));
}

#[test]
fn buffered_and_streaming_blob_requests_read_identical_bytes() {
    let header = lzx_header(4);
    let file = solid_file((8, 4, 0), &[4, 4], b"abcdefgh");
    let blob = solid_blob(file.len() as u64, 1, 6);
    let request = BlobRequest {
        header: &header,
        blob: &blob,
        name: "request.esd",
    };
    let mut source = Cursor::new(file);
    let mut decoder = BlobReader::with_limits(small_limits());
    let buffered = decoder.read_blob(&mut source, request).unwrap();
    assert_eq!(buffered, b"bcdefg");
    let mut streamed = Vec::new();
    decoder
        .copy_blob(&mut source, request, &mut streamed)
        .unwrap();
    assert_eq!(streamed, buffered);
    let too_large = resource(0, 1, MEMORY_LIMIT + 1, Resource::COMPRESSED);
    assert!(
        ResourceContext::new(&too_large, "oversized.wim", Default::default())
            .read_resource(&mut Cursor::new(b"x"), &header)
            .unwrap_err()
            .to_string()
            .contains("more bytes than Burnout reads at once")
    );
}
