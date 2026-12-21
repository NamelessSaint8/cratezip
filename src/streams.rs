use super::{ArchiveSource, Entry, EntryKind, Format, InputEntry, safe_path};
use crate::{MemberVisitor, PlainReader};
use anyhow::{Context, Result, bail, ensure};
use bzip2::{Compression as BzipLevel, read::MultiBzDecoder, write::BzEncoder};
use flate2::{Compression as GzipLevel, read::MultiGzDecoder};
use liblzma::stream::{CONCATENATED, Stream};
use lzma_rust2::{LzipOptions, LzipWriter};
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;
use zstd::stream::read::Decoder as ZstdDecoder;

const TAR_CODECS: [(Format, Format); 6] = [
    (Format::Tar, Format::Tar),
    (Format::TarGzip, Format::Gzip),
    (Format::TarBzip2, Format::Bzip2),
    (Format::TarXz, Format::Xz),
    (Format::TarLzip, Format::Lzip),
    (Format::TarZstd, Format::Zstd),
];

fn has_suffix(name: &str, suffix: &str) -> bool {
    name.as_bytes()[name.len().saturating_sub(suffix.len())..]
        .eq_ignore_ascii_case(suffix.as_bytes())
}

pub(super) fn compression_format(magic: &[u8]) -> Option<Format> {
    match magic {
        [0x1f, 0x8b, 8, ..] => Some(Format::Gzip),
        [b'B', b'Z', b'h', b'1'..=b'9', ..] => Some(Format::Bzip2),
        [0xfd, b'7', b'z', b'X', b'Z', 0, ..] => Some(Format::Xz),
        [b'L', b'Z', b'I', b'P', 1, ..] => Some(Format::Lzip),
        [0x28, 0xb5, 0x2f, 0xfd, ..] => Some(Format::Zstd),
        _ => None,
    }
}

impl Entry {
    // Raw compressed streams and some RAR members have no stored decoded size.
    pub(super) const UNKNOWN_SIZE: u64 = u64::MAX;

    pub(super) fn verify_decoded_size(name: &str, expected: u64, decoded: u64) -> Result<()> {
        ensure!(
            expected == Self::UNKNOWN_SIZE || decoded == expected,
            "Wrong extracted size for {name}"
        );
        Ok(())
    }

    pub(super) fn write_verified<W: Write>(
        &self,
        output: Option<W>,
        copy: impl FnOnce(&mut dyn Write) -> Result<u64>,
    ) -> Result<()> {
        if let Some(mut output) = output {
            let bytes = copy(&mut output).with_context(|| format!("Extract {}", self.name))?;
            Self::verify_decoded_size(&self.name, self.size, bytes)?;
            output
                .flush()
                .with_context(|| format!("Finish writing {}", self.name))?;
        } else {
            copy(&mut io::sink())?;
        }
        Ok(())
    }

    // Complete decoding even when the visitor leaves some payload unread.
    fn visit_and_drain(&self, input: &mut dyn Read, visit: &mut MemberVisitor<'_>) -> Result<()> {
        visit(self, input)?;
        io::copy(input, &mut io::sink())?;
        Ok(())
    }

    pub(super) fn visit_exact(
        &self,
        input: &mut dyn Read,
        visit: &mut impl FnMut(&Entry, &mut dyn Read) -> Result<()>,
    ) -> Result<()> {
        let mut limited = input.take(self.size);
        self.visit_and_drain(&mut limited, visit)?;
        ensure!(
            limited.limit() == 0,
            "Truncated archive member: {}",
            self.name
        );
        Ok(())
    }
}

impl Format {
    pub const WRITABLE: &[Self] = &[
        Self::SevenZip,
        Self::Zip,
        Self::Wim,
        Self::Tar,
        Self::TarGzip,
        Self::Gzip,
        Self::TarBzip2,
        Self::Bzip2,
        Self::TarXz,
        Self::Xz,
        Self::TarLzip,
        Self::Lzip,
        Self::TarZstd,
        Self::Zstd,
    ];

    pub fn from_output_path(path: &Path) -> Option<Self> {
        let name = path.file_name()?.to_str()?;
        [
            (".tgz", Self::TarGzip),
            (".tbz2", Self::TarBzip2),
            (".tbz", Self::TarBzip2),
            (".txz", Self::TarXz),
            (".tzst", Self::TarZstd),
            (".tlz", Self::TarLzip),
            (".gzip", Self::Gzip),
            (".bzip2", Self::Bzip2),
        ]
        .into_iter()
        .chain(
            Self::WRITABLE
                .iter()
                .map(|&format| (format.metadata().2, format)),
        )
        .find_map(|(suffix, format)| has_suffix(name, suffix).then_some(format))
    }

    pub(super) fn tar_codec(self) -> Option<Self> {
        TAR_CODECS
            .iter()
            .find_map(|&(tar, codec)| (tar == self).then_some(codec))
    }
}

