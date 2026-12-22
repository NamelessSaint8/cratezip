//! The bytes of one resource of a WIM file, decompressed.
//!
//! A compressed resource starts with a table of its chunks: one entry for
//! each chunk but the first, which gives where the chunk starts after the
//! table. An entry has 4 bytes, or 8 when the resource holds more than
//! 4 GiB. A chunk that compression did not make smaller is stored as it is.

mod index;
use index::{ChunkGeometry, ChunkIndex, ChunkLayout, ChunkTable};
pub use index::{ResourceContext, ResourceLimits};
use std::collections::{HashMap, HashSet};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::sync::Arc;

use burnout_core::Result;

use crate::blobs::Blob;
use crate::header::{Compression, Header, Resource};
use crate::{lzms, lzx, xpress};

/// The decompressor of the chunks, and what it needs.
#[derive(Clone, Copy)]
enum Decoder {
    Lzx(u32),
    Xpress,
    Lzms,
}

/// The largest resource that `read_resource` holds in memory at once.
/// `copy_resource` takes any size.
const MEMORY_LIMIT: u64 = 1 << 32;

/// Read and decompress `resource` of the WIM file that `reader` gives.
/// `name` names the file in an error.
pub fn read_resource<R: Read + Seek>(
    reader: &mut R,
    header: &Header,
    resource: &Resource,
    name: &str,
) -> Result<Vec<u8>> {
    ResourceContext::new(resource, name, ResourceLimits::default()).read_resource(reader, header)
}

impl ResourceContext<'_> {
    /// Read a resource using the same validated chunk index as the streaming decoder.
    pub fn read_resource<R: Read + Seek>(
        &self,
        reader: &mut R,
        header: &Header,
    ) -> Result<Vec<u8>> {
        read_buffered(self, self.resource.original_bytes, |out| {
            self.copy_resource(reader, header, out)
        })
    }
}

fn read_buffered(
    context: &ResourceContext<'_>,
    bytes: u64,
    copy: impl FnOnce(&mut Vec<u8>) -> Result<()>,
) -> Result<Vec<u8>> {
    if bytes > MEMORY_LIMIT.min(isize::MAX as u64) {
        return Err(context.fault("resource holds more bytes than Burnout reads at once"));
    }
    let mut out = Vec::new();
    copy(&mut out)?;
    Ok(out)
}

impl ResourceContext<'_> {
    /// Copy a resource with the declared decoder bounds.

    pub fn copy_resource<R: Read + Seek, W: Write>(
        &self,
        reader: &mut R,
        header: &Header,
        out: &mut W,
    ) -> Result<()> {
        let resource = self.resource;
        let end = self.checked_end(reader)?;
        if resource.flags & Resource::SOLID != 0 {
            return Err(self.fault("it is solid, and Burnout does not read a solid resource yet"));
        }
        reader.seek(SeekFrom::Start(resource.offset))?;
        if !resource.is_compressed() {
            if resource.stored_bytes != resource.original_bytes {
                return Err(self.fault(
                    "Invalid WIM resource size (it is not compressed, and its two sizes differ)",
                ));
            }
            let copied = io::copy(&mut reader.take(resource.stored_bytes), out)?;
            if copied != resource.stored_bytes {
                return Err(self.short());
            }
            return Ok(());
        }

        let layout = ChunkLayout::new(
            self,
            ChunkGeometry {
                original: resource.original_bytes,
                chunk: header.chunk_bytes as u64,
                table: ChunkTable::Offsets,
            },
            end,
        )?;
        let index = layout.read(self, reader)?;
        let decoder = decoder(header.compression(), header.chunk_bytes)
            .map_err(|detail| self.fault(detail))?;
        let mut lzms = None;
        let mut input = Vec::new();
        let mut output = Vec::new();
        for number in 0..index.starts.len() - 1 {
            let (_, packed, decoded) = index.chunk(number);
            input.resize(packed, 0);
            output.resize(decoded, 0);
            reader.read_exact(&mut input).map_err(|_| self.short())?;
            decode_chunk(Some(decoder), &input, &mut output, &mut lzms)
                .map_err(|detail| self.fault(format!("chunk {number}: {detail}")))?;
            out.write_all(&output)?;
        }
        Ok(())
    }
}

