use super::*;

pub struct BoundedReader<R: Read> {
    inner: R,
    remain: u64,
}

impl<R: Read> BoundedReader<R> {
    pub fn new(inner: R, max_size: u64) -> Self {
        Self {
            inner,
            remain: max_size,
        }
    }
}

impl<R: Read> Read for BoundedReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.remain == 0 {
            return Ok(0);
        }
        let bound = usize::try_from(self.remain).map_or(buf.len(), |r| buf.len().min(r));
        let size = self.inner.read(&mut buf[..bound])?;
        self.remain -= size as u64;
        Ok(size)
    }
}

/// A special reader that shares it's inner reader with other instances and
/// needs to re-seek every read operation.
#[derive(Debug)]
pub(crate) struct SharedBoundedReader<'a, R> {
    inner: Rc<RefCell<&'a mut R>>,
    cur: u64,
    bounds: (u64, u64),
}

impl<'a, R> Clone for SharedBoundedReader<'a, R> {
    fn clone(&self) -> Self {
        Self {
            inner: Rc::clone(&self.inner),
            cur: self.cur,
            bounds: self.bounds,
        }
    }
}

impl<'a, R: Read + Seek> Seek for SharedBoundedReader<'a, R> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let new_pos = match pos {
            SeekFrom::Start(pos) => self.bounds.0 as i64 + pos as i64,
            SeekFrom::End(pos) => self.bounds.1 as i64 + pos,
            SeekFrom::Current(pos) => self.cur as i64 + pos,
        };
        if new_pos < 0 {
            return Err(io::Error::other("SeekBeforeStart"));
        }
        self.cur = new_pos as u64;
        self.inner.borrow_mut().seek(SeekFrom::Start(self.cur))
    }
}

impl<'a, R: Read + Seek> Read for SharedBoundedReader<'a, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cur >= self.bounds.1 {
            return Ok(0);
        }

        let mut inner = self.inner.borrow_mut();

        inner.seek(SeekFrom::Start(self.cur))?;

        let remain = self.bounds.1 - self.cur;
        let bound = usize::try_from(remain).map_or(buf.len(), |r| buf.len().min(r));
        let size = inner.read(&mut buf[..bound])?;
        self.cur += size as u64;
        Ok(size)
    }
}

impl<'a, R: Read + Seek> SharedBoundedReader<'a, R> {
    pub(super) fn new(inner: Rc<RefCell<&'a mut R>>, bounds: (u64, u64)) -> Self {
        Self {
            inner,
            cur: bounds.0,
            bounds,
        }
    }
}

pub(super) struct Crc32VerifyingReader<R> {
    inner: R,
    crc_digest: Hasher,
    expected_value: u64,
    remaining: u64,
    mismatch: bool,
}

impl<R: Read> Crc32VerifyingReader<R> {
    pub(super) fn new(inner: R, remaining: u64, expected_value: u64) -> Self {
        Self {
            inner,
            crc_digest: Hasher::new(),
            expected_value,
            remaining,
            mismatch: false,
        }
    }
}

impl<R: Read> Read for Crc32VerifyingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.mismatch {
            return Err(io::Error::other(Error::ChecksumVerificationFailed));
        }
        if self.remaining == 0 {
            return Ok(0);
        }
        let size = self.inner.read(buf)?;
        if size > 0 {
            self.remaining = self.remaining.saturating_sub(size as u64);
            self.crc_digest.update(&buf[..size]);
        }
        if self.remaining == 0 {
            let d = std::mem::replace(&mut self.crc_digest, Hasher::new()).finalize();
            if d as u64 != self.expected_value {
                self.mismatch = true;
                return Err(std::io::Error::other(Error::ChecksumVerificationFailed));
            }
        }
        Ok(size)
    }
}

/// Verify the CRC over an archive-declared prefix without using that declared
/// size as an output bound. A mismatch is reported only after the underlying
/// decoder reaches EOF so callers can consume and scan every byte first.
pub(super) struct Crc32VerifyingPassthroughReader<R> {
    inner: R,
    crc_digest: Hasher,
    expected_value: u64,
    remaining: u64,
    mismatch: bool,
}

impl<R: Read> Crc32VerifyingPassthroughReader<R> {
    pub(super) fn new(inner: R, remaining: u64, expected_value: u64) -> Self {
        Self {
            inner,
            crc_digest: Hasher::new(),
            expected_value,
            remaining,
            mismatch: false,
        }
    }
}

impl<R: Read> Read for Crc32VerifyingPassthroughReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let size = if self.remaining == 0 {
            self.inner.read(buf)?
        } else {
            let bound = buf
                .len()
                .min(usize::try_from(self.remaining).unwrap_or(usize::MAX));
            let size = self.inner.read(&mut buf[..bound])?;
            if size == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "decoded data shorter than declared CRC size",
                ));
            }
            self.remaining -= size as u64;
            self.crc_digest.update(&buf[..size]);
            if self.remaining == 0 {
                let digest = std::mem::replace(&mut self.crc_digest, Hasher::new()).finalize();
                self.mismatch = digest as u64 != self.expected_value;
            }
            size
        };

        if size == 0 && self.mismatch {
            return Err(io::Error::other(Error::ChecksumVerificationFailed));
        }
        Ok(size)
    }
}

#[derive(Clone, Copy)]
pub(super) enum DeclaredSizePolicy {
    /// Treat the declared size as the boundary between entries in a solid block.
    Bounded,
    /// Probe after the declared size and reject any surplus without exposing it.
    RejectSurplus,
    /// Expose surplus output, then report a size mismatch after decoder EOF.
    ExposeSurplus,
}

