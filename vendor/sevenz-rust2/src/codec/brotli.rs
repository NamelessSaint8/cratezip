#[cfg(feature = "compress")]
use std::io::Write;
use std::io::{self, Cursor, Read};

use crate::{ByteReader, Error};

/// Magic bytes of a skippable frame format as used in brotli by zstdmt.
const SKIPPABLE_FRAME_MAGIC: u32 = 0x184D2A50;
/// "BR" in little-endian
const BROTLI_MAGIC: u16 = 0x5242;
#[cfg(feature = "compress")]
const HINT_UNIT_SIZE: usize = 65536;

/// Custom decoder to support the custom format first implemented by zstdmt, which allows to have
/// optional skippable frames.
pub(crate) struct BrotliDecoder<R: Read> {
    inner: Option<brotli::Decompressor<WindowCheck<R>>>,
    buffer_size: usize,
}

impl<R: Read> BrotliDecoder<R> {
    /// Creates a decoder. A stream whose window exceeds `max_window_kb` is an error.
    pub(crate) fn new(
        mut input: R,
        buffer_size: usize,
        max_window_kb: Option<usize>,
    ) -> Result<Self, Error> {
        let mut header = [0u8; 16];
        let header_read = match Read::read(&mut input, &mut header) {
            Ok(n) if n >= 4 => n,
            Ok(_) => return Err(Error::other("Input too short")),
            Err(e) => return Err(e.into()),
        };

        let magic_value = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);

        let inner_reader = if magic_value == SKIPPABLE_FRAME_MAGIC && header_read >= 16 {
            let skippable_size = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
            if skippable_size != 8 {
                return Err(Error::other("Invalid brotli skippable frame size"));
            }

            let compressed_size =
                u32::from_le_bytes([header[8], header[9], header[10], header[11]]);

            let brotli_magic_value = u16::from_le_bytes([header[12], header[13]]);
            if brotli_magic_value != BROTLI_MAGIC {
                return Err(Error::other("Invalid brotli magic value"));
            }

            InnerReader::new_skippable(input, compressed_size)
        } else {
            InnerReader::new_standard(input, header[..header_read].to_vec())
        };

        let decompressor =
            brotli::Decompressor::new(WindowCheck::new(inner_reader, max_window_kb), buffer_size);

        Ok(BrotliDecoder {
            inner: Some(decompressor),
            buffer_size,
        })
    }
}

impl<R: Read> Read for BrotliDecoder<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let Some(inner) = &mut self.inner else {
            return Ok(0);
        };
        match inner.read(buf) {
            Ok(0) => {
                if inner.get_mut().inner.read_next_frame_header()? {
                    // The decompressor of the finished frame is dropped before the next one
                    // allocates its window.
                    let finished = self.inner.take().unwrap().into_inner();
                    let reader = WindowCheck::new(finished.inner, finished.max_window_kb);
                    let mut decompressor = brotli::Decompressor::new(reader, self.buffer_size);
                    let result = decompressor.read(buf);
                    self.inner = Some(decompressor);
                    result
                } else {
                    self.inner = None;
                    Ok(0)
                }
            }
            result => result,
        }
    }
}

/// Checks the window a Brotli stream declares in its first bits before the decompressor reads
/// them.
struct WindowCheck<R: Read> {
    inner: InnerReader<R>,
    max_window_kb: Option<usize>,
    first: [u8; 2],
    first_len: usize,
    checked: bool,
}

impl<R: Read> WindowCheck<R> {
    fn new(inner: InnerReader<R>, max_window_kb: Option<usize>) -> Self {
        Self {
            inner,
            max_window_kb,
            first: [0; 2],
            first_len: 0,
            checked: max_window_kb.is_none(),
        }
    }
}

