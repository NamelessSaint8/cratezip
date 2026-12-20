use super::*;

impl Archive {
    /// Open 7z file under specified `path`.
    #[inline]
    pub fn open(path: impl AsRef<std::path::Path>) -> Result<Archive, Error> {
        Self::open_with_password(path, &Password::empty())
    }

    /// Open an encrypted 7z file under specified `path` with `password`.
    ///
    /// # Parameters
    /// - `reader`   - the path to the 7z file
    /// - `password` - archive password encoded in utf16 little endian
    #[inline]
    pub fn open_with_password(
        path: impl AsRef<std::path::Path>,
        password: &Password,
    ) -> Result<Archive, Error> {
        let mut file = File::open(path)?;
        Self::read(&mut file, password)
    }

    /// Read 7z file archive info use the specified `reader`.
    ///
    /// # Parameters
    /// - `reader`   - the reader of the 7z filr archive
    /// - `password` - archive password encoded in utf16 little endian
    ///
    /// # Example
    ///
    /// ```no_run
    /// use std::{
    ///     fs::File,
    ///     io::{Read, Seek},
    /// };
    ///
    /// use sevenz_rust2::*;
    ///
    /// let mut reader = File::open("example.7z").unwrap();
    ///
    /// let password = Password::from("the password");
    /// let archive = Archive::read(&mut reader, &password).unwrap();
    ///
    /// for entry in &archive.files {
    ///     println!("{}", entry.name());
    /// }
    /// ```
    pub fn read<R: Read + Seek>(reader: &mut R, password: &Password) -> Result<Archive, Error> {
        Self::read_with_memory_limit(reader, password, MAX_MEM_LIMIT_KB)
    }

    /// Reads archive metadata with a memory limit in KiB.
    ///
    /// The limit applies separately to the header with its parsed metadata
    /// and to each decoder dictionary/model. It is not a bound on total process memory.
    pub fn read_with_memory_limit<R: Read + Seek>(
        reader: &mut R,
        password: &Password,
        memory_limit_kb: usize,
    ) -> Result<Archive, Error> {
        Self::read_with_limits(reader, password, memory_limit_kb, usize::MAX)
    }

    /// Reads archive metadata with a memory limit in KiB and a limit on the number of
    /// entries. The entry limit is checked before the entries are allocated.
    pub(crate) fn read_with_limits<R: Read + Seek>(
        reader: &mut R,
        password: &Password,
        memory_limit_kb: usize,
        max_entries: usize,
    ) -> Result<Archive, Error> {
        let limits = HeaderLimits::new(memory_limit_kb, max_entries);
        let reader_len = reader.seek(SeekFrom::End(0))?;
        reader.seek(SeekFrom::Start(0))?;

        let mut signature = [0; 6];
        reader.read_exact(&mut signature)?;
        if signature != SEVEN_Z_SIGNATURE {
            return Err(Error::BadSignature(signature));
        }
        let mut versions = [0; 2];
        reader.read_exact(&mut versions)?;
        let version_major = versions[0];
        let version_minor = versions[1];
        if version_major != 0 {
            return Err(Error::UnsupportedVersion {
                major: version_major,
                minor: version_minor,
            });
        }

        let start_header_crc = reader.read_u32()?;

        let header_valid = if start_header_crc == 0 {
            let current_position = reader.stream_position()?;
            let mut buf = [0; 20];
            reader.read_exact(&mut buf)?;
            reader.seek(SeekFrom::Start(current_position))?;
            buf.iter().any(|a| *a != 0)
        } else {
            true
        };
        if header_valid {
            let start_header = Self::read_start_header(reader, start_header_crc)?;
            Self::init_archive(reader, start_header, password, true, limits)
        } else {
            Self::try_to_locate_end_header(reader, reader_len, password, limits)
        }
    }

