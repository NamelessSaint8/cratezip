use std::{
    cell::{Cell, RefCell},
    fs::File,
    io,
    io::{Read, Seek, SeekFrom},
    num::NonZeroUsize,
    rc::Rc,
    sync::OnceLock,
};

use crc32fast::Hasher;
use lzma_rust2::filter::bcj2::Bcj2Reader;

use crate::{
    ByteReader, Password,
    archive::*,
    bitset::BitSet,
    block::*,
    decoder::{DecoderMemory, add_decoder, charge_bcj2},
    error::Error,
};

pub(crate) const MAX_MEM_LIMIT_KB: usize = usize::MAX / 1024;
/// The size an inner coder of a block may declare beyond twice the block output.
const MAX_INNER_CODER_SURPLUS: u64 = 64 * 1024;
/// The header bytes an entry limit allows for each entry. A name holds at most 32,767 UTF-16
/// units on Windows.
const MAX_HEADER_BYTES_PER_ENTRY: usize = 64 * 1024;
/// The header bytes an entry limit allows in addition to those of the entries.
const MAX_HEADER_BYTES_BASE: usize = 1024 * 1024;
/// The memory an entry limit allows the decoders of an encoded header at least. A writer can
/// choose a dictionary larger than the header.
const MIN_HEADER_DECODER_BYTES: usize = 64 * 1024 * 1024;

/// Upper bound for eagerly pre-allocating an output buffer from an archive-declared
/// (untrusted) uncompressed size. The buffer still grows to the real size as data is
/// read; this only stops a tiny archive from forcing a huge up-front allocation.
const MAX_PREALLOC_BYTES: usize = 4 << 20;

/// The window at the end of an archive that the search for an end header reads.
const END_HEADER_SEARCH_LIMIT: u64 = 512;

/// The decoder nests one reader for each coder of a block. 7-Zip accepts at most 64 coders in a
/// block.
const MAX_BLOCK_CODERS: usize = 64;

/// The bind pair lookups of a block scan all of its streams. 7-Zip accepts at most 64 input
/// streams in a block.
const MAX_BLOCK_IN_STREAMS: u64 = 64;

/// Controls archive entry iteration after an entry callback returns.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EntryDecision {
    /// Drain any unread data, validate the current entry, and continue
    /// with the next entry.
    Continue,
    /// Abandon the remainder of the current compression block and continue
    /// with the next independent block.
    ///
    /// Later entries in the same solid block are skipped. Unread data in the
    /// abandoned block is not drained or validated. For a streamless entry
    /// without an owning block, this has the same effect as `Continue`.
    SkipBlock,
    /// Stop iterating over the archive without draining or validating
    /// unread data.
    Stop,
}

mod block_header;
mod coder_graph;
mod decode;
mod entries;
mod files;
mod framing;
mod header;
mod header_primitives;
mod stream_headers;
mod stream_map;

use decode::DecodeRequest;
pub use entries::BlockDecoder;
use framing::*;
use header_primitives::*;

/// Reads a 7z archive file.
pub struct ArchiveReader<R: Read + Seek> {
    source: R,
    archive: Archive,
    password: Password,
    thread_count: u32,
    memory_limit_kb: usize,
    /// The indices of the entries, sorted by name. Entries with the same name keep their
    /// order.
    index: OnceLock<Vec<usize>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl ArchiveReader<File> {
    /// Opens a 7z archive file at the given `path` and creates a [`ArchiveReader`] to read it.
    #[inline]
    pub fn open(path: impl AsRef<std::path::Path>, password: Password) -> Result<Self, Error> {
        let file = File::open(path.as_ref())
            .map_err(|e| Error::file_open(e, path.as_ref().to_string_lossy().to_string()))?;
        Self::new(file, password)
    }
}

impl<R: Read + Seek> ArchiveReader<R> {
    /// Creates a [`ArchiveReader`] to read a 7z archive file from the given `source` reader.
    #[inline]
    pub fn new(source: R, password: Password) -> Result<Self, Error> {
        Self::new_with_memory_limit(source, password, MAX_MEM_LIMIT_KB)
    }