fn decode_chunk(
    decoder: Option<Decoder>,
    input: &[u8],
    output: &mut [u8],
    lzms: &mut Option<lzms::Decompressor>,
) -> std::result::Result<(), String> {
    if input.len() == output.len() {
        output.copy_from_slice(input);
        return Ok(());
    }
    match decoder {
        Some(Decoder::Lzx(order)) => lzx::decompress(input, output, order),
        Some(Decoder::Xpress) => xpress::decompress(input, output),
        Some(Decoder::Lzms) => lzms
            .get_or_insert_with(lzms::Decompressor::new)
            .decompress(input, output)
            .map_err(|e| e.to_string()),
        None => Err("it is compressed, and its header names no compression".to_string()),
    }
}

/// The source description for a logical stream in a WIM image.
#[derive(Clone, Copy)]
pub struct BlobRequest<'a> {
    pub header: &'a Header,
    pub blob: &'a Blob,
    pub name: &'a str,
}

/// Reads the streams of a WIM file, including streams of solid resources.
/// The reader caches bounded validated indexes and the last decoded chunk.
#[derive(Default)]
pub struct BlobReader {
    limits: ResourceLimits,
    indexes: HashMap<u64, SolidIndex>,
    index_entries: usize,
    prefix_entries: usize,
    run: Option<ValidatedRun>,
    chunk: Option<(u64, u64, Vec<u8>)>,
    lzms: Option<lzms::Decompressor>,
}

struct ValidatedRun {
    resources: Arc<[Resource]>,
    size: u64,
    ends: Option<Vec<u64>>,
}

impl ValidatedRun {
    fn start(&self, offset: u64) -> (usize, u64) {
        let Some(ends) = &self.ends else {
            return (0, 0);
        };
        let first = ends.partition_point(|&end| end <= offset);
        let base = first.checked_sub(1).map_or(0, |previous| ends[previous]);
        (first, base)
    }

    fn verify_end(&self, position: usize, end: u64, context: &ResourceContext<'_>) -> Result<()> {
        if self.ends.as_ref().is_some_and(|ends| ends[position] != end) {
            return Err(context.fault("WIM solid resource size changed after validation"));
        }
        Ok(())
    }
}

struct SolidIndex {
    chunks: ChunkIndex,
    decoder: Option<Decoder>,
}

impl BlobReader {
    pub fn new() -> BlobReader {
        Self::default()
    }

    /// Configure limits for one WIM part.
    pub fn with_limits(limits: ResourceLimits) -> Self {
        Self {
            limits,
            ..Default::default()
        }
    }

    /// Read a logical stream described by a single request.
    pub fn read_blob<R: Read + Seek>(
        &mut self,
        reader: &mut R,
        request: BlobRequest<'_>,
    ) -> Result<Vec<u8>> {
        let context = ResourceContext::new(&request.blob.resource, request.name, self.limits);
        read_buffered(&context, request.blob.bytes(), |out| {
            self.copy_blob(reader, request, out)
        })
    }

    /// Copy a logical stream described by a single request.
    pub fn copy_blob<R: Read + Seek, W: Write>(
        &mut self,
        reader: &mut R,
        request: BlobRequest<'_>,
        out: &mut W,
    ) -> Result<()> {
        let BlobRequest { header, blob, name } = request;
        let context = ResourceContext::new(&blob.resource, name, self.limits);
        let Some(run) = &blob.solid else {
            return context.copy_resource(reader, header, out);
        };
        let total = self.validate_run(reader, run, name)?;
        let mut at = blob.resource.offset;
        let mut left = blob.bytes();
        if at.checked_add(left).map_or(true, |end| end > total) {
            return Err(context.fault("WIM file exceeds its solid resources (a stream ends after the end of its solid resources)"));
        }
        let (first, mut base) = self.run.as_ref().unwrap().start(at);
        for (position, resource) in run.iter().enumerate().skip(first) {
            if left == 0 {
                break;
            }
            let physical = ResourceContext::new(resource, name, self.limits);
            let index = self.index(reader, &physical)?;
            let end = base
                .checked_add(index.chunks.bytes)
                .ok_or_else(|| context.fault("WIM solid resource length overflow"))?;
            let chunk_bytes = index.chunks.chunk_bytes;
            self.run
                .as_ref()
                .unwrap()
                .verify_end(position, end, &physical)?;
            while left > 0 && at < end {
                let number = (at - base) / chunk_bytes;
                let bytes = self.chunk(reader, &physical, number)?;
                let from = (at - base - number * chunk_bytes) as usize;
                let take = (bytes.len() - from).min(left.min(usize::MAX as u64) as usize);
                out.write_all(&bytes[from..from + take])?;
                at += take as u64;
                left -= take as u64;
            }
            base = end;
        }
        if left > 0 {
            return Err(context.fault("a stream ends after the end of its solid resources"));
        }
        Ok(())
    }