impl<R: Read> Read for WindowCheck<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        if self.checked {
            return Ok(n);
        }
        let take = n.min(self.first.len() - self.first_len);
        self.first[self.first_len..self.first_len + take].copy_from_slice(&buf[..take]);
        self.first_len += take;
        if let Some(window_bits) = window_bits(&self.first[..self.first_len]) {
            self.checked = true;
            let max_window_kb = self.max_window_kb.unwrap_or(usize::MAX);
            let window_kb = (1u64 << window_bits) / 1024;
            if window_kb > max_window_kb as u64 {
                return Err(io::Error::other(Error::MaxMemLimited {
                    max_kb: max_window_kb,
                    actaul_kb: usize::try_from(window_kb).unwrap_or(usize::MAX),
                }));
            }
        } else if n == 0 {
            self.checked = true;
        }
        Ok(n)
    }
}

/// Returns the window bits of a Brotli stream that starts with `bytes`, or `None` when the
/// bytes end before the window bits. The bits are read from the least significant bit.
fn window_bits(bytes: &[u8]) -> Option<u32> {
    let first = *bytes.first()?;
    if first & 1 == 0 {
        return Some(16);
    }
    let n = (first >> 1) & 0x07;
    if n != 0 {
        return Some(17 + u32::from(n));
    }
    match (first >> 4) & 0x07 {
        0 => Some(17),
        // The large window format declares the window bits in 6 bits after a zero bit.
        1 => bytes.get(1).map(|byte| u32::from(byte & 0x3F)),
        m => Some(8 + u32::from(m)),
    }
}

enum InnerReader<R: Read> {
    Standard {
        reader: R,
        header_buffer: Cursor<Vec<u8>>,
        header_finished: bool,
    },
    Skippable {
        reader: R,
        remaining_in_frame: u32,
        frame_finished: bool,
    },
}

impl<R: Read> InnerReader<R> {
    fn new_standard(reader: R, header: Vec<u8>) -> Self {
        InnerReader::Standard {
            reader,
            header_buffer: Cursor::new(header),
            header_finished: false,
        }
    }

    fn new_skippable(reader: R, remaining_in_frame: u32) -> Self {
        InnerReader::Skippable {
            reader,
            remaining_in_frame,
            frame_finished: false,
        }
    }

    fn read_next_frame_header(&mut self) -> io::Result<bool> {
        match self {
            InnerReader::Standard { .. } => Ok(false),
            InnerReader::Skippable {
                reader,
                remaining_in_frame,
                frame_finished,
            } => {
                if !*frame_finished {
                    return Ok(false);
                }

                let magic = match reader.read_u32() {
                    Ok(magic) => magic,
                    Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(false),
                    Err(e) => return Err(e),
                };
                if magic != SKIPPABLE_FRAME_MAGIC || reader.read_u32()? != 8 {
                    return Ok(false);
                }
                let compressed_size = reader.read_u32()?;
                if reader.read_u16()? != BROTLI_MAGIC {
                    return Ok(false);
                }
                let _uncompressed_hint = reader.read_u16()?;
                *remaining_in_frame = compressed_size;
                *frame_finished = false;
                Ok(true)
            }
        }
    }
}

impl<R: Read> Read for InnerReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            InnerReader::Standard {
                reader,
                header_buffer,
                header_finished,
            } => {
                if !*header_finished {
                    let bytes_read = header_buffer.read(buf)?;
                    if bytes_read > 0 {
                        return Ok(bytes_read);
                    }
                    *header_finished = true;
                }
                reader.read(buf)
            }
            InnerReader::Skippable {
                reader,
                remaining_in_frame,
                frame_finished,
            } => {
                if *frame_finished || *remaining_in_frame == 0 {
                    return Ok(0);
                }

                let bytes_to_read = std::cmp::min(*remaining_in_frame as usize, buf.len());
                let bytes_read = reader.read(&mut buf[..bytes_to_read])?;

                if bytes_read == 0 {
                    *frame_finished = true;
                    return Ok(0);
                }

                *remaining_in_frame -= bytes_read as u32;
                if *remaining_in_frame == 0 {
                    *frame_finished = true;
                }

                Ok(bytes_read)
            }
        }
    }
}

/// Custom encoder to support the custom format first implemented by zstdmt, which allows to have
/// optional skippable frames.
#[cfg(feature = "compress")]
pub(crate) struct BrotliEncoder<W: Write> {
    inner: InnerWriter<W>,
}