    /// Creates a reader with a memory limit in KiB.
    ///
    /// The limit applies separately to the header with its parsed metadata
    /// and to each decoder dictionary/model. It does not bound total process memory or the
    /// amount of extracted output.
    pub fn new_with_memory_limit(
        source: R,
        password: Password,
        memory_limit_kb: usize,
    ) -> Result<Self, Error> {
        Self::new_with_limits(source, password, memory_limit_kb, usize::MAX)
    }

    /// Creates a reader with a memory limit in KiB and a limit on the number of entries. The
    /// entry limit is checked before the entries are allocated.
    pub(crate) fn new_with_limits(
        mut source: R,
        password: Password,
        memory_limit_kb: usize,
        max_entries: usize,
    ) -> Result<Self, Error> {
        let archive =
            Archive::read_with_limits(&mut source, &password, memory_limit_kb, max_entries)?;

        Ok(Self::from_archive(archive, source, password))
    }

    /// Creates an [`ArchiveReader`] from an existing [`Archive`] instance.
    ///
    /// This is useful when you already have a parsed archive and want to create a reader
    /// without re-parsing the archive structure.
    ///
    /// # Arguments
    /// * `archive` - An existing parsed archive instance
    /// * `source` - The reader providing access to the archive data
    /// * `password` - Password for encrypted archives
    #[inline]
    pub fn from_archive(archive: Archive, source: R, password: Password) -> Self {
        let mut reader = Self {
            source,
            memory_limit_kb: archive.memory_limit_kb,
            archive,
            password,
            thread_count: 1,
            index: OnceLock::new(),
        };

        let thread_count =
            std::thread::available_parallelism().unwrap_or(NonZeroUsize::new(1).unwrap());
        reader.set_thread_count(thread_count.get() as u32);

        reader
    }

    /// Sets the thread count to use when multi-threading is supported by the de-compression
    /// (currently only LZMA2 if encoded with MT support). LZMA2 decodes with one thread under
    /// a memory limit.
    ///
    /// Defaults to `std::thread::available_parallelism()` if not set manually.
    pub fn set_thread_count(&mut self, thread_count: u32) {
        self.thread_count = thread_count.clamp(1, 256);
    }

    /// Returns the index of the last entry named `name`. The first call sorts the entry
    /// indices by name. A failed allocation returns an error.
    fn find_file(&self, name: &str) -> Result<usize, Error> {
        let files = &self.archive.files;
        let index = match self.index.get() {
            Some(index) => index,
            None => {
                // The entries with their names and block indices and the name index fit the
                // memory limit together.
                let entry_bytes =
                    size_of::<ArchiveEntry>() + size_of::<Option<usize>>() + size_of::<usize>();
                let bytes = files.iter().map(|file| file.name.capacity()).fold(
                    files.len().saturating_mul(entry_bytes),
                    usize::saturating_add,
                );
                if bytes > self.memory_limit_kb.saturating_mul(1024) {
                    return Err(Error::MaxMemLimited {
                        max_kb: self.memory_limit_kb,
                        actaul_kb: bytes.div_ceil(1024),
                    });
                }
                let mut index = Vec::new();
                index
                    .try_reserve_exact(files.len())
                    .map_err(|_| Error::other("cannot allocate the name index"))?;
                index.extend(0..files.len());
                // The unstable sort allocates nothing. The index breaks ties in names.
                index.sort_unstable_by(|&a, &b| files[a].name.cmp(&files[b].name).then(a.cmp(&b)));
                self.index.get_or_init(|| index)
            }
        };
        let end = index.partition_point(|&i| files[i].name.as_str() <= name);
        match end.checked_sub(1).map(|last| index[last]) {
            Some(file_index) if files[file_index].name == name => Ok(file_index),
            _ => Err(Error::FileNotFound),
        }
    }