/// Read an entry according to its declared-size policy. An early end of the
/// decoder is always an error.
pub(super) struct DeclaredSizeReader<'a, R> {
    pub(super) inner: R,
    pub(super) remaining: u64,
    pub(super) policy: &'a Cell<DeclaredSizePolicy>,
    pub(super) surplus_seen: bool,
}

// The final streamed member verifies through decoder EOF; earlier members must leave
// the following member's bytes in the solid block untouched.
pub(super) fn entry_reader<'a>(
    input: &'a mut dyn Read,
    file: &ArchiveEntry,
    policy: &'a Cell<DeclaredSizePolicy>,
) -> Box<dyn Read + 'a> {
    let mut decoder: Box<dyn Read> = Box::new(DeclaredSizeReader {
        inner: input,
        remaining: file.size,
        policy,
        surplus_seen: false,
    });
    if file.has_crc {
        decoder = if matches!(policy.get(), DeclaredSizePolicy::Bounded) {
            Box::new(Crc32VerifyingReader::new(decoder, file.size, file.crc))
        } else {
            Box::new(Crc32VerifyingPassthroughReader::new(
                decoder, file.size, file.crc,
            ))
        };
    }
    decoder
}

impl<R: Read> Read for DeclaredSizeReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if self.remaining == 0 {
            match self.policy.get() {
                DeclaredSizePolicy::Bounded => return Ok(0),
                DeclaredSizePolicy::RejectSurplus => {
                    if self.surplus_seen {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "decoded data exceeds declared size",
                        ));
                    }
                    return match self.inner.read(&mut [0u8; 1])? {
                        0 => Ok(0),
                        _ => Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "decoded data exceeds declared size",
                        )),
                    };
                }
                DeclaredSizePolicy::ExposeSurplus => {
                    let size = self.inner.read(buf)?;
                    if size > 0 {
                        self.surplus_seen = true;
                        return Ok(size);
                    }
                    if self.surplus_seen {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "decoded data exceeds declared size",
                        ));
                    }
                    return Ok(0);
                }
            }
        }

        let bound = buf
            .len()
            .min(usize::try_from(self.remaining).unwrap_or(usize::MAX));
        let size = self.inner.read(&mut buf[..bound])?;
        if size == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "decoded data shorter than declared size",
            ));
        }
        self.remaining -= size as u64;
        Ok(size)
    }
}

pub(super) struct CountingReader<R> {
    inner: R,
    pub(super) count: u64,
    failure: Option<io::Error>,
}

impl<R> CountingReader<R> {
    pub(super) fn new(inner: R) -> Self {
        Self {
            inner,
            count: 0,
            failure: None,
        }
    }
}

fn copy_io_error(error: &io::Error) -> io::Error {
    match error.raw_os_error() {
        Some(code) => io::Error::from_raw_os_error(code),
        None => io::Error::new(error.kind(), error.to_string()),
    }
}

impl<R: Read> Read for CountingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if let Some(error) = &self.failure {
            return Err(copy_io_error(error));
        }
        let size = match self.inner.read(buf) {
            Ok(size) => size,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => return Err(error),
            Err(error) => {
                self.failure = Some(copy_io_error(&error));
                return Err(error);
            }
        };
        self.count = self
            .count
            .checked_add(size as u64)
            .ok_or_else(|| io::Error::other("decoded size overflow"))?;
        Ok(size)
    }
}

// BCJ2 needs its declared output length for framing. Verify complete input
// consumption before reporting EOF so that a falsely short declaration cannot
// silently discard buffered data or bytes in any of the four input streams.
pub(super) struct Bcj2VerifyingReader<R> {
    inner: Option<Bcj2Reader<R>>,
    failure: Option<io::Error>,
}

impl<R> Bcj2VerifyingReader<R> {
    pub(super) fn new(inputs: Vec<R>, uncompressed_size: u64) -> Self {
        Self {
            inner: Some(Bcj2Reader::new(inputs, uncompressed_size)),
            failure: None,
        }
    }
}

impl<R: Read> Read for Bcj2VerifyingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if let Some(error) = &self.failure {
            return Err(copy_io_error(error));
        }
        let Some(reader) = self.inner.as_mut() else {
            return Ok(0);
        };
        let size = reader.read(buf)?;
        if size != 0 {
            return Ok(size);
        }
        // Finish on the next read, after the last output has reached the
        // caller. Our inputs are already confined to their archive streams.
        if let Some(reader) = self.inner.take()
            && let Err(error) = reader.finish()
        {
            self.failure = Some(copy_io_error(&error));
            return Err(error);
        }
        Ok(0)
    }
}

/// Bounds the output of an inner coder of a block to its declared unpack size. The next coder
/// reads the output of an inner coder. The last coder of a block keeps its output, so the
/// block can detect a surplus.
pub(super) fn bound_inner_coder<'r>(
    decoder: impl Read + 'r,
    unpack_size: u64,
    inner: bool,
) -> Box<dyn Read + 'r> {
    if inner {
        Box::new(InnerCoderReader {
            inner: decoder,
            remaining: unpack_size,
        })
    } else {
        Box::new(decoder)
    }
}

/// Reads the output of an inner coder. The output ends at the declared unpack size, and more
/// output is an error.
struct InnerCoderReader<R> {
    inner: R,
    remaining: u64,
}

impl<R: Read> Read for InnerCoderReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if self.remaining == 0 {
            let mut probe = [0u8; 1];
            return match self.inner.read(&mut probe)? {
                0 => Ok(0),
                _ => Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "an inner coder has more output than it declares",
                )),
            };
        }
        let bound = buf
            .len()
            .min(usize::try_from(self.remaining).unwrap_or(usize::MAX));
        let size = self.inner.read(&mut buf[..bound])?;
        self.remaining -= size as u64;
        Ok(size)
    }
}