pub(crate) struct StreamArchive {
    pub(super) format: Format,
    source: ArchiveSource,
    name: String,
}

pub(super) fn reader<'a>(format: Format, source: impl Read + 'a) -> Result<Box<dyn Read + 'a>> {
    let memory_limit = 128 << 20;
    let stream = match format.tar_codec().unwrap_or(format) {
        Format::Tar | Format::Cpio => return Ok(Box::new(source)),
        Format::Gzip => return Ok(Box::new(MultiGzDecoder::new(source))),
        Format::Bzip2 => return Ok(Box::new(MultiBzDecoder::new(source))),
        Format::Xz => Stream::new_stream_decoder(memory_limit, CONCATENATED),
        Format::Lzip => Stream::new_lzip_decoder(memory_limit, CONCATENATED),
        Format::Lzma => Stream::new_lzma_decoder(memory_limit),
        Format::Zstd => return Ok(Box::new(zstd_decoder(BufReader::new(source))?)),
        _ => bail!("Not a streaming archive"),
    }?;
    Ok(Box::new(liblzma::bufread::XzDecoder::new_stream(
        BufReader::new(source),
        stream,
    )))
}

pub(super) fn zstd_decoder<R: BufRead>(source: R) -> io::Result<ZstdDecoder<'static, R>> {
    let mut decoder = ZstdDecoder::with_buffer(source)?;
    decoder.window_log_max(27)?;
    Ok(decoder)
}

impl StreamArchive {
    pub(crate) fn open(mut source: ArchiveSource, path: &Path, magic: &[u8; 6]) -> Result<Self> {
        let base = super::split::archive_base(path);
        let plain = compression_format(magic).unwrap_or_else(|| match magic {
            [0x50..=0x5f, 0x2a, 0x4d, 0x18, ..] => Format::Zstd,
            _ if has_suffix(&base, ".lzma") => Format::Lzma,
            _ => Format::Tar,
        });
        let declared_tar = Format::from_output_path(Path::new(&base))
            .is_some_and(|format| format.tar_codec().is_some());
        let format = if looks_like_tar(reader(plain, &mut source)?, declared_tar)? {
            TAR_CODECS
                .iter()
                .find_map(|&(tar, codec)| (codec == plain).then_some(tar))
                .unwrap_or(plain)
        } else {
            ensure!(plain != Format::Tar, "Unsupported archive signature");
            ensure!(!declared_tar, "Expected a TAR payload inside {plain}");
            plain
        };
        source.seek(SeekFrom::Start(0))?;
        let name = Path::new(&base)
            .file_stem()
            .and_then(|name| name.to_str())
            .filter(|name| !name.is_empty() && *name != "." && *name != "..")
            .unwrap_or("data")
            .to_owned();
        Ok(Self {
            format,
            source,
            name,
        })
    }
}

impl PlainReader for StreamArchive {
    fn process(&mut self, visit: &mut MemberVisitor<'_>) -> Result<usize> {
        let mut decoded = reader(self.format, &mut self.source)?;
        if self.format.tar_codec().is_none() {
            let entry = Entry::new(self.name.clone(), EntryKind::File, Entry::UNKNOWN_SIZE);
            entry.visit_and_drain(&mut decoded, visit)?;
            return Ok(1);
        }
        process_tar(decoded, visit)
    }
}

pub(super) fn process_tar(
    decoded: impl Read,
    mut visit: impl FnMut(&Entry, &mut dyn Read) -> Result<()>,
) -> Result<usize> {
    let mut tar = tar::Archive::new(decoded);
    let mut count = 0;
    for member in tar.entries()? {
        let mut member = member.context("Read TAR entry")?;
        let kind = match member.header().entry_type() {
            tar::EntryType::Regular | tar::EntryType::Continuous => EntryKind::File,
            tar::EntryType::Directory => EntryKind::Directory,
            _ => EntryKind::Special,
        };
        let path = member.path_bytes();
        let name = std::str::from_utf8(&path)
            .context("TAR entry name is not UTF-8")?
            .to_owned();
        let entry = Entry {
            name,
            kind,
            size: member.size(),
            has_stream: kind == EntryKind::File,
            metadata: super::MemberMetadata {
                mtime: member
                    .header()
                    .mtime()
                    .ok()
                    .and_then(|seconds| i64::try_from(seconds).ok())
                    .map(super::MemberTime::Unix),
                mode: member.header().mode().ok().map(|mode| mode & 0o777),
            },
        };
        entry.visit_exact(&mut member, &mut visit)?;
        count += 1;
    }

    verify_tar_tail(tar.into_inner())?;
    Ok(count)
}