    /// Returns a reference to the underlying [`Archive`] structure.
    ///
    /// This provides access to the archive metadata including files, blocks,
    /// and compression information.
    #[inline]
    pub fn archive(&self) -> &Archive {
        &self.archive
    }

    /// Takes a closure to decode each files in the archive.
    ///
    /// Returning `false` skips the remaining entries of the current block.
    ///
    /// Attention about solid archive:
    /// When decoding a solid archive, the data to be decompressed depends on the data in front of it,
    /// you cannot simply skip the previous data and only decompress the data in the back.
    /// The reader decodes and verifies the data a closure leaves unread before it continues with
    /// the next entry.
    pub fn for_each_entries<F: FnMut(&ArchiveEntry, &mut dyn Read) -> Result<bool, Error>>(
        &mut self,
        mut each: F,
    ) -> Result<(), Error> {
        self.for_each_entries_with_decision(|entry, reader| {
            Ok(if each(entry, reader)? {
                EntryDecision::Continue
            } else {
                EntryDecision::SkipBlock
            })
        })
    }

    /// Takes a closure to decode entries while allowing the caller to abandon
    /// one compression block without stopping iteration over later independent
    /// blocks.
    ///
    /// Returning [`EntryDecision::Continue`] drains any data the callback did
    /// not read and performs integrity checks. [`EntryDecision::SkipBlock`]
    /// skips the remaining entries in the same block, and
    /// [`EntryDecision::Stop`] ends iteration. These latter decisions do not
    /// drain or validate unread data. Errors from the callback or from
    /// decoding, draining, or validation end iteration.
    pub fn for_each_entries_with_decision<
        F: FnMut(&ArchiveEntry, &mut dyn Read) -> Result<EntryDecision, Error>,
    >(
        &mut self,
        each: F,
    ) -> Result<(), Error> {
        self.for_each_entries_with_decision_impl(each, false)
    }

    /// Like [`Self::for_each_entries_with_decision`], but exposes decoded
    /// output beyond the declared size of the final streamed entry in each
    /// block when the codec can identify the end of its stream. This is useful
    /// for scanners that need to inspect output from a malformed archive whose
    /// declared size is too small.
    ///
    /// Earlier entries in a solid block remain bounded by their declared
    /// sizes because those sizes define the boundaries between files. The
    /// callback is responsible for limiting any surplus output it reads.
    /// After it returns, unread data is drained only through the declared size;
    /// at most one additional decoded byte is probed to detect surplus. A size
    /// mismatch is reported if surplus output is found.
    pub fn for_each_entries_with_decision_allowing_surplus<
        F: FnMut(&ArchiveEntry, &mut dyn Read) -> Result<EntryDecision, Error>,
    >(
        &mut self,
        each: F,
    ) -> Result<(), Error> {
        self.for_each_entries_with_decision_impl(each, true)
    }

    fn for_each_entries_with_decision_impl<
        F: FnMut(&ArchiveEntry, &mut dyn Read) -> Result<EntryDecision, Error>,
    >(
        &mut self,
        mut each: F,
        allow_surplus: bool,
    ) -> Result<(), Error> {
        let block_count = self.archive.blocks.len();
        for block_index in 0..block_count {
            let forder_dec = BlockDecoder::new_with_memory_limit(
                self.thread_count,
                self.memory_limit_kb,
                block_index,
                &self.archive,
                &self.password,
                &mut self.source,
            );
            if forder_dec.for_each_entries_with_decision(&mut each, allow_surplus)?
                == EntryDecision::Stop
            {
                return Ok(());
            }
        }
        // Streamless entries without an owning block are visited separately.
        if self.archive.files.len() != self.archive.stream_map.file_block_index.len() {
            return Err(Error::other("invalid file block mapping"));
        }
        for file in self
            .archive
            .files
            .iter()
            .zip(&self.archive.stream_map.file_block_index)
            .filter_map(|(file, block)| block.is_none().then_some(file))
        {
            if each(file, &mut ([] as [u8; 0]).as_slice())? == EntryDecision::Stop {
                return Ok(());
            }
        }
        Ok(())
    }

