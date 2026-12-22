use crate::seven::SevenArchive;
use crate::{
    ArchiveReadOptions, Entry, Format, MemberMetadata, MemberTime, PlainReader, android_sparse,
    apple_sparse, ar_cpio, archive_member_kind, cabinet, debian, dmg_encrypted, dmg_image,
    initramfs, iso_image, nsis_archive, pe_sfx, rar, rpm_archive, seven, split::ArchiveSource,
    squash_image, streams, wim_image, zip_span,
};
use anyhow::{Context, Result, bail, ensure};
use std::io::{self, Read, Seek, Write};
use std::path::Path;
use zip::{ZipArchive, ZipReadOptions};

pub(crate) trait ReadSeek: Read + Seek {}
impl<T: Read + Seek> ReadSeek for T {}

pub(crate) enum Archive {
    Seven(SevenArchive<ArchiveSource>),
    Zip(ZipArchive<Box<dyn ReadSeek>>, Vec<Entry>, bool),
    Plain(PlainArchive),
    Wim(wim_image::WimArchive),
    Dmg(dmg_image::DmgArchive),
    LockedDmg,
    Rar(rar::RarArchive),
}

/// The format and admission policy travel with the unencrypted reader.
pub(crate) struct PlainArchive {
    pub(crate) format: Format,
    pub(crate) reader: Box<dyn PlainReader>,
    pub(crate) skip_special: bool,
    password_error: &'static str,
}

// Formats with specialized diagnostics and special-member extraction policy.
const PLAIN_PROFILES: &[(Format, &str, bool)] = &[
    (Format::Cabinet, "CAB does not use passwords", false),
    (Format::Iso, "ISO9660 does not use passwords", false),
    (
        Format::AndroidSparse,
        "Android sparse images do not use passwords",
        false,
    ),
    (Format::Rpm, "RPM does not use passwords", true),
    (Format::Nsis, "NSIS installers do not use passwords", false),
    (Format::Initramfs, "Initramfs does not use passwords", true),
    (Format::Debian, "Debian packages do not use passwords", true),
    (
        Format::Squashfs,
        "SquashFS and AppImage do not use passwords",
        true,
    ),
    (
        Format::AppImage,
        "SquashFS and AppImage do not use passwords",
        true,
    ),
];

enum ExecutablePayload {
    SevenZip(u64),
    Nsis(nsis_archive::NsisArchive),
}

enum ContainerPayload {
    Initramfs,
    Squash(Format, u64),
}

#[derive(Clone, Copy)]
struct OpenRequest<'a> {
    path: &'a Path,
    options: ArchiveReadOptions<'a>,
    extraction: bool,
}

impl Archive {
    fn plain(format: Format, reader: impl PlainReader + 'static) -> Self {
        let (_, password_error, skip_special) = PLAIN_PROFILES
            .iter()
            .copied()
            .find(|(candidate, _, _)| *candidate == format)
            .unwrap_or((format, "This archive format does not use passwords", false));
        Self::Plain(PlainArchive {
            format,
            reader: Box::new(reader),
            skip_special,
            password_error,
        })
    }

    fn select_apple_volume(&mut self, volume: Option<usize>) -> Result<()> {
        let Some(volume) = volume else { return Ok(()) };
        match self {
            Self::Dmg(archive) => archive.select_volume(volume),
            Self::LockedDmg => {
                bail!("Enter the DMG password before selecting an Apple image volume")
            }
            _ => bail!("Volume selection is only available for Apple disk images"),
        }
    }

    pub(crate) fn open(
        path: &Path,
        options: ArchiveReadOptions<'_>,
        extraction: bool,
    ) -> Result<(Self, usize, u64)> {
        ensure!(
            (!options.wim_streams && !options.wim_security_enabled()) || cfg!(windows),
            "NTFS stream and ACL extraction requires Windows"
        );
        let (mut archive, volumes, packed_size) = Self::open_inner(OpenRequest {
            path,
            options,
            extraction,
        })?;
        ensure!(
            (options.wim.is_none() && !options.wim_streams && !options.wim_links_or_security())
                || matches!(archive, Self::Wim(_)),
            "These metadata and image options require a WIM archive"
        );
        archive.select_apple_volume(options.apple_volume)?;
        Ok((archive, volumes, packed_size))
    }

    fn open_inner(request: OpenRequest<'_>) -> Result<(Self, usize, u64)> {
        if let Some(archive) = Self::open_special_path(request.path)? {
            return Ok(archive);
        }
        Self::open_detected(ArchiveSource::open(request.path)?, request)
    }

