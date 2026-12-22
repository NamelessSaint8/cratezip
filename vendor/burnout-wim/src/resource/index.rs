use std::io::{Read, Seek, SeekFrom};

use burnout_core::{Error, Result};

use crate::Resource;

/// Bounds applied before reading or allocating a resource's chunk index.
/// The aggregate index limit counts cached `u64` offsets, including each
/// resource's terminal offset. The separate resource count also bounds the
/// cache's map and per-index metadata. Both limits use eviction, so a valid
/// run does not have to fit in the cache at once.
/// Default limits match CrateZip's 64 MiB chunks and one million chunks per
/// resource, with a 64 MiB offset cache and at most 4096 cached resources.
/// The legacy API allows offset zero for standalone resources.
#[derive(Clone, Copy, Debug)]
pub struct ResourceLimits {
    pub minimum_offset: u64,
    pub max_chunk_bytes: u64,
    pub max_chunks: u64,
    pub max_index_entries: usize,
    /// A value of zero retains only the active index, just like one.
    pub max_cached_resources: usize,
}

impl Default for ResourceLimits {
    fn default() -> Self {
        Self {
            minimum_offset: 0,
            max_chunk_bytes: 64 * 1024 * 1024,
            max_chunks: 1_000_000,
            max_index_entries: 8 * 1024 * 1024,
            max_cached_resources: 4096,
        }
    }
}

impl ResourceLimits {
    /// The physical end of a resource if its full range lies in this source.
    pub fn resource_end(self, resource: &Resource, length: u64) -> Option<u64> {
        resource
            .offset
            .checked_add(resource.stored_bytes)
            .filter(|&end| resource.offset >= self.minimum_offset && end <= length)
    }
}

/// A resource's physical location, diagnostic name, and decoder limits.
pub struct ResourceContext<'a> {
    pub(super) resource: &'a Resource,
    pub(super) name: &'a str,
    pub(super) limits: ResourceLimits,
}

impl<'a> ResourceContext<'a> {
    pub fn new(resource: &'a Resource, name: &'a str, limits: ResourceLimits) -> Self {
        Self {
            resource,
            name,
            limits,
        }
    }

    pub(super) fn fault(&self, detail: impl Into<String>) -> Error {
        crate::image_error(
            self.name,
            format!(
                "the resource at byte {}: {}",
                self.resource.offset,
                detail.into()
            ),
        )
    }

    pub(super) fn short(&self) -> Error {
        self.fault("the file ends before the resource does")
    }

    pub(super) fn checked_end(&self, reader: &mut impl Seek) -> Result<u64> {
        let resource = self.resource;
        if resource.flags & (Resource::SPANNED | Resource::FREE) != 0 {
            return Err(self.fault("Unsupported WIM resource flags"));
        }
        let length = reader.seek(SeekFrom::End(0))?;
        self.limits.resource_end(resource, length).ok_or_else(|| {
            self.fault("WIM resource exceeds its part (the file ends before the resource does)")
        })
    }
}

#[derive(Clone, Copy)]
pub(super) enum ChunkTable {
    Offsets,
    Sizes,
}

impl ChunkTable {
    fn geometry(self, original: u64, count: u64) -> (u64, u64, u64) {
        match self {
            Self::Offsets => (0, if original > u32::MAX as u64 { 8 } else { 4 }, count - 1),
            Self::Sizes => (16, 4, count),
        }
    }

    fn invalid_size(self) -> &'static str {
        match self {
            Self::Offsets => "Invalid WIM packed chunk size",
            Self::Sizes => "Invalid WIM solid chunk size (chunks end after the resource or exceed their decoded size)",
        }
    }

    fn overrun(self) -> &'static str {
        match self {
            Self::Offsets => "Invalid WIM packed chunk size",
            Self::Sizes => {
                "WIM solid chunks exceed their resource (its chunks end after the resource does)"
            }
        }
    }
}