#[cfg(feature = "compress")]
enum InnerWriter<W: Write> {
    Standard(brotli::CompressorWriter<W>),
    Framed(FrameWriter<W>),
}

#[cfg(feature = "compress")]
struct FrameWriter<W: Write> {
    writer: W,
    compressor: Option<brotli::CompressorWriter<Vec<u8>>>,
    frame_size: usize,
    uncompressed_bytes_in_frame: usize,
    quality: u32,
    window: u32,
    buffer_size: usize,
}

#[cfg(feature = "compress")]
impl<W: Write> FrameWriter<W> {
    fn finish_frame(&mut self) -> io::Result<()> {
        let mut comp = self.compressor.take().expect("no compressor set");
        comp.flush()?;
        let mut data = comp.into_inner();
        if !data.is_empty() {
            BrotliEncoder::write_frame(&mut self.writer, &data, self.uncompressed_bytes_in_frame)?;
            data.clear();
            self.uncompressed_bytes_in_frame = 0;
        }
        self.compressor = Some(brotli::CompressorWriter::new(
            data,
            self.buffer_size,
            self.quality,
            self.window,
        ));
        Ok(())
    }

    fn write(&mut self, mut buf: &[u8]) -> io::Result<usize> {
        let total_bytes = buf.len();
        while !buf.is_empty() {
            let comp = self.compressor.as_mut().expect("no compressor set");
            let len = buf
                .len()
                .min(self.frame_size - self.uncompressed_bytes_in_frame);
            let chunk = &buf[..len];
            let written = comp.write(chunk)?;
            if written == 0 && !chunk.is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "failed to write any bytes",
                ));
            }
            buf = &buf[written..];
            self.uncompressed_bytes_in_frame += written;
            if self.uncompressed_bytes_in_frame >= self.frame_size {
                self.finish_frame()?;
                self.uncompressed_bytes_in_frame = 0;
            }
        }
        Ok(total_bytes)
    }
}

#[cfg(feature = "compress")]
impl<W: Write> BrotliEncoder<W> {
    pub(crate) fn new(
        writer: W,
        quality: u32,
        window: u32,
        frame_size: usize,
    ) -> Result<Self, Error> {
        let buffer_size = 8192;

        let inner = if frame_size == 0 {
            let compressor = brotli::CompressorWriter::new(writer, buffer_size, quality, window);
            InnerWriter::Standard(compressor)
        } else {
            let compressor = Some(brotli::CompressorWriter::new(
                Vec::with_capacity(frame_size),
                buffer_size,
                quality,
                window,
            ));
            InnerWriter::Framed(FrameWriter {
                writer,
                compressor,
                frame_size,
                uncompressed_bytes_in_frame: 0,
                quality,
                window,
                buffer_size,
            })
        };

        Ok(Self { inner })
    }

    #[cfg(feature = "compress")]
    fn write_frame(
        writer: &mut W,
        compressed_data: &[u8],
        uncompressed_bytes: usize,
    ) -> io::Result<()> {
        use crate::ByteWriter;

        if compressed_data.is_empty() {
            return Ok(());
        }

        writer.write_u32(SKIPPABLE_FRAME_MAGIC)?;
        writer.write_u32(8)?;
        writer.write_u32(compressed_data.len() as u32)?;
        writer.write_u16(BROTLI_MAGIC)?;

        let hint_value = uncompressed_bytes.div_ceil(HINT_UNIT_SIZE);
        let hint_value = u16::try_from(hint_value).unwrap_or(u16::MAX);
        writer.write_u16(hint_value)?;

        writer.write_all(compressed_data)?;

        Ok(())
    }
}

#[cfg(feature = "compress")]
impl<W: Write> Write for BrotliEncoder<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match &mut self.inner {
            InnerWriter::Standard(compressor) => compressor.write(buf),
            InnerWriter::Framed(framed) => framed.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match &mut self.inner {
            InnerWriter::Standard(compressor) => compressor.flush(),
            InnerWriter::Framed(framed) => {
                framed.finish_frame()?;
                framed.writer.flush()
            }
        }
    }
}
