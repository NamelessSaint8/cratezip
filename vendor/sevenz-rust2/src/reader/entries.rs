use super::*;

/// Decoder for a specific block within a 7z archive.
///
/// Provides access to entries within a single compression block and allows
/// decoding files from that block.
pub struct BlockDecoder<'a, R: Read + Seek> {
    pub(super) request: DecodeRequest<'a>,
    source: &'a mut R,
}

impl<'a, R: Read + Seek> BlockDecoder<'a, R> {
    /// Creates a new [`BlockDecoder`] for decoding a specific block in the archive.
    ///
    /// # Arguments
    /// * `thread_count` - Number of threads to use for multi-threaded decompression (if supported
    ///   by the codec)
    /// * `block_index` - Index of the block to decode within the archive
    /// * `archive` - Reference to the archive containing the block
    /// * `password` - Password for encrypted blocks
    /// * `source` - Mutable reference to the reader providing archive data
    pub fn new(
        thread_count: u32,
        block_index: usize,
        archive: &'a Archive,
        password: &'a Password,
        source: &'a mut R,
    ) -> Self {
        Self::new_with_memory_limit(
            thread_count,
            archive.memory_limit_kb,
            block_index,
            archive,
            password,
            source,
        )
    }

    /// Creates a block decoder with a dictionary/model memory limit in KiB.
    ///
    /// The limit applies separately to each decoder dictionary/model. It does
    /// not bound total process memory or the amount of extracted output.
    pub fn new_with_memory_limit(
        thread_count: u32,
        memory_limit_kb: usize,
        block_index: usize,
        archive: &'a Archive,
        password: &'a Password,
        source: &'a mut R,
    ) -> Self {
        Self {
            request: DecodeRequest {
                archive,
                block_index,
                password,
                thread_count,
                memory_limit_kb,
            },
            source,
        }
    }

    /// Sets the thread count to use when multi-threading is supported by the de-compression
    /// (currently only LZMA2 if encoded with MT support). LZMA2 decodes with one thread under
    /// a memory limit.
    pub fn set_thread_count(&mut self, thread_count: u32) {
        self.request.thread_count = thread_count.clamp(1, 256);
    }

    /// Returns a slice of archive entries contained in this block.
    ///
    /// The entries are returned in the order they appear in the block.
    ///
    /// An empty entry between two entries with data is part of the block.
    pub fn entries(&self) -> &[ArchiveEntry] {
        let start =
            self.request.archive.stream_map.block_first_file_index[self.request.block_index];
        let end = self.request.archive.stream_map.block_end_file_index[self.request.block_index];
        &self.request.archive.files[start..end]
    }

    /// Returns the number of entries contained in this block.
    pub fn entry_count(&self) -> usize {
        self.entries().len()
    }

    /// Takes a closure to decode each files in this block.
    ///
    /// When decoding files in a block, the data to be decompressed depends on the data in front of
    /// it, you cannot simply skip the previous data and only decompress the data in the back.
    /// The decoder decodes and verifies the data a closure leaves unread before it continues with
    /// the next entry. Returning `false` skips the remaining entries of the block.
    ///
    /// Non-solid archives use one block per file and allow more effective decoding of single files.
    pub fn for_each_entries<F: FnMut(&ArchiveEntry, &mut dyn Read) -> Result<bool, Error>>(
        self,
        each: &mut F,
    ) -> Result<bool, Error> {
        let decision = self.for_each_entries_with_decision(
            &mut |entry, reader| {
                Ok(if each(entry, reader)? {
                    EntryDecision::Continue
                } else {
                    EntryDecision::SkipBlock
                })
            },
            false,
        )?;
        Ok(decision == EntryDecision::Continue)
    }

    pub(super) fn for_each_entries_with_decision<
        F: FnMut(&ArchiveEntry, &mut dyn Read) -> Result<EntryDecision, Error>,
    >(
        self,
        each: &mut F,
        allow_surplus: bool,
    ) -> Result<EntryDecision, Error> {
        let Self { request, source } = self;
        let DecodeRequest {
            archive,
            block_index,
            password,
            ..
        } = request;
        if archive.blocks[block_index].num_unpack_sub_streams == 0 {
            return Ok(EntryDecision::Continue);
        }
        let block_reader = ArchiveReader::build_decode_stack(source, request)?;
        let mut block_reader = CountingReader::new(block_reader);
        let start = archive.stream_map.block_first_file_index[block_index];
        let end = archive.stream_map.block_end_file_index[block_index];
        let last_stream_index = (start..end).rev().find(|&i| archive.files[i].has_stream);
        let declared_block_size = archive.blocks[block_index].get_unpack_size();

        for (file_index, file) in archive.files.iter().enumerate().take(end).skip(start) {
            let decision = if file.has_stream {
                let is_last = Some(file_index) == last_stream_index;
                let policy = match (is_last, allow_surplus) {
                    (false, _) => DeclaredSizePolicy::Bounded,
                    (true, false) => DeclaredSizePolicy::RejectSurplus,
                    (true, true) => DeclaredSizePolicy::ExposeSurplus,
                };
                visit_streamed_entry(
                    &mut block_reader,
                    file,
                    EntryValidation {
                        policy,
                        encrypted: !password.is_empty(),
                    },
                    each,
                )?
            } else {
                each(file, &mut ([] as [u8; 0]).as_slice())?
            };
            if decision != EntryDecision::Continue {
                return Ok(decision);
            }
        }
        if block_reader.count != declared_block_size {
            return Err(Error::other(
                "decoded block size does not match its declared size",
            ));
        }
        Ok(EntryDecision::Continue)
    }
}

struct EntryValidation {
    policy: DeclaredSizePolicy,
    encrypted: bool,
}

fn visit_streamed_entry(
    input: &mut dyn Read,
    file: &ArchiveEntry,
    validation: EntryValidation,
    each: &mut impl FnMut(&ArchiveEntry, &mut dyn Read) -> Result<EntryDecision, Error>,
) -> Result<EntryDecision, Error> {
    let EntryValidation {
        policy: size_policy,
        encrypted,
    } = validation;
    let policy = Cell::new(size_policy);
    let mut decoder = entry_reader(input, file, &policy);
    let decision =
        each(file, &mut *decoder).map_err(|error| error.maybe_bad_password(encrypted))?;
    if decision != EntryDecision::Continue {
        return Ok(decision);
    }
    if matches!(size_policy, DeclaredSizePolicy::ExposeSurplus) {
        // A callback controls how much surplus it inspects. The integrity drain must
        // never decode all surplus from a potentially hostile stream.
        policy.set(DeclaredSizePolicy::RejectSurplus);
    }
    // Drain unread data for solid stream state, byte accounting and CRC validation.
    io::copy(&mut decoder, &mut io::sink())
        .map_err(|error| Error::bad_password(error, encrypted))?;
    Ok(EntryDecision::Continue)
}