pub(super) struct ChunkGeometry {
    pub original: u64,
    pub chunk: u64,
    pub table: ChunkTable,
}

pub(super) struct ChunkLayout {
    original: u64,
    chunk: u64,
    count: usize,
    width: usize,
    entries: usize,
    start: u64,
    end: u64,
    table: ChunkTable,
}

impl ChunkLayout {
    pub(super) fn new(
        context: &ResourceContext<'_>,
        geometry: ChunkGeometry,
        end: u64,
    ) -> Result<Self> {
        let ChunkGeometry {
            original,
            chunk,
            table,
        } = geometry;
        let max_chunk = context.limits.max_chunk_bytes.min(isize::MAX as u64);
        if !chunk.is_power_of_two() || chunk > max_chunk {
            return Err(context.fault(
                "Unsupported WIM chunk size (chunks of 0 bytes or outside the permitted range)",
            ));
        }
        let count = original.div_ceil(chunk);
        if count == 0 || count > context.limits.max_chunks {
            return Err(context.fault("Unsupported WIM chunk count"));
        }
        let (header, width, entries) = table.geometry(original, count);
        let start = entries.checked_mul(width)
            .and_then(|bytes| bytes.checked_add(header))
            .and_then(|bytes| context.resource.offset.checked_add(bytes))
            .filter(|&start| start <= end)
            .ok_or_else(|| context.fault(match table {
                ChunkTable::Offsets => "Incomplete WIM chunk table (its table of chunks is larger than the resource)",
                ChunkTable::Sizes => "Incomplete WIM solid chunk table (its table of chunks is larger than the resource)",
            }))?;
        let max_entries = context
            .limits
            .max_index_entries
            .min(isize::MAX as usize / std::mem::size_of::<u64>());
        let count = usize::try_from(count)
            .ok()
            .filter(|&count| count < max_entries)
            .ok_or_else(|| context.fault("WIM chunk index exceeds its size limit"))?;
        Ok(Self {
            original,
            chunk,
            count,
            width: width as usize,
            entries: entries as usize,
            start,
            end,
            table,
        })
    }

    pub(super) fn index_entries(&self) -> usize {
        self.count + 1
    }

    pub(super) fn read(
        self,
        context: &ResourceContext<'_>,
        reader: &mut impl Read,
    ) -> Result<ChunkIndex> {
        let mut starts = Vec::with_capacity(self.index_entries());
        let mut at = self.start;
        starts.push(at);
        for number in 0..self.count {
            let next = if number == self.entries {
                Some(self.end)
            } else {
                let mut bytes = [0; 8];
                reader
                    .read_exact(&mut bytes[..self.width])
                    .map_err(|_| context.short())?;
                let value = u64::from_le_bytes(bytes);
                match self.table {
                    ChunkTable::Offsets => self.start.checked_add(value),
                    ChunkTable::Sizes => at.checked_add(value),
                }
            };
            let decoded = (self.original - number as u64 * self.chunk).min(self.chunk);
            let next = next.ok_or_else(|| context.fault(self.table.overrun()))?;
            if !(1..=decoded).contains(&next.saturating_sub(at)) {
                return Err(context.fault(self.table.invalid_size()));
            }
            if next > self.end {
                return Err(context.fault(self.table.overrun()));
            }
            starts.push(next);
            at = next;
        }
        Ok(ChunkIndex {
            bytes: self.original,
            chunk_bytes: self.chunk,
            starts,
        })
    }
}

pub(super) struct ChunkIndex {
    pub bytes: u64,
    pub chunk_bytes: u64,
    pub starts: Vec<u64>,
}

impl ChunkIndex {
    pub(super) fn chunk(&self, number: usize) -> (u64, usize, usize) {
        let from = self.starts[number];
        let packed = (self.starts[number + 1] - from) as usize;
        let decoded =
            (self.bytes - number as u64 * self.chunk_bytes).min(self.chunk_bytes) as usize;
        (from, packed, decoded)
    }
}