    fn read_start_header<R: Read>(
        reader: &mut R,
        start_header_crc: u32,
    ) -> Result<StartHeader, Error> {
        let mut buf = [0; 20];
        reader.read_exact(&mut buf)?;
        let crc32 = crc32fast::hash(&buf);
        if crc32 != start_header_crc {
            return Err(Error::ChecksumVerificationFailed);
        }
        let mut buf_read = buf.as_slice();
        let offset = buf_read.read_u64()?;

        let size = buf_read.read_u64()?;
        let crc = buf_read.read_u32()?;
        Ok(StartHeader {
            next_header_offset: offset,
            next_header_size: size,
            next_header_crc: crc as u64,
        })
    }

    fn read_header<R: Read + Seek>(
        header: &mut R,
        archive: &mut Archive,
        limits: &mut HeaderLimits,
    ) -> Result<(), Error> {
        let mut nid = header.read_u8()?;
        if nid == K_ARCHIVE_PROPERTIES {
            Self::read_archive_properties(header, limits)?;
            nid = header.read_u8()?;
        }

        if nid == K_ADDITIONAL_STREAMS_INFO {
            return Err(Error::other("Additional streams unsupported"));
        }
        if nid == K_MAIN_STREAMS_INFO {
            Self::read_streams_info(header, archive, limits)?;
            nid = header.read_u8()?;
        }
        if nid == K_FILES_INFO {
            Self::read_files_info(header, archive, limits)?;
            nid = header.read_u8()?;
        } else if !archive.blocks.is_empty() {
            // The stream map is built from the files info. Without it, blocks cannot be
            // mapped to entries.
            return Err(Error::other("Header has streams but no files info"));
        }
        if nid != K_END {
            return Err(Error::BadTerminatedHeader(nid));
        }

        Ok(())
    }

    fn read_archive_properties<R: Read + Seek>(
        header: &mut R,
        limits: &HeaderLimits,
    ) -> Result<(), Error> {
        let mut nid = header.read_u8()?;
        while nid != K_END {
            // Bound the skip length against the buffer: an unbounded value cast to `i64`
            // could go negative and seek backwards, re-reading the same bytes forever.
            let property_size = limits.count(
                read_variable_u64(header)?,
                "propertySize exceeds the available input",
            )?;
            header.seek(SeekFrom::Current(property_size as i64))?;
            nid = header.read_u8()?;
        }
        Ok(())
    }

    /// Locates the end header of an archive whose start header is zero. A writer leaves the
    /// start header zero when it stops after the end header and before it fills in the start
    /// header. The end header ends the file with `K_END`. It starts with `K_ENCODED_HEADER,
    /// K_PACK_INFO` or `K_HEADER, K_MAIN_STREAMS_INFO` within the last `END_HEADER_SEARCH_LIMIT`
    /// bytes. The last match is the only candidate. This bounds the work to one header parse.
    fn try_to_locate_end_header<R: Read + Seek>(
        reader: &mut R,
        reader_len: u64,
        password: &Password,
        limits: HeaderLimits,
    ) -> Result<Self, Error> {
        let not_found = || Error::other("Start header corrupt and unable to guess end header");

        let data_len = reader_len
            .checked_sub(SIGNATURE_HEADER_SIZE)
            .ok_or_else(not_found)?;
        let window_len = data_len.min(END_HEADER_SEARCH_LIMIT);
        let mut window = [0u8; END_HEADER_SEARCH_LIMIT as usize];
        let window = &mut window[..window_len as usize];
        reader.seek(SeekFrom::Start(reader_len - window_len))?;
        reader.read_exact(window)?;

        if window.last() != Some(&K_END) {
            return Err(not_found());
        }
        let start = window
            .windows(2)
            .rposition(|pair| {
                matches!(
                    (pair[0], pair[1]),
                    (K_ENCODED_HEADER, K_PACK_INFO) | (K_HEADER, K_MAIN_STREAMS_INFO)
                )
            })
            .ok_or_else(not_found)?;

        let next_header_size = window_len - start as u64;
        let start_header = StartHeader {
            next_header_offset: data_len - next_header_size,
            next_header_size,
            next_header_crc: 0,
        };
        Self::init_archive(reader, start_header, password, false, limits)
    }