    fn validate_run(
        &mut self,
        reader: &mut (impl Read + Seek),
        run: &Arc<[Resource]>,
        name: &str,
    ) -> Result<u64> {
        if let Some(previous) = self
            .run
            .as_ref()
            .filter(|previous| Arc::ptr_eq(&previous.resources, run))
        {
            return Ok(previous.size);
        }
        self.run = None;
        self.clear_indexes();
        // Keep the prefix index only when the cache can also accommodate
        // the largest permitted chunk index. Unusual runs can still decode
        // by walking their resources without storing an unbounded prefix.
        let largest_index = usize::try_from(self.limits.max_chunks)
            .unwrap_or(usize::MAX)
            .saturating_add(1);
        let prefix_budget = self.limits.max_index_entries.saturating_sub(largest_index);
        let mut ends = (run.len() <= prefix_budget).then(|| Vec::with_capacity(run.len()));
        self.prefix_entries = ends.as_ref().map_or(0, |_| run.len());
        let mut size = 0u64;
        let mut offsets = HashSet::new();
        for resource in run.iter() {
            let context = ResourceContext::new(resource, name, self.limits);
            if !offsets.insert(resource.offset) {
                return Err(context.fault("Duplicate WIM solid resource offset"));
            }
            let bytes = self.index(reader, &context)?.chunks.bytes;
            size = size
                .checked_add(bytes)
                .ok_or_else(|| context.fault("WIM solid resource length overflow"))?;
            if let Some(ends) = &mut ends {
                ends.push(size);
            }
        }
        self.run = Some(ValidatedRun {
            resources: run.clone(),
            size,
            ends,
        });
        Ok(size)
    }

    fn clear_indexes(&mut self) {
        self.indexes.clear();
        self.index_entries = 0;
        self.chunk = None;
    }

    fn index<R: Read + Seek>(
        &mut self,
        reader: &mut R,
        context: &ResourceContext<'_>,
    ) -> Result<&SolidIndex> {
        let resource = context.resource;
        if !self.indexes.contains_key(&resource.offset) {
            let (layout, decoder) = solid_layout(context, reader)?;
            let entries = layout.index_entries();
            if self.index_entries > self.limits.max_index_entries - self.prefix_entries - entries
                || self.indexes.len() >= self.limits.max_cached_resources.max(1)
            {
                self.clear_indexes();
            }
            let chunks = layout.read(context, reader)?;
            self.index_entries += entries;
            self.indexes
                .insert(resource.offset, SolidIndex { chunks, decoder });
        }
        Ok(&self.indexes[&resource.offset])
    }

    fn chunk<R: Read + Seek>(
        &mut self,
        reader: &mut R,
        context: &ResourceContext<'_>,
        number: u64,
    ) -> Result<&[u8]> {
        let resource = context.resource;
        let key = (resource.offset, number);
        if !matches!(&self.chunk, Some((r, n, _)) if (*r, *n) == key) {
            let index = &self.indexes[&resource.offset];
            let (from, packed, decoded) = index.chunks.chunk(number as usize);
            let mut input = vec![0; packed];
            reader.seek(SeekFrom::Start(from))?;
            reader.read_exact(&mut input).map_err(|_| context.short())?;
            let mut output = self
                .chunk
                .take()
                .map(|(_, _, bytes)| bytes)
                .unwrap_or_default();
            output.resize(decoded, 0);
            decode_chunk(index.decoder, &input, &mut output, &mut self.lzms)
                .map_err(|detail| context.fault(format!("chunk {number}: {detail}")))?;
            self.chunk = Some((key.0, key.1, output));
        }
        Ok(&self.chunk.as_ref().expect("the chunk is there").2)
    }
}