    /// Returns the data of a file with the given path inside the archive.
    ///
    /// # Notice
    /// This function is very inefficient when used with solid archives, since
    /// it needs to decode all data before the actual file.
    pub fn read_file(&mut self, name: &str) -> Result<Vec<u8>, Error> {
        let file_index = self.find_file(name)?;
        let file = &self.archive.files[file_index];

        if !file.has_stream {
            return Ok(Vec::new());
        }

        let block_index = self.archive.stream_map.file_block_index[file_index]
            .ok_or_else(|| Error::other("File has no associated block"))?;

        match self.archive.is_solid {
            true => {
                let mut result = None;
                let target_file_ptr = file as *const _;

                BlockDecoder::new_with_memory_limit(
                    self.thread_count,
                    self.memory_limit_kb,
                    block_index,
                    &self.archive,
                    &self.password,
                    &mut self.source,
                )
                .for_each_entries(&mut |archive_entry, reader| {
                    if !std::ptr::eq(archive_entry, target_file_ptr) {
                        // The entries before the target are read through to verify their
                        // CRC. Their data is discarded.
                        io::copy(reader, &mut io::sink())?;
                        return Ok(true);
                    }
                    let mut data = Vec::with_capacity(
                        archive_entry.size.min(MAX_PREALLOC_BYTES as u64) as usize,
                    );
                    reader.read_to_end(&mut data)?;
                    result = Some(data);
                    Ok(false)
                })?;

                result.ok_or(Error::FileNotFound)
            }
            false => {
                let pack_index = self.archive.stream_map.block_first_pack_stream_index[block_index];
                let pack_offset = self.archive.stream_map.pack_stream_offsets[pack_index];
                let block_offset = SIGNATURE_HEADER_SIZE
                    .checked_add(self.archive.pack_pos)
                    .and_then(|v| v.checked_add(pack_offset))
                    .ok_or_else(|| Error::other("block offset out of range"))?;

                self.source.seek(SeekFrom::Start(block_offset))?;

                let mut block_reader = Self::build_decode_stack(
                    &mut self.source,
                    DecodeRequest {
                        archive: &self.archive,
                        block_index,
                        password: &self.password,
                        thread_count: self.thread_count,
                        memory_limit_kb: self.memory_limit_kb,
                    },
                )?;

                let mut data =
                    Vec::with_capacity(file.size.min(MAX_PREALLOC_BYTES as u64) as usize);
                // The entry is the only entry with data in its block. Reading it to the end of
                // the block verifies the block CRC and rejects surplus output.
                let policy = Cell::new(DeclaredSizePolicy::RejectSurplus);
                let mut decoder = entry_reader(&mut block_reader, file, &policy);

                decoder.read_to_end(&mut data)?;

                Ok(data)
            }
        }
    }

    /// Get the compression method(s) used for a specific file in the archive.
    pub fn file_compression_methods(
        &self,
        file_name: &str,
        methods: &mut Vec<EncoderMethod>,
    ) -> Result<(), Error> {
        let file_index = self.find_file(file_name)?;
        let file = &self.archive.files[file_index];

        if !file.has_stream {
            return Ok(());
        }

        let block_index = self.archive.stream_map.file_block_index[file_index]
            .ok_or_else(|| Error::other("File has no associated block"))?;

        let block = self
            .archive
            .blocks
            .get(block_index)
            .ok_or_else(|| Error::other("Block not found"))?;

        block
            .coders
            .iter()
            .filter_map(|coder| EncoderMethod::by_id(coder.encoder_method_id()))
            .for_each(|method| {
                methods.push(method);
            });

        Ok(())
    }

    /// Returns the underlying reader
    pub fn into_inner(self) -> R {
        self.source
    }
}

#[cfg(test)]
mod bcj2_completion_tests;
#[cfg(test)]
mod streaming_hardening_tests;
#[cfg(test)]
mod tests;
