use super::{ArchiveSource, Entry, EntryKind, Format, InputEntry, safe_path};
use anyhow::{Context, Result, bail, ensure};
use bzip2::{Compression as BzipLevel, read::MultiBzDecoder, write::BzEncoder};
use flate2::{Compression as GzipLevel, read::MultiGzDecoder};
use lzma_rust2::{LzipOptions, LzipWriter};
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

// A raw compressed stream may have no total length in its headers. Only used
// during the extraction callback; inspect reports the actual decoded size.
pub(super) const STREAM_LENGTH: u64 = u64::MAX;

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

    pub fn extension(self) -> &'static str {
        match self {
            Self::SevenZip => "7z",
            Self::Zip => "zip",
            Self::Tar => "tar",
            Self::Rar => "rar",
            Self::Ar => "ar",
            Self::Cpio => "cpio",
            Self::Cabinet => "cab",
            Self::Iso => "iso",
            Self::Dmg => "dmg",
            Self::SparseImage => "sparseimage",
            Self::SparseBundle => "sparsebundle",
            Self::AndroidSparse => "simg",
            Self::Nsis => "exe",
            Self::Wim => "wim",
            Self::Rpm => "rpm",
            Self::Initramfs => "img",
            Self::Debian => "deb",
            Self::Squashfs => "squashfs",
            Self::AppImage => "AppImage",
            Self::Gzip => "gz",
            Self::TarGzip => "tar.gz",
            Self::Bzip2 => "bz2",
            Self::TarBzip2 => "tar.bz2",
            Self::Xz => "xz",
            Self::TarXz => "tar.xz",
            Self::Lzip => "lz",
            Self::TarLzip => "tar.lz",
            Self::Zstd => "zst",
            Self::TarZstd => "tar.zst",
            Self::Lzma => "lzma",
        }
    }

    pub fn from_output_path(path: &Path) -> Option<Self> {
        let name = path.file_name()?.to_str()?.to_ascii_lowercase();
        [
            (".tar.gz", Self::TarGzip),
            (".tgz", Self::TarGzip),
            (".tar.bz2", Self::TarBzip2),
            (".tbz2", Self::TarBzip2),
            (".tbz", Self::TarBzip2),
            (".tar.xz", Self::TarXz),
            (".txz", Self::TarXz),
            (".tar.zst", Self::TarZstd),
            (".tzst", Self::TarZstd),
            (".zst", Self::Zstd),
            (".tar.lz", Self::TarLzip),
            (".tlz", Self::TarLzip),
            (".7z", Self::SevenZip),
            (".zip", Self::Zip),
            (".wim", Self::Wim),
            (".tar", Self::Tar),
            (".gz", Self::Gzip),
            (".gzip", Self::Gzip),
            (".bz2", Self::Bzip2),
            (".bzip2", Self::Bzip2),
            (".xz", Self::Xz),
            (".lz", Self::Lzip),
        ]
        .into_iter()
        .find_map(|(suffix, format)| name.ends_with(suffix).then_some(format))
    }

    fn tar(self) -> bool {
        matches!(
            self,
            Self::Tar
                | Self::TarGzip
                | Self::TarBzip2
                | Self::TarXz
                | Self::TarLzip
                | Self::TarZstd
        )
    }
}

pub(super) struct StreamArchive {
    pub(super) format: Format,
    source: ArchiveSource,
    name: String,
}

pub(super) fn reader<'a>(format: Format, source: impl Read + 'a) -> Result<Box<dyn Read + 'a>> {
    Ok(match format {
        Format::Tar => Box::new(source),
        Format::Gzip | Format::TarGzip => Box::new(MultiGzDecoder::new(source)),
        Format::Bzip2 | Format::TarBzip2 => Box::new(MultiBzDecoder::new(source)),
        Format::Xz | Format::TarXz => Box::new(liblzma::bufread::XzDecoder::new_stream(
            BufReader::new(source),
            liblzma::stream::Stream::new_stream_decoder(
                128 * 1024 * 1024,
                liblzma::stream::CONCATENATED,
            )?,
        )),
        Format::Lzip | Format::TarLzip => Box::new(liblzma::bufread::XzDecoder::new_stream(
            BufReader::new(source),
            liblzma::stream::Stream::new_lzip_decoder(128 << 20, liblzma::stream::CONCATENATED)?,
        )),
        Format::Lzma => Box::new(liblzma::bufread::XzDecoder::new_stream(
            BufReader::new(source),
            liblzma::stream::Stream::new_lzma_decoder(128 << 20)?,
        )),
        Format::Zstd | Format::TarZstd => {
            let mut decoder = zstd::stream::read::Decoder::with_buffer(BufReader::new(source))?;
            decoder.window_log_max(27)?;
            Box::new(decoder)
        }
        _ => bail!("Not a streaming archive"),
    })
}

