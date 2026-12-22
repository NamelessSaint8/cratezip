use super::*;

/// The bounds for parsing a header buffer.
///
/// A count from the header (of entries, pack streams, coders, sub-streams, name bytes, ...)
/// never exceeds the length of the header buffer. Rejecting anything larger stops a small
/// archive from declaring a huge count.
///
/// One header byte can still describe a parsed structure of many bytes. Eight entries without
/// a stream take one byte, and each allocates an [`ArchiveEntry`]. The header buffer and the
/// structures parsed from it are therefore charged against the memory limit together.
pub(super) struct HeaderLimits {
    /// The length of the header buffer.
    pub(super) len: usize,
    /// The most entries the files info may declare.
    pub(super) max_entries: usize,
    pub(super) memory_limit_kb: usize,
    /// The bytes the header buffers and the parsed header may hold.
    max_bytes: usize,
    /// The bytes the header buffers and the parsed header hold.
    used_bytes: usize,
}

impl HeaderLimits {
    pub(super) fn new(memory_limit_kb: usize, max_entries: usize) -> Self {
        Self {
            len: 0,
            max_entries,
            memory_limit_kb,
            max_bytes: memory_limit_kb.saturating_mul(1024),
            used_bytes: 0,
        }
    }

    /// Validates a count or size from the header against the length of the header buffer.
    ///
    /// The `error` message is static. Memory can be exhausted when the count is rejected, and
    /// an error must not allocate.
    pub(super) fn count(&self, value: u64, error: &'static str) -> Result<usize, Error> {
        if value > self.len as u64 {
            return Err(Error::other(error));
        }
        Ok(value as usize)
    }

    /// Validates a count of blocks, pack streams or sub-streams against the entry limit. A
    /// valid archive has at most `per_entry` of them for each entry. The streams of an encoded
    /// header belong to no entry, and one entry is always allowed.
    pub(super) fn check_streams(&self, count: usize, per_entry: usize) -> Result<(), Error> {
        if count > self.max_entries.max(1).saturating_mul(per_entry) {
            return Err(Error::EntryLimitExceeded {
                max: self.max_entries,
                actual: count,
            });
        }
        Ok(())
    }

    /// Returns the largest header size the entry limit allows.
    fn max_header_size(&self) -> usize {
        self.max_entries
            .max(1)
            .saturating_mul(MAX_HEADER_BYTES_PER_ENTRY)
            .saturating_add(MAX_HEADER_BYTES_BASE)
    }

    /// Returns the memory limit in KiB for the decoders of an encoded header. Under an entry
    /// limit a dictionary needs no more than the largest header.
    pub(super) fn header_decoder_limit_kb(&self) -> usize {
        if self.max_entries == usize::MAX {
            return self.memory_limit_kb;
        }
        let max_kb = self.max_header_size().max(MIN_HEADER_DECODER_BYTES) / 1024;
        self.memory_limit_kb.min(max_kb)
    }

    /// Validates the size of a header against the entry limit.
    pub(super) fn check_header_size(&self, size: usize) -> Result<(), Error> {
        if size > self.max_header_size() {
            return Err(Error::other("header is larger than the entry limit allows"));
        }
        Ok(())
    }

    /// Charges `bytes` against the memory limit.
    pub(super) fn charge(&mut self, bytes: usize) -> Result<(), Error> {
        match self.used_bytes.checked_add(bytes) {
            Some(used) if used <= self.max_bytes => {
                self.used_bytes = used;
                Ok(())
            }
            used => Err(Error::MaxMemLimited {
                max_kb: self.memory_limit_kb,
                actaul_kb: used.unwrap_or(usize::MAX).div_ceil(1024),
            }),
        }
    }

    /// Charges `count` values of `T` against the memory limit.
    fn charge_items<T>(&mut self, count: usize) -> Result<(), Error> {
        self.charge(count.saturating_mul(size_of::<T>()))
    }

    /// Returns `bytes` that were charged and are freed.
    pub(super) fn release(&mut self, bytes: usize) {
        self.used_bytes = self.used_bytes.saturating_sub(bytes);
    }

    /// Sets the charged bytes to `bytes`, after everything else charged was freed.
    pub(super) fn reset(&mut self, bytes: usize) {
        self.used_bytes = bytes;
    }

    /// Allocates an empty vector with room for `capacity` entries and charges it.
    pub(super) fn with_capacity<T>(&mut self, capacity: usize) -> Result<Vec<T>, Error> {
        self.charge_items::<T>(capacity)?;
        try_with_capacity(capacity)
    }

    /// Allocates `len` copies of `value` and charges them.
    pub(super) fn vec<T: Clone>(&mut self, len: usize, value: T) -> Result<Vec<T>, Error> {
        self.charge_items::<T>(len)?;
        try_vec(len, value)
    }

    /// Allocates a bit set of `bit_count` bits and charges it.
    pub(super) fn bit_set(&mut self, bit_count: usize) -> Result<BitSet, Error> {
        self.charge_items::<usize>(bit_count.div_ceil(usize::BITS as usize))?;
        try_bit_set(bit_count)
    }
}