    fn open_detected(
        mut source: ArchiveSource,
        request: OpenRequest<'_>,
    ) -> Result<(Self, usize, u64)> {
        let count = source.volume_count();
        let length = source.length();
        let mut magic = [0; 8];
        if length >= magic.len() as u64 {
            source.read_exact(&mut magic)?;
        } else {
            source
                .read_exact(&mut magic[..6])
                .context("Archive is empty or incomplete")?;
        }
        source.rewind()?;
        if &magic == dmg_encrypted::MAGIC {
            return Self::open_encrypted_dmg(source, request.options.password, count, length);
        }
        let magic = *magic.first_chunk::<6>().expect("six-byte signature prefix");
        if let Some(payload) = Self::executable_payload(&mut source, &magic)? {
            return Self::open_executable(source, payload, request.options.password)
                .map(|archive| (archive, count, length));
        }
        if let Some(container) = Self::container_payload(&mut source, &magic, request.path)? {
            let archive = match container {
                ContainerPayload::Initramfs => {
                    Self::plain(Format::Initramfs, initramfs::Initramfs::open(source))
                }
                ContainerPayload::Squash(format, offset) => {
                    Self::plain(format, squash_image::SquashArchive::open(source, offset)?)
                }
            };
            return Ok((archive, count, length));
        }
        Self::open_by_magic(source, magic, request, (count, length))
    }

    fn open_executable(
        source: ArchiveSource,
        payload: ExecutablePayload,
        password: Option<&[u8]>,
    ) -> Result<Self> {
        match payload {
            ExecutablePayload::SevenZip(offset) => {
                SevenArchive::open(source.skip_prefix(offset)?, password).map(Self::Seven)
            }
            ExecutablePayload::Nsis(archive) => Ok(Self::plain(Format::Nsis, archive)),
        }
    }

    fn open_special_path(path: &Path) -> Result<Option<(Self, usize, u64)>> {
        if let Some((disk, banded, packed_size)) = apple_sparse::open(path)? {
            let format = if banded {
                Format::SparseBundle
            } else {
                Format::SparseImage
            };
            return dmg_image::DmgArchive::from_disk(disk, format)
                .map(|archive| Some((Self::Dmg(archive), 1, packed_size)));
        }
        if let Some((span, count, length)) = zip_span::Span::open(path)? {
            return Self::open_zip(Box::new(span)).map(|archive| Some((archive, count, length)));
        }
        Ok(None)
    }

    fn open_encrypted_dmg(
        source: ArchiveSource,
        password: Option<&[u8]>,
        count: usize,
        length: u64,
    ) -> Result<(Self, usize, u64)> {
        let archive = match password {
            None => Self::LockedDmg,
            Some(password) => {
                let decrypted = dmg_encrypted::open(source, password)?;
                Self::Dmg(dmg_image::DmgArchive::from_decrypted(decrypted)?)
            }
        };
        Ok((archive, count, length))
    }

    fn executable_payload(
        source: &mut ArchiveSource,
        magic: &[u8; 6],
    ) -> Result<Option<ExecutablePayload>> {
        if !magic.starts_with(b"MZ") {
            return Ok(None);
        }
        let payload = match pe_sfx::overlay_start(source)? {
            Some(offset) if pe_sfx::has_7z_payload(source, offset)? => {
                Some(ExecutablePayload::SevenZip(offset))
            }
            Some(offset) => {
                nsis_archive::NsisArchive::probe(source, offset)?.map(ExecutablePayload::Nsis)
            }
            None => None,
        };
        source.rewind()?;
        Ok(payload)
    }

    fn container_payload(
        source: &mut ArchiveSource,
        magic: &[u8; 6],
        path: &Path,
    ) -> Result<Option<ContainerPayload>> {
        if initramfs::Initramfs::detects(source, magic, path)? {
            return Ok(Some(ContainerPayload::Initramfs));
        }
        if magic.starts_with(b"hsqs") || magic.starts_with(b"\x7fELF") {
            return Ok(squash_image::SquashArchive::probe(source)?
                .map(|(format, offset)| ContainerPayload::Squash(format, offset)));
        }
        Ok(None)
    }

    fn open_by_magic(
        source: ArchiveSource,
        magic: [u8; 6],
        request: OpenRequest<'_>,
        (count, length): (usize, u64),
    ) -> Result<(Self, usize, u64)> {
        if magic == *b"MSWIM\0" {
            let (archive, count, length) = wim_image::WimArchive::open(
                source,
                request.path,
                request.options,
                request.extraction,
            )?;
            return Ok((Self::Wim(archive), count, length));
        }
        if magic.starts_with(b"MSCF") {
            let (archive, count, length) = cabinet::CabinetArchive::open(source, request.path)?;
            return Ok((Self::plain(Format::Cabinet, archive), count, length));
        }
        Self::open_standard(source, magic, request).map(|archive| (archive, count, length))
    }

    fn open_standard(
        source: ArchiveSource,
        magic: [u8; 6],
        request: OpenRequest<'_>,
    ) -> Result<Self> {
        match &magic {
            seven::MAGIC => SevenArchive::open(source, request.options.password).map(Self::Seven),
            [b'P', b'K', 3, 4, ..] | [b'P', b'K', 5, 6, ..] => Self::open_zip(Box::new(source)),
            b"Rar!\x1a\x07" => Ok(Self::Rar(rar::RarArchive::new(
                request.path,
                source.volume_count(),
            ))),
            _ => Self::open_package_or_stream(source, magic, request.path),
        }
    }