impl StreamArchive {
    pub(super) fn open(mut source: ArchiveSource, path: &Path, magic: &[u8; 6]) -> Result<Self> {
        let base = super::split::archive_base(path);
        let (plain, tar_format) = match magic {
            [0x1f, 0x8b, 8, ..] => (Format::Gzip, Format::TarGzip),
            [b'B', b'Z', b'h', b'1'..=b'9', ..] => (Format::Bzip2, Format::TarBzip2),
            [0xfd, b'7', b'z', b'X', b'Z', 0] => (Format::Xz, Format::TarXz),
            [b'L', b'Z', b'I', b'P', 1, ..] => (Format::Lzip, Format::TarLzip),
            [0x28, 0xb5, 0x2f, 0xfd, ..] | [0x50..=0x5f, 0x2a, 0x4d, 0x18, ..] => {
                (Format::Zstd, Format::TarZstd)
            }
            _ if base.to_ascii_lowercase().ends_with(".lzma") => (Format::Lzma, Format::Lzma),
            _ => (Format::Tar, Format::Tar),
        };
        let declared_tar = Format::from_output_path(Path::new(&base)).is_some_and(Format::tar);
        let format = if plain == Format::Tar {
            ensure!(
                looks_like_tar(&mut source, declared_tar)?,
                "Unsupported archive signature"
            );
            Format::Tar
        } else {
            // Match signatures and TAR headers, not just the file extension.
            let tar_payload = looks_like_tar(reader(plain, &mut source)?, declared_tar)?;
            ensure!(
                !declared_tar || tar_payload,
                "Expected a TAR payload inside {plain}"
            );
            if tar_payload { tar_format } else { plain }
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

    pub(super) fn inspect(&mut self) -> Result<Vec<Entry>> {
        let mut entries = Vec::new();
        self.process(|entry, mut payload| {
            let size = if entry.size == STREAM_LENGTH {
                io::copy(&mut payload, &mut io::sink())?
            } else {
                entry.size
            };
            entries.push(Entry {
                name: entry.name.clone(),
                kind: entry.kind,
                size,
                has_stream: entry.has_stream,
                metadata: entry.metadata,
            });
            Ok(())
        })?;
        Ok(entries)
    }

    pub(super) fn process(
        &mut self,
        mut visit: impl FnMut(&Entry, &mut dyn Read) -> Result<()>,
    ) -> Result<usize> {
        let mut decoded = reader(self.format, &mut self.source)?;
        if !self.format.tar() {
            let entry = Entry {
                name: self.name.clone(),
                kind: EntryKind::File,
                size: STREAM_LENGTH,
                has_stream: true,
                metadata: Default::default(),
            };
            visit(&entry, &mut decoded)?;
            io::copy(&mut decoded, &mut io::sink())?;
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
        let mut limited = (&mut member).take(entry.size);
        visit(&entry, &mut limited)?;
        io::copy(&mut limited, &mut io::sink())?;
        ensure!(limited.limit() == 0, "Truncated TAR entry: {}", entry.name);
        count += 1;
    }

    // tar-rs stops after the first end marker and also accepts early EOF.
    // Require the second marker and consume the whole stream (including its
    // CRC/trailer). Never publish a partially verified compressed TAR.
    let mut decoded = tar.into_inner();
    let mut block = [0; 512];
    decoded
        .read_exact(&mut block)
        .context("Missing TAR end marker")?;
    ensure!(
        block.iter().all(|&byte| byte == 0),
        "Invalid TAR end marker"
    );
    loop {
        match decoded.read(&mut block[..1])? {
            0 => break,
            _ => {
                decoded.read_exact(&mut block[1..])?;
                ensure!(
                    block.iter().all(|&byte| byte == 0),
                    "Unexpected data after TAR end marker"
                );
            }
        }
    }
    Ok(count)
}

fn looks_like_tar(mut source: impl Read, allow_empty: bool) -> Result<bool> {
    let mut header = tar::Header::new_old();
    match source.read_exact(header.as_mut_bytes()) {
        Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => return Ok(false),
        result => result?,
    }
    let bytes = header.as_bytes();
    if allow_empty && bytes.iter().all(|&byte| byte == 0) {
        let mut second = [0; 512];
        return match source.read_exact(&mut second) {
            Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
            result => result
                .map(|_| second.iter().all(|&byte| byte == 0))
                .map_err(Into::into),
        };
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
    if !format.tar() {
        ensure!(
            entries.len() == 1 && !entries[0].directory,
            "{format} stores one file. Choose a compressed TAR to pack multiple files or folders."
        );
    }
    let out = BufWriter::with_capacity(128 * 1024, output);
    let mut out = match format {
        Format::Tar => write_tar(entries, out)?,
        Format::Gzip | Format::TarGzip => {
            let mut builder = flate2::GzBuilder::new();
            if !format.tar() {
                builder = builder.filename(entries[0].name.as_bytes());
            }
            let mut writer =
                builder.write(out, level.map_or_else(GzipLevel::default, GzipLevel::new));
            write_payload(format, entries, &mut writer)?;
            writer.finish()?
        }
        Format::Bzip2 | Format::TarBzip2 => {
            let mut writer =
                BzEncoder::new(out, level.map_or_else(BzipLevel::default, BzipLevel::new));
            write_payload(format, entries, &mut writer)?;
            writer.finish()?
        }
        Format::Xz | Format::TarXz => {
            let mut writer = liblzma::write::XzEncoder::new(out, level.unwrap_or(3));
            write_payload(format, entries, &mut writer)?;
            writer.finish()?
        }
        Format::Zstd | Format::TarZstd => {
            let mut writer = zstd::stream::write::Encoder::new(out, 3)?;
            writer.include_checksum(true)?;
            write_payload(format, entries, &mut writer)?;
            writer.finish()?
        }
        Format::Lzip | Format::TarLzip => {
            let mut writer = LzipWriter::new(out, LzipOptions::with_preset(3));
            write_payload(format, entries, &mut writer)?;
            writer.finish()?
        }
        _ => bail!("Not a streaming format"),
    };
    out.flush()?;
    Ok(())
}

fn write_payload(format: Format, entries: &[InputEntry], output: &mut dyn Write) -> Result<()> {
    if format.tar() {
        write_tar(entries, output)?;
    } else {
        let item = &entries[0];
        let bytes = io::copy(&mut BufReader::new(File::open(&item.path)?), output)?;
        ensure!(
            bytes == item.size,
            "Source file changed during compression: {}",
            item.name
        );
    }
    Ok(())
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
