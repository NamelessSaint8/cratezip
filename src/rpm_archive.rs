//! Read RPM package payloads without invoking the package manager or scripts.
use super::{ArchiveSource, Entry};
use anyhow::{Context, Result, bail, ensure};
use std::io::{BufReader, Read, Seek, SeekFrom};

pub(super) struct RpmArchive {
    source: ArchiveSource,
    payload: u64,
}

fn be32(value: &[u8]) -> u64 {
    u32::from_be_bytes(value.try_into().expect("fixed-width RPM integer")).into()
}

fn read_header(source: &mut ArchiveSource) -> Result<u64> {
    let mut header = [0; 16];
    source.read_exact(&mut header).context("Read RPM header")?;
    ensure!(
        header[..8] == [0x8e, 0xad, 0xe8, 1, 0, 0, 0, 0],
        "Unsupported RPM header version"
    );
    let count = be32(&header[8..12]);
    let data_len = be32(&header[12..16]);
    let start = source.stream_position()?;
    let end = start
        .checked_add(16 * count + data_len)
        .context("Invalid RPM header length")?;
    ensure!(
        count <= 262_144 && data_len <= 64 << 20 && end <= source.length(),
        "Invalid or oversized RPM header"
    );
    let mut index = [0; 16];
    for _ in 0..count {
        source.read_exact(&mut index)?;
        ensure!(
            be32(&index[8..12]) <= data_len,
            "RPM header index points outside its data"
        );
    }
    source.seek(SeekFrom::Start(end))?;
    Ok(end)
}

impl RpmArchive {
    pub(super) fn open(mut source: ArchiveSource) -> Result<Self> {
        let mut lead = [0; 96];
        source.seek(SeekFrom::Start(0))?;
        source.read_exact(&mut lead).context("Read RPM lead")?;
        ensure!(
            lead[..4] == [0xed, 0xab, 0xee, 0xdb] && lead[4] == 3 && lead[5] == 0,
            "This RPM package lead is not supported"
        );
        let end = read_header(&mut source).context("Read RPM signature header layout")?;
        // The signature header is padded to a multiple of eight bytes. The
        // stored package signatures and metadata digests are not authenticated.
        let padding_size = ((8 - end % 8) % 8) as usize;
        let mut padding = [0; 8];
        source.read_exact(&mut padding[..padding_size])?;
        ensure!(
            padding.iter().all(|&byte| byte == 0),
            "Invalid RPM signature padding"
        );
        let payload = read_header(&mut source).context("Read main RPM header layout")?;
        ensure!(source.length() - payload >= 6, "Missing RPM payload");
        Ok(Self { source, payload })
    }

    pub(super) fn inspect(&mut self) -> Result<Vec<Entry>> {
        let mut entries = Vec::new();
        self.process(|entry, _| {
            entries.push(Entry {
                name: entry.name.clone(),
                kind: entry.kind,
                size: entry.size,
                has_stream: entry.has_stream,
                metadata: Default::default(),
            });
            Ok(())
        })?;
        Ok(entries)
    }

    pub(super) fn process(
        &mut self,
        mut visit: impl FnMut(&Entry, &mut dyn Read) -> Result<()>,
    ) -> Result<usize> {
        self.source.seek(SeekFrom::Start(self.payload))?;
        let mut magic = [0; 6];
        self.source.read_exact(&mut magic)?;
        self.source.seek(SeekFrom::Start(self.payload))?;
        let mut reader: Box<dyn Read + '_> = match &magic {
            b"070701" | b"070702" => Box::new(&mut self.source),
            [0x1f, 0x8b, 8, ..] => Box::new(flate2::read::MultiGzDecoder::new(&mut self.source)),
            b"\xfd7zXZ\x00" => Box::new(liblzma::bufread::XzDecoder::new_stream(
                BufReader::new(&mut self.source),
                liblzma::stream::Stream::new_stream_decoder(
                    128 << 20,
                    liblzma::stream::CONCATENATED,
                )?,
            )),
            [0x28, 0xb5, 0x2f, 0xfd, ..] => {
                let mut decoder = zstd::stream::read::Decoder::new(&mut self.source)?;
                decoder.window_log_max(27)?;
                Box::new(decoder)
            }
            [b'B', b'Z', b'h', b'1'..=b'9', ..] => {
                Box::new(bzip2::read::MultiBzDecoder::new(&mut self.source))
            }
            _ => bail!("Unsupported RPM payload compression"),
        };
        super::ar_cpio::cpio(&mut reader, &mut visit).context("Read ordinary newc/CRC RPM payload")
    }
}