    fn init_archive<R: Read + Seek>(
        reader: &mut R,
        start_header: StartHeader,
        password: &Password,
        verify_crc: bool,
        mut limits: HeaderLimits,
    ) -> Result<Self, Error> {
        let mut buf = read_next_header(reader, start_header, verify_crc, &mut limits)?;
        let mut archive = Archive {
            memory_limit_kb: limits.memory_limit_kb,
            ..Archive::default()
        };
        // 7-Zip writes no header for an archive without entries.
        if buf.is_empty() {
            return Ok(archive);
        }
        if buf[0] == K_ENCODED_HEADER {
            buf = Self::decode_header(reader, buf, password, &mut limits)?;
        }
        let mut header = buf.as_slice();
        let nid = header.read_u8()?;
        limits.len = header.len();
        if nid != K_HEADER {
            return Err(Error::other("Broken or unsupported archive: no Header"));
        }
        Self::read_header(&mut io::Cursor::new(header), &mut archive, &mut limits)?;

        archive.is_solid = archive
            .blocks
            .iter()
            .any(|block| block.num_unpack_sub_streams > 1);

        Ok(archive)
    }

    fn decode_header<R: Read + Seek>(
        reader: &mut R,
        encoded: Vec<u8>,
        password: &Password,
        limits: &mut HeaderLimits,
    ) -> Result<Vec<u8>, Error> {
        limits.len = encoded.len();
        let mut archive = Archive {
            memory_limit_kb: limits.memory_limit_kb,
            ..Archive::default()
        };
        let (mut decoder, size) =
            Self::read_encoded_header(&mut &encoded[1..], reader, &mut archive, password, limits)?;
        let encoded_size = encoded.len();
        drop(encoded);
        limits.release(encoded_size);
        let size = usize::try_from(size).unwrap_or(usize::MAX);
        limits.check_header_size(size)?;
        limits.charge(size)?;
        let mut decoded = Vec::new();
        read_decoded_header(&mut decoder, size, &mut decoded)
            .map_err(|error| Error::bad_password(error, !password.is_empty()))?;
        if decoded.len() != size {
            return Err(Error::bad_password(
                io::Error::from(io::ErrorKind::UnexpectedEof),
                !password.is_empty(),
            ));
        }
        // The decoded header replaces the encoded header's streams metadata.
        drop(decoder);
        drop(archive);
        limits.reset(decoded.len());
        Ok(decoded)
    }

    fn read_encoded_header<'r, R: Read, RI: 'r + Read + Seek>(
        header: &mut R,
        reader: &'r mut RI,
        archive: &mut Archive,
        password: &Password,
        limits: &mut HeaderLimits,
    ) -> Result<(Box<dyn Read + 'r>, u64), Error> {
        let memory_limit_kb = limits.header_decoder_limit_kb();
        Self::read_streams_info(header, archive, limits)?;
        let block = archive
            .blocks
            .first()
            .ok_or(Error::other("no blocks, can't read encoded header"))?;
        let first_pack_stream_index = 0;
        let block_offset = SIGNATURE_HEADER_SIZE
            .checked_add(archive.pack_pos)
            .ok_or_else(|| Error::other("pack position out of range"))?;
        if archive.pack_sizes.is_empty() {
            return Err(Error::other("no packed streams, can't read encoded header"));
        }

        reader.seek(SeekFrom::Start(block_offset))?;
        let coder_len = block.coders.len();
        let unpack_size = block.get_unpack_size();
        let pack_size = archive.pack_sizes[first_pack_stream_index];
        let input_reader = BoundedReader::new(reader, pack_size);
        let mut decoder: Box<dyn Read> = Box::new(input_reader);
        let memory = DecoderMemory::for_header(memory_limit_kb);
        for (position, (index, coder)) in block.ordered_coder_iter().enumerate() {
            if coder.num_in_streams != 1 || coder.num_out_streams != 1 {
                return Err(Error::other(
                    "Multi input/output stream coders are not yet supported",
                ));
            }
            let coder_unpack_size = block.get_unpack_size_at_index(index);
            let next = add_decoder(decoder, coder_unpack_size, coder, password, &memory, 1)?;
            decoder = bound_inner_coder(next, coder_unpack_size, position + 1 < coder_len);
        }
        // An encoded header stores its CRC in the block or in the SubStreamsInfo. A wrong password
        // can decrypt the header to bytes that decode without an error. The CRC then reports the
        // wrong password, and it also detects a damaged compressed header.
        let header_crc = if block.has_crc {
            Some(block.crc)
        } else {
            archive
                .sub_streams_info
                .as_ref()
                .filter(|info| block.num_unpack_sub_streams == 1 && info.has_crc.contains(0))
                .and_then(|info| info.crcs.first().copied())
        };
        if let Some(crc) = header_crc {
            decoder = Box::new(Crc32VerifyingReader::new(decoder, unpack_size, crc));
        }

        Ok((decoder, unpack_size))
    }