/// Allocates an empty vector with room for `capacity` entries for a count from the archive
/// header. Returns an error when the entries exceed the address space or the allocator fails.
///
/// The allocation errors of the reader carry static messages. Memory can be exhausted when
/// they occur, and an error must not allocate.
fn try_with_capacity<T>(capacity: usize) -> Result<Vec<T>, Error> {
    let mut vec = Vec::new();
    vec.try_reserve_exact(capacity)
        .map_err(|_| Error::other("cannot allocate header entries"))?;
    Ok(vec)
}

/// Allocates `len` copies of `value` for a count from the archive header. Returns an error
/// when the entries exceed the address space or the allocator fails.
pub(super) fn try_vec<T: Clone>(len: usize, value: T) -> Result<Vec<T>, Error> {
    let mut vec = try_with_capacity(len)?;
    vec.resize(len, value);
    Ok(vec)
}

pub(super) fn read_variable_u64<R: Read>(reader: &mut R) -> io::Result<u64> {
    let first = reader.read_u8()? as u64;
    let mut mask = 0x80_u64;
    let mut value = 0;
    for i in 0..8 {
        if (first & mask) == 0 {
            return Ok(value | ((first & (mask - 1)) << (8 * i)));
        }
        let b = reader.read_u8()? as u64;
        value |= b << (8 * i);
        mask >>= 1;
    }
    Ok(value)
}

/// Allocates a bit set of `bit_count` bits for a count from the archive header. Returns an
/// error when the bits exceed the address space or the allocator fails.
fn try_bit_set(bit_count: usize) -> Result<BitSet, Error> {
    BitSet::try_with_capacity(bit_count).map_err(|_| Error::other("cannot allocate a bit set"))
}

pub(super) fn read_all_or_bits<R: Read>(
    header: &mut R,
    size: usize,
    limits: &mut HeaderLimits,
) -> Result<BitSet, Error> {
    let all = header.read_u8()?;
    if all != 0 {
        let mut bits = limits.bit_set(size)?;
        for i in 0..size {
            bits.insert(i);
        }
        Ok(bits)
    } else {
        read_bits(header, size, limits)
    }
}

pub(super) fn read_bits<R: Read>(
    header: &mut R,
    size: usize,
    limits: &mut HeaderLimits,
) -> Result<BitSet, Error> {
    let mut bits = limits.bit_set(size)?;
    let mut mask = 0u32;
    let mut cache = 0u32;
    for i in 0..size {
        if mask == 0 {
            mask = 0x80;
            cache = header.read_u8()? as u32;
        }
        if (cache & mask) != 0 {
            bits.insert(i);
        }
        mask >>= 1;
    }
    Ok(bits)
}

/// Reads the names of the entries. The names and the buffer for the name being read are
/// charged against the memory limit. The buffer is released when the reader is dropped.
pub(super) struct NamesReader<'a, R: Read> {
    max_bytes: usize,
    read_bytes: usize,
    cache: Vec<u16>,
    reader: &'a mut R,
    limits: &'a mut HeaderLimits,
}

impl<'a, R: Read> NamesReader<'a, R> {
    pub(super) fn new(reader: &'a mut R, max_bytes: usize, limits: &'a mut HeaderLimits) -> Self {
        Self {
            max_bytes,
            reader,
            read_bytes: 0,
            cache: Vec::new(),
            limits,
        }
    }
}

impl<R: Read> Drop for NamesReader<'_, R> {
    fn drop(&mut self) {
        self.limits
            .release(self.cache.capacity().saturating_mul(size_of::<u16>()));
    }
}

impl<R: Read> Iterator for NamesReader<'_, R> {
    type Item = Result<String, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.max_bytes <= self.read_bytes {
            return None;
        }
        self.cache.clear();
        let mut buf = [0; 2];
        while self.read_bytes < self.max_bytes {
            let r = self.reader.read_exact(&mut buf);
            self.read_bytes += 2;
            if let Err(e) = r {
                return Some(Err(e.into()));
            }
            let u = u16::from_le_bytes(buf);
            if u == 0 {
                break;
            }
            // A name can be as long as the header. Grow the buffer with fallible allocation.
            if self.cache.len() == self.cache.capacity() {
                let additional = self.cache.len().max(16);
                if let Err(error) = self.limits.charge_items::<u16>(additional) {
                    return Some(Err(error));
                }
                if self.cache.try_reserve_exact(additional).is_err() {
                    self.limits
                        .release(additional.saturating_mul(size_of::<u16>()));
                    return Some(Err(Error::other("cannot allocate an entry name")));
                }
            }
            self.cache.push(u);
        }

        Some(utf16_to_string(&self.cache, self.limits))
    }
}

/// Decodes a UTF-16 name. The name is charged and allocated with fallible allocation at its
/// exact length.
fn utf16_to_string(units: &[u16], limits: &mut HeaderLimits) -> Result<String, Error> {
    let mut len = 0;
    for c in char::decode_utf16(units.iter().copied()) {
        len += c
            .map_err(|_| Error::other("entry name is invalid UTF-16"))?
            .len_utf8();
    }
    limits.charge(len)?;
    let mut name = String::new();
    name.try_reserve_exact(len)
        .map_err(|_| Error::other("cannot allocate an entry name"))?;
    name.extend(char::decode_utf16(units.iter().copied()).flatten());
    Ok(name)
}