fn solid_layout(
    context: &ResourceContext<'_>,
    reader: &mut (impl Read + Seek),
) -> Result<(ChunkLayout, Option<Decoder>)> {
    let end = context.checked_end(reader)?;
    if context.resource.stored_bytes < 16 {
        return Err(context.fault("Incomplete WIM solid resource header"));
    }
    let mut head = [0; 16];
    reader.seek(SeekFrom::Start(context.resource.offset))?;
    reader.read_exact(&mut head).map_err(|_| context.short())?;
    let bytes = u64::from_le_bytes(head[..8].try_into().unwrap());
    let chunk_bytes = u32::from_le_bytes(head[8..12].try_into().unwrap());
    let format = u32::from_le_bytes(head[12..16].try_into().unwrap());
    let layout = ChunkLayout::new(
        context,
        ChunkGeometry {
            original: bytes,
            chunk: u64::from(chunk_bytes),
            table: ChunkTable::Sizes,
        },
        end,
    )?;
    let compression = Compression::from_solid_id(format)
        .ok_or_else(|| context.fault(format!("its header names compression {format}")))?;
    let decoder = (compression != Compression::None)
        .then(|| decoder(compression, chunk_bytes))
        .transpose()
        .map_err(|detail| context.fault(detail))?;
    Ok((layout, decoder))
}

/// Construct the same decoder for ordinary and solid resource compression.
fn decoder(compression: Compression, chunk_bytes: u32) -> std::result::Result<Decoder, String> {
    match compression {
        Compression::None => {
            Err("it is compressed, and the WIM header names no compression".to_string())
        }
        Compression::Xpress => Ok(Decoder::Xpress),
        Compression::Lzms => Ok(Decoder::Lzms),
        Compression::Lzx => lzx::window_order(chunk_bytes)
            .map(Decoder::Lzx)
            .ok_or_else(|| format!("LZX with chunks of {chunk_bytes} bytes")),
    }
}