    fn read_streams_info<R: Read>(
        header: &mut R,
        archive: &mut Archive,
        limits: &mut HeaderLimits,
    ) -> Result<(), Error> {
        let mut nid = header.read_u8()?;
        if nid == K_PACK_INFO {
            Self::read_pack_info(header, archive, limits)?;
            nid = header.read_u8()?;
        }

        if nid == K_UNPACK_INFO {
            Self::read_unpack_info(header, archive, limits)?;
            nid = header.read_u8()?;
        } else {
            archive.blocks.clear();
        }
        if nid == K_SUB_STREAMS_INFO {
            Self::read_sub_streams_info(header, archive, limits)?;
            nid = header.read_u8()?;
        }
        if nid != K_END {
            return Err(Error::BadTerminatedStreamsInfo(nid));
        }

        Ok(())
    }
}

fn read_next_header(
    reader: &mut (impl Read + Seek),
    start_header: StartHeader,
    verify_crc: bool,
    limits: &mut HeaderLimits,
) -> Result<Vec<u8>, Error> {
    // Bound the declared next-header size against the actual file length before allocating.
    let reader_len = reader.seek(SeekFrom::End(0))?;
    if start_header.next_header_size > usize::MAX as u64
        || start_header.next_header_size > reader_len
    {
        return Err(Error::other("Cannot handle next_header_size"));
    }

    let next_header_size_int = start_header.next_header_size as usize;
    limits.check_header_size(next_header_size_int)?;
    limits.charge(next_header_size_int)?;

    // Bound the header position too: `next_header_offset` is an unbounded `u64`, so the
    // addition can overflow (a panic under overflow checks) and any value past the file
    // end is invalid anyway.
    let header_pos = SIGNATURE_HEADER_SIZE
        .checked_add(start_header.next_header_offset)
        .filter(|pos| *pos <= reader_len)
        .ok_or_else(|| Error::other("next header offset out of range"))?;
    reader.seek(SeekFrom::Start(header_pos))?;

    let mut buf = try_vec(next_header_size_int, 0)?;
    reader.read_exact(&mut buf)?;
    if verify_crc && crc32fast::hash(&buf) as u64 != start_header.next_header_crc {
        return Err(Error::NextHeaderCrcMismatch);
    }
    Ok(buf)
}

/// Reads a decoded header of `size` bytes into `buf`. The buffer grows with the data read and
/// holds at most `size` bytes. The declared size is untrusted, so the buffer never reserves it
/// up front.
fn read_decoded_header(reader: &mut impl Read, size: usize, buf: &mut Vec<u8>) -> io::Result<()> {
    while buf.len() < size {
        let additional = buf.len().max(64 << 10).min(size - buf.len());
        buf.try_reserve_exact(additional)
            .map_err(|_| io::Error::from(io::ErrorKind::OutOfMemory))?;
        let read = (&mut *reader).take(additional as u64).read_to_end(buf)?;
        if read < additional {
            break;
        }
    }
    Ok(())
}
