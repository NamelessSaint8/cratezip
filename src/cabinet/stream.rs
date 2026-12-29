use super::{
    FRAME,
    part::{Block, Folder},
};
use crate::ArchiveSource;
use anyhow::{Context, Result, bail, ensure};
use compcol::Decoder as _;
use lzxd::WindowSize;
use miniz_oxide::inflate::{
    TINFLStatus,
    core::{DecompressorOxide, decompress, inflate_flags},
};
use std::io::{self, Read, Seek, SeekFrom};

pub(super) fn validate_method(method: u16) -> Result<()> {
    match method & 15 {
        0 | 1 if method <= 1 => Ok(()),
        2 if (1..=7).contains(&((method >> 4) & 15)) && (10..=21).contains(&(method >> 8)) => {
            Ok(())
        }
        3 if lzx_window(method >> 8).is_some() => Ok(()),
        _ => bail!("Unsupported CAB compression method {method:#06x}"),
    }
}

fn lzx_window(bits: u16) -> Option<WindowSize> {
    [
        WindowSize::KB32,
        WindowSize::KB64,
        WindowSize::KB128,
        WindowSize::KB256,
        WindowSize::KB512,
        WindowSize::MB1,
        WindowSize::MB2,
        WindowSize::MB4,
        WindowSize::MB8,
        WindowSize::MB16,
        WindowSize::MB32,
    ]
    .get(usize::from(bits.checked_sub(15)?))
    .copied()
}

enum FolderDecoder {
    Store,
    MsZip(Vec<u8>),
    Quantum(Box<compcol::quantum::Decoder>),
    Lzx(Box<lzxd::Lzxd>),
}

pub(super) struct FolderStream<'a> {
    pub(super) parts: &'a mut [ArchiveSource],
    blocks: std::slice::Iter<'a, Block>,
    decoder: FolderDecoder,
    frame: Vec<u8>,
    packed: Vec<u8>,
    cursor: usize,
    pub(super) position: u64,
}

impl<'a> FolderStream<'a> {
    pub(super) fn new(parts: &'a mut [ArchiveSource], folder: &'a Folder) -> Result<Self> {
        let decoder = match folder.method & 15 {
            0 => FolderDecoder::Store,
            1 => FolderDecoder::MsZip(Vec::new()),
            2 => FolderDecoder::Quantum(Box::new(
                compcol::quantum::Decoder::with_window_bits(u32::from(folder.method >> 8))
                    .map_err(|error| anyhow::anyhow!("Quantum parameters: {error:?}"))?,
            )),
            3 => FolderDecoder::Lzx(Box::new(lzxd::Lzxd::new(
                lzx_window(folder.method >> 8).context("Invalid LZX window")?,
            ))),
            _ => bail!("Unknown CAB compression"),
        };
        Ok(Self {
            parts,
            blocks: folder.blocks.iter(),
            decoder,
            frame: Vec::new(),
            packed: Vec::new(),
            cursor: 0,
            position: 0,
        })
    }

    fn load_frame(&mut self) -> Result<()> {
        self.frame.clear();
        self.packed.clear();
        self.cursor = 0;
        while let Some(block) = self.blocks.next() {
            let source = &mut self.parts[block.part];
            source.seek(SeekFrom::Start(block.offset))?;
            let start = self.packed.len();
            self.packed.resize(start + block.packed + block.reserved, 0);
            let payload = &mut self.packed[start..];
            source.read_exact(payload)?;
            if block.checksum != 0 {
                let size_word = ((block.plain as u32) << 16) | block.packed as u32;
                ensure!(
                    checksum(payload) ^ size_word == block.checksum,
                    "CAB block checksum mismatch"
                );
            }
            payload.copy_within(block.reserved.., 0);
            self.packed.truncate(start + block.packed);
            if block.plain == 0 {
                continue;
            }
            return self.decode_frame(block);
        }
        ensure!(self.packed.is_empty(), "Unterminated CAB frame");
        Ok(())
    }
    fn decode_frame(&mut self, block: &Block) -> Result<()> {
        let packed = &mut self.packed;
        match &mut self.decoder {
            FolderDecoder::Store => std::mem::swap(&mut self.frame, packed),
            FolderDecoder::Lzx(decoder) => self
                .frame
                .extend_from_slice(decoder.decompress_next(packed, block.plain)?),
            FolderDecoder::MsZip(history) => {
                decode_mszip(history, packed, block.plain, &mut self.frame)?
            }
            FolderDecoder::Quantum(decoder) => {
                // The cabinet framing supplies a sentinel to the continuous Quantum stream.
                if block.plain == FRAME {
                    packed.push(0xff);
                }
                self.frame.resize(block.plain, 0);
                let (progress, _) = decoder
                    .decode(packed, &mut self.frame)
                    .map_err(|error| anyhow::anyhow!("Invalid Quantum frame: {error:?}"))?;
                let mut written = progress.written;
                if written < block.plain && self.blocks.len() == 0 {
                    let (progress, _) =
                        decoder
                            .finish(&mut self.frame[written..])
                            .map_err(|error| {
                                anyhow::anyhow!("Invalid final Quantum frame: {error:?}")
                            })?;
                    written += progress.written;
                }
                ensure!(
                    written == block.plain,
                    "Truncated Quantum frame at CAB offset {} ({written}/{} bytes)",
                    block.offset,
                    block.plain
                );
            }
        }
        ensure!(self.frame.len() == block.plain, "CAB frame size mismatch");
        Ok(())
    }
}

impl Read for FolderStream<'_> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if output.is_empty() {
            return Ok(0);
        }
        if self.cursor == self.frame.len() {
            self.load_frame().map_err(io::Error::other)?;
        }
        let count = output.len().min(self.frame.len() - self.cursor);
        output[..count].copy_from_slice(&self.frame[self.cursor..self.cursor + count]);
        self.cursor += count;
        self.position += count as u64;
        Ok(count)
    }
}

fn decode_mszip(
    history: &mut Vec<u8>,
    packed: &[u8],
    plain: usize,
    frame: &mut Vec<u8>,
) -> Result<()> {
    let input = packed
        .strip_prefix(b"CK")
        .context("Invalid MSZIP signature")?;
    let prefix = history.len();
    history.resize(prefix + plain, 0);
    let (status, used, written) = decompress(
        &mut DecompressorOxide::new(),
        input,
        history,
        prefix,
        inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF,
    );
    ensure!(
        status == TINFLStatus::Done && used == input.len() && written == plain,
        "Invalid MSZIP frame"
    );
    frame.extend_from_slice(&history[prefix..]);
    history.drain(..history.len().saturating_sub(FRAME));
    Ok(())
}

fn checksum(bytes: &[u8]) -> u32 {
    let (words, remainder) = bytes.as_chunks::<4>();
    let tail = remainder
        .iter()
        .fold(0, |sum, byte| (sum << 8) | u32::from(*byte));
    words
        .iter()
        .fold(tail, |sum, &word| sum ^ u32::from_le_bytes(word))
}