#[cfg(test)]
mod bounded_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::header::tests::header;
    use std::io::Cursor;

    pub(super) fn lzx_header(chunk: u32) -> Header {
        let mut b = header(0x0004_0002, 1, (0, 0));
        b[0x14..0x18].copy_from_slice(&chunk.to_le_bytes());
        Header::parse(&b, "a.wim").unwrap()
    }

    pub(super) fn resource(offset: u64, stored: u64, original: u64, flags: u8) -> Resource {
        Resource {
            stored_bytes: stored,
            flags,
            offset,
            original_bytes: original,
        }
    }

    #[test]
    fn a_resource_that_is_not_compressed_reads_as_it_is() {
        let file = b"xxxxhello".to_vec();
        let h = lzx_header(32768);
        let r = resource(4, 5, 5, 0);
        let got = read_resource(&mut Cursor::new(file), &h, &r, "a.wim").unwrap();
        assert_eq!(got, b"hello");
    }

    #[test]
    fn chunks_that_compression_did_not_shrink_are_copied() {
        // Chunks of 4 bytes, 10 bytes in all: two entries in the table.
        let mut file = Vec::new();
        file.extend_from_slice(&4u32.to_le_bytes());
        file.extend_from_slice(&8u32.to_le_bytes());
        file.extend_from_slice(b"abcdefghij");
        let mut b = header(0x0004_0002, 1, (0, 0));
        b[0x14..0x18].copy_from_slice(&4u32.to_le_bytes());
        let h = Header::parse(&b, "a.wim").unwrap();
        let r = resource(0, file.len() as u64, 10, Resource::COMPRESSED);
        let got = read_resource(&mut Cursor::new(file), &h, &r, "a.wim").unwrap();
        assert_eq!(got, b"abcdefghij");
    }

    #[test]
    fn a_damaged_or_unknown_resource_is_refused() {
        let h = lzx_header(32768);
        let cases = [
            (resource(0, 4, 4, Resource::SOLID), "is solid"),
            (resource(0, 4, 5, 0), "two sizes differ"),
            (resource(0, 100, 100, 0), "ends before the resource does"),
            (
                resource(0, 4, 70000, Resource::COMPRESSED),
                "larger than the resource",
            ),
        ];
        for (r, says) in cases {
            let e = read_resource(&mut Cursor::new(vec![0u8; 8]), &h, &r, "a.wim").unwrap_err();
            assert!(e.to_string().contains(says), "{says}: {e}");
        }
        let mut b = header(0x0004_0002, 1, (0, 0));
        b[0x14..0x18].copy_from_slice(&0u32.to_le_bytes());
        let no_chunks = Header::parse(&b, "a.wim").unwrap();
        let r = resource(0, 4, 8, Resource::COMPRESSED);
        let e = read_resource(&mut Cursor::new(vec![0u8; 8]), &no_chunks, &r, "a.wim").unwrap_err();
        assert!(e.to_string().contains("chunks of 0 bytes"), "{e}");

        let mut no_compression = lzx_header(4);
        no_compression.flags = 0;
        let r = resource(0, 2, 4, Resource::COMPRESSED);
        let e =
            read_resource(&mut Cursor::new([0u8; 2]), &no_compression, &r, "a.wim").unwrap_err();
        assert!(e.to_string().contains("header names no compression"), "{e}");
    }

    /// A solid resource at byte 0 of a file: its header, its table of chunk
    /// sizes and its chunks, stored as they are.
    pub(super) fn solid_file(header: (u64, u32, u32), sizes: &[u32], data: &[u8]) -> Vec<u8> {
        let (bytes, chunk, format) = header;
        let mut f = Vec::new();
        f.extend_from_slice(&bytes.to_le_bytes());
        f.extend_from_slice(&chunk.to_le_bytes());
        f.extend_from_slice(&format.to_le_bytes());
        for s in sizes {
            f.extend_from_slice(&s.to_le_bytes());
        }
        f.extend_from_slice(data);
        f
    }

    pub(super) fn solid_blob(file_bytes: u64, offset: u64, size: u64) -> Blob {
        let run: std::sync::Arc<[Resource]> = std::sync::Arc::from(vec![resource(
            0,
            file_bytes,
            crate::blobs::SOLID_RESOURCE,
            Resource::SOLID | Resource::COMPRESSED,
        )]);
        Blob {
            resource: resource(offset, size, 0, Resource::SOLID),
            part: 1,
            references: 1,
            hash: [0; 20],
            solid: Some(run),
        }
    }

    #[test]
    fn a_stream_reads_across_the_chunks_of_a_solid_resource() {
        // Chunks of 4 bytes, 10 bytes in all, each stored as it is.
        let file = solid_file((10, 4, 3), &[4, 4, 2], b"abcdefghij");
        let h = lzx_header(32768);
        let mut reader = BlobReader::new();
        let mut cursor = Cursor::new(file.clone());
        let blob = solid_blob(file.len() as u64, 2, 7);
        assert_eq!(
            reader
                .read_blob(
                    &mut cursor,
                    BlobRequest {
                        header: &h,
                        blob: &blob,
                        name: "a.esd"
                    }
                )
                .unwrap(),
            b"cdefghi"
        );
        let tail = solid_blob(file.len() as u64, 9, 1);
        assert_eq!(
            reader
                .read_blob(
                    &mut cursor,
                    BlobRequest {
                        header: &h,
                        blob: &tail,
                        name: "a.esd"
                    }
                )
                .unwrap(),
            b"j"
        );
        let past = solid_blob(file.len() as u64, 8, 5);
        let e = reader
            .read_blob(
                &mut cursor,
                BlobRequest {
                    header: &h,
                    blob: &past,
                    name: "a.esd",
                },
            )
            .unwrap_err();
        assert!(e.to_string().contains("after the end of its solid"), "{e}");
    }

    #[test]
    fn a_damaged_solid_resource_is_refused() {
        let h = lzx_header(32768);
        let cases = [
            (vec![0; 15], "Incomplete WIM solid resource header"),
            (
                solid_file((4, 4, 0), &[2], b"ab"),
                "header names no compression",
            ),
            (solid_file((10, 0, 3), &[], b""), "chunks of 0 bytes"),
            (
                solid_file((10, 4, 9), &[4, 4, 2], b"abcdefghij"),
                "compression 9",
            ),
            (
                solid_file((10, 4, 3), &[4, 4, 9], b"abcdefghij"),
                "end after the resource",
            ),
            (
                solid_file((1 << 20, 4, 3), &[], b""),
                "larger than the resource",
            ),
        ];
        for (file, says) in cases {
            let blob = solid_blob(file.len() as u64, 0, 1);
            let e = BlobReader::new()
                .read_blob(
                    &mut Cursor::new(file),
                    BlobRequest {
                        header: &h,
                        blob: &blob,
                        name: "a.esd",
                    },
                )
                .unwrap_err();
            assert!(e.to_string().contains(says), "{says}: {e}");
        }
    }
}