fn verify_tar_tail(mut decoded: impl Read) -> Result<()> {
    // tar-rs stops after the first end marker and also accepts early EOF.
    // Require the second marker and consume the whole stream (including its
    // CRC/trailer). Never publish a partially verified compressed TAR.
    let mut block = [0; 512];
    decoded
        .read_exact(&mut block)
        .context("Missing TAR end marker")?;
    ensure!(
        block.iter().all(|&byte| byte == 0),
        "Invalid TAR end marker"
    );
    while decoded.read(&mut block[..1])? != 0 {
        decoded.read_exact(&mut block[1..])?;
        ensure!(
            block.iter().all(|&byte| byte == 0),
            "Unexpected data after TAR end marker"
        );
    }
    Ok(())
}

fn read_probe(source: &mut impl Read, bytes: &mut [u8]) -> io::Result<bool> {
    match source.read_exact(bytes) {
        Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        result => result.map(|()| true),
    }
}

fn looks_like_tar(mut source: impl Read, allow_empty: bool) -> Result<bool> {
    let mut header = tar::Header::new_old();
    if !read_probe(&mut source, header.as_mut_bytes())? {
        return Ok(false);
    }
    let bytes = header.as_bytes();
    if allow_empty && bytes.iter().all(|&byte| byte == 0) {
        let mut second = [0; 512];
        return Ok(read_probe(&mut source, &mut second)? && second.iter().all(|&byte| byte == 0));
    }
    let sum = bytes[..148]
        .iter()
        .chain(&bytes[156..])
        .map(|&byte| u32::from(byte))
        .sum::<u32>()
        + 8 * 32;
    Ok(bytes[0] != 0 && header.cksum().ok() == Some(sum) && header.entry_size().is_ok())
}

pub(super) fn create(
    format: Format,
    entries: &[InputEntry],
    output: &mut File,
    level: Option<u32>,
) -> Result<()> {
    let codec = format.tar_codec();
    let tar = codec.is_some();
    if !tar {
        ensure!(
            entries.len() == 1 && !entries[0].directory,
            "{format} stores one file. Choose a compressed TAR to pack multiple files or folders."
        );
    }
    let out = BufWriter::with_capacity(128 * 1024, output);
    let mut out = match codec.unwrap_or(format) {
        Format::Tar => write_tar(entries, out),
        Format::Gzip => {
            let mut builder = flate2::GzBuilder::new();
            if !tar {
                builder = builder.filename(entries[0].name.as_bytes());
            }
            let writer = builder.write(out, level.map_or_else(GzipLevel::default, GzipLevel::new));
            write_compressed(tar, entries, writer, flate2::write::GzEncoder::finish)
        }
        Format::Bzip2 => write_compressed(
            tar,
            entries,
            BzEncoder::new(out, level.map_or_else(BzipLevel::default, BzipLevel::new)),
            BzEncoder::finish,
        ),
        Format::Xz => write_compressed(
            tar,
            entries,
            liblzma::write::XzEncoder::new(out, level.unwrap_or(3)),
            liblzma::write::XzEncoder::finish,
        ),
        Format::Zstd => {
            let mut writer = zstd::stream::write::Encoder::new(out, 3)?;
            writer.include_checksum(true)?;
            write_compressed(tar, entries, writer, zstd::stream::write::Encoder::finish)
        }
        Format::Lzip => write_compressed(
            tar,
            entries,
            LzipWriter::new(out, LzipOptions::with_preset(3)),
            LzipWriter::finish,
        ),
        _ => bail!("Not a streaming format"),
    }?;
    out.flush()?;
    Ok(())
}

fn write_compressed<W: Write, O>(
    tar: bool,
    entries: &[InputEntry],
    mut writer: W,
    finish: impl FnOnce(W) -> io::Result<O>,
) -> Result<O> {
    if tar {
        write_tar(entries, &mut writer)?;
    } else {
        entries[0].copy_to(&mut writer)?;
    }
    Ok(finish(writer)?)
}

fn write_tar<W: Write>(entries: &[InputEntry], out: W) -> Result<W> {
    let mut builder = tar::Builder::new(out);
    for item in entries {
        let name = safe_path(&item.name)?;
        let mut header = tar::Header::new_gnu();
        header.set_uid(0);
        header.set_gid(0);
        header.set_mtime(0);
        if item.directory {
            header.set_entry_type(tar::EntryType::Directory);
            header.set_mode(0o755);
            header.set_size(0);
            builder.append_data(&mut header, name, io::empty())?;
        } else {
            header.set_entry_type(tar::EntryType::Regular);
            header.set_mode(0o644);
            header.set_size(item.size);
            let mut input = BufReader::new(File::open(&item.path)?);
            let mut limited = (&mut input).take(item.size);
            builder.append_data(&mut header, name, &mut limited)?;
            ensure!(
                limited.limit() == 0 && input.read(&mut [0; 1])? == 0,
                "Source file changed during compression: {}",
                item.name
            );
        }
    }
    Ok(builder.into_inner()?)
}