    fn open_package_or_stream(
        mut source: ArchiveSource,
        magic: [u8; 6],
        path: &Path,
    ) -> Result<Self> {
        match &magic {
            [0xed, 0xab, 0xee, 0xdb, ..] => Ok(Self::plain(
                Format::Rpm,
                rpm_archive::RpmArchive::open(source)?,
            )),
            b"!<arch" if debian::is_debian(&mut source)? => Ok(Self::plain(
                Format::Debian,
                debian::DebianArchive::open(source),
            )),
            b"!<arch" => Ok(Self::plain(
                Format::Ar,
                ar_cpio::Archive::open(source, Format::Ar),
            )),
            _ if ar_cpio::is_cpio(&magic) => Ok(Self::plain(
                Format::Cpio,
                ar_cpio::Archive::open(source, Format::Cpio),
            )),
            _ => Self::open_disk_or_stream(source, magic, path),
        }
    }

    fn open_disk_or_stream(mut source: ArchiveSource, magic: [u8; 6], path: &Path) -> Result<Self> {
        if magic.starts_with(&android_sparse::MAGIC) {
            return Ok(Self::plain(
                Format::AndroidSparse,
                android_sparse::AndroidSparseArchive::open(source, path)?,
            ));
        }
        if let Some(footer) = dmg_image::probe_udif(&mut source)? {
            return dmg_image::DmgArchive::open(source, footer).map(Self::Dmg);
        }
        if iso_image::is_iso(&mut source)? {
            return Ok(Self::plain(
                Format::Iso,
                iso_image::IsoArchive::open(source)?,
            ));
        }
        let archive = streams::StreamArchive::open(source, path, &magic)?;
        Ok(Self::plain(archive.format, archive))
    }

    fn open_zip(source: Box<dyn ReadSeek>) -> Result<Self> {
        let mut zip = ZipArchive::new(source).context(
            "Read ZIP metadata. For numbered archives, check that all volumes are present",
        )?;
        let mut entries = Vec::with_capacity(zip.len());
        let mut protected = false;
        for index in 0..zip.len() {
            let member = zip.by_index_raw(index)?;
            protected |= member.encrypted();
            let kind = archive_member_kind(
                member.unix_mode().unwrap_or(0),
                member.is_dir(),
                member.size(),
            );
            entries.push(Entry {
                name: member.name().context("Read ZIP member name")?.into_owned(),
                size: member.size(),
                kind,
                has_stream: true,
                metadata: MemberMetadata {
                    mtime: member.last_modified().map(MemberTime::Zip),
                    mode: member.unix_mode().map(|mode| mode & 0o777),
                },
            });
        }
        Ok(Self::Zip(zip, entries, protected))
    }

    pub(crate) fn write_members<W: Write + 'static>(
        &mut self,
        password: Option<&[u8]>,
        mut open: impl FnMut(&Entry) -> Result<Option<W>>,
    ) -> Result<usize> {
        let mut visit = |entry: &Entry, member: &mut dyn Read| {
            entry.write_verified(open(entry)?, |output| Ok(io::copy(member, output)?))
        };
        match self {
            Self::Rar(archive) => archive.extract(password, |entry| {
                Ok(match open(entry)? {
                    Some(output) => Box::new(output),
                    None => Box::new(io::sink()),
                })
            }),
            Self::Wim(image) => {
                ensure!(password.is_none(), "WIM images do not use passwords");
                image.write_members(open)
            }
            Self::Seven(archive) => archive.process(visit),
            Self::LockedDmg => bail!("This DMG requires a password"),
            Self::Dmg(archive) => {
                ensure!(
                    archive.encrypted || password.is_none(),
                    "This Apple disk image does not use a password"
                );
                archive.process(visit)
            }
            Self::Zip(archive, entries, _) => {
                Self::process_zip(archive, entries, password, &mut visit)
            }
            Self::Plain(archive) => {
                ensure!(password.is_none(), "{}", archive.password_error);
                archive.reader.process(&mut visit)
            }
        }
    }

    fn process_zip(
        archive: &mut ZipArchive<Box<dyn ReadSeek>>,
        entries: &[Entry],
        password: Option<&[u8]>,
        visit: &mut dyn FnMut(&Entry, &mut dyn Read) -> Result<()>,
    ) -> Result<usize> {
        for (index, entry) in entries.iter().enumerate() {
            let mut member = archive
                .by_index_with_options(index, ZipReadOptions::new().password(password))
                .with_context(|| format!("Read {}", entry.name))?;
            let mut limited = (&mut member).take(entry.size);
            visit(entry, &mut limited)?;
            ensure!(limited.limit() == 0, "Truncated ZIP entry: {}", entry.name);
            ensure!(
                member.read(&mut [0; 1])? == 0,
                "ZIP entry exceeds its declared size: {}",
                entry.name
            );
        }
        Ok(entries.len())
    }
}
