use crate::seven::SevenArchive;
use crate::{
    ArchiveReadOptions, Entry, Format, MemberMetadata, MemberTime, android_sparse, apple_sparse,
    ar_cpio, archive_member_kind, cabinet, debian, dmg_encrypted, dmg_image, initramfs, iso_image,
    nsis_archive, pe_sfx, rar, rpm_archive, seven, split::ArchiveSource, squash_image, streams,
    wim_image, zip_span,
};
use anyhow::{Context, Result, bail, ensure};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use zip::{ZipArchive, ZipReadOptions};

pub(crate) trait ReadSeek: Read + Seek {}
impl<T: Read + Seek> ReadSeek for T {}

pub(crate) enum Archive {
    Seven(SevenArchive<ArchiveSource>),
    Zip(ZipArchive<Box<dyn ReadSeek>>, Vec<Entry>, bool),
    Basic(ar_cpio::Archive),
    Cabinet(cabinet::CabinetArchive),
    Iso(iso_image::IsoArchive),
    AndroidSparse(android_sparse::AndroidSparseArchive),
    Nsis(nsis_archive::NsisArchive),
    Wim(wim_image::WimArchive),
    Dmg(dmg_image::DmgArchive),
    LockedDmg,
    Rpm(rpm_archive::RpmArchive),
    Initramfs(initramfs::Initramfs),
    Debian(debian::DebianArchive),
    Squash(squash_image::SquashArchive),
    Stream(streams::StreamArchive),
    Rar(rar::RarArchive),
}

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
            (options.wim.is_none()
                && !options.wim_streams
                && !options.wim_links
                && !options.wim_security_enabled())
                || matches!(archive, Self::Wim(_)),
            "These metadata and image options require a WIM archive"
        );
        archive.select_apple_volume(options.apple_volume)?;
        Ok((archive, volumes, packed_size))
    }

    fn open_inner(request: OpenRequest<'_>) -> Result<(Self, usize, u64)> {
        let path = request.path;
        let password = request.options.password;
        if let Some(archive) = Self::open_apple_sparse(path)? {
            return Ok(archive);
        }
        if let Some(archive) = Self::open_spanned_zip(path)? {
            return Ok(archive);
        }
        let mut source = ArchiveSource::open(path)?;
        if dmg_encrypted::detects(&mut source)? {
            let count = source.volume_count();
            let length = source.length();
            return Self::open_encrypted_dmg(source, password, count, length);
        }
        Self::open_detected(source, request)
    }

    fn open_detected(
        mut source: ArchiveSource,
        request: OpenRequest<'_>,
    ) -> Result<(Self, usize, u64)> {
        let count = source.volume_count();
        let length = source.length();
        let mut magic = [0; 6];
        source
            .read_exact(&mut magic)
            .context("Archive is empty or incomplete")?;
        source.seek(SeekFrom::Start(0))?;
        if let Some(payload) = Self::executable_payload(&mut source, &magic)? {
            return Ok((
                Self::open_executable(source, payload, request.options.password)?,
                count,
                length,
            ));
        }
        if let Some(container) = Self::container_payload(&mut source, &magic, request.path)? {
            let archive = match container {
                ContainerPayload::Initramfs => Self::Initramfs(initramfs::Initramfs::open(source)),
                ContainerPayload::Squash(format, offset) => {
                    Self::Squash(squash_image::SquashArchive::open(source, format, offset)?)
                }
            };
            return Ok((archive, count, length));
        }
        Self::open_by_magic(source, magic, request)
    }

    fn open_executable(
        source: ArchiveSource,
        payload: ExecutablePayload,
        password: Option<&[u8]>,
    ) -> Result<Self> {
        match payload {
            ExecutablePayload::SevenZip(offset) => Ok(Self::Seven(SevenArchive::open(
                source.skip_prefix(offset)?,
                password,
            )?)),
            ExecutablePayload::Nsis(archive) => Ok(Self::Nsis(archive)),
        }
    }

    fn open_apple_sparse(path: &Path) -> Result<Option<(Self, usize, u64)>> {
        let Some((disk, banded, packed_size)) = apple_sparse::open(path)? else {
            return Ok(None);
        };
        let format = if banded {
            Format::SparseBundle
        } else {
            Format::SparseImage
        };
        Ok(Some((
            Self::Dmg(dmg_image::DmgArchive::from_disk(disk, format)?),
            1,
            packed_size,
        )))
    }

    fn open_spanned_zip(path: &Path) -> Result<Option<(Self, usize, u64)>> {
        let Some((span, count, length)) = zip_span::Span::open(path)? else {
            return Ok(None);
        };
        Ok(Some((Self::open_zip(Box::new(span))?, count, length)))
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
        source.seek(SeekFrom::Start(0))?;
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
    ) -> Result<(Self, usize, u64)> {
        let count = source.volume_count();
        let length = source.length();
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
            return Ok((Self::Cabinet(archive), count, length));
        }
        Ok((Self::open_standard(source, magic, request)?, count, length))
    }

    fn open_standard(
        source: ArchiveSource,
        magic: [u8; 6],
        request: OpenRequest<'_>,
    ) -> Result<Self> {
        Ok(match &magic {
            seven::MAGIC => Self::Seven(SevenArchive::open(source, request.options.password)?),
            [b'P', b'K', 3, 4, ..] | [b'P', b'K', 5, 6, ..] => Self::open_zip(Box::new(source))?,
            b"Rar!\x1a\x07" => Self::Rar(rar::RarArchive::new(request.path, source.volume_count())),
            _ => Self::open_package_or_stream(source, magic, request.path)?,
        })
    }

    fn open_package_or_stream(
        mut source: ArchiveSource,
        magic: [u8; 6],
        path: &Path,
    ) -> Result<Self> {
        Ok(match &magic {
            [0xed, 0xab, 0xee, 0xdb, ..] => Self::Rpm(rpm_archive::RpmArchive::open(source)?),
            b"!<arch" if debian::is_debian(&mut source)? => {
                Self::Debian(debian::DebianArchive::open(source))
            }
            b"!<arch" => Self::Basic(ar_cpio::Archive::open(source, Format::Ar)),
            _ if ar_cpio::is_cpio(&magic) => {
                Self::Basic(ar_cpio::Archive::open(source, Format::Cpio))
            }
            _ => Self::open_disk_or_stream(source, magic, path)?,
        })
    }

    fn open_disk_or_stream(mut source: ArchiveSource, magic: [u8; 6], path: &Path) -> Result<Self> {
        if magic.starts_with(&android_sparse::MAGIC) {
            return Ok(Self::AndroidSparse(
                android_sparse::AndroidSparseArchive::open(source, path)?,
            ));
        }
        if dmg_image::detects(&mut source)? {
            return Ok(Self::Dmg(dmg_image::DmgArchive::open(source)?));
        }
        if iso_image::is_iso(&mut source)? {
            return Ok(Self::Iso(iso_image::IsoArchive::open(source)?));
        }
        Ok(Self::Stream(streams::StreamArchive::open(
            source, path, &magic,
        )?))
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

    pub(crate) fn process(
        &mut self,
        password: Option<&[u8]>,
        mut visit: impl FnMut(&Entry, &mut dyn Read) -> Result<()>,
    ) -> Result<usize> {
        match self {
            Self::Rar(_) => unreachable!(),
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
            _ => self.process_unencrypted(password, visit),
        }
    }

    fn process_unencrypted(
        &mut self,
        password: Option<&[u8]>,
        visit: impl FnMut(&Entry, &mut dyn Read) -> Result<()>,
    ) -> Result<usize> {
        if password.is_some() {
            bail!("{}", self.no_password_message());
        }
        match self {
            Self::Stream(stream) => stream.process(visit),
            Self::Basic(archive) => archive.process(visit),
            Self::Cabinet(archive) => archive.process(visit),
            Self::Iso(archive) => archive.process(visit),
            Self::AndroidSparse(archive) => archive.process(visit),
            Self::Rpm(archive) => archive.process(visit),
            Self::Nsis(archive) => archive.process(visit),
            Self::Wim(archive) => archive.process(visit),
            Self::Initramfs(archive) => archive.process(visit),
            Self::Debian(archive) => archive.process(visit),
            Self::Squash(archive) => archive.process(visit),
            _ => unreachable!(),
        }
    }

    fn no_password_message(&self) -> &'static str {
        match self {
            Self::Stream(_) | Self::Basic(_) => "This archive format does not use passwords",
            Self::Cabinet(_) => "CAB does not use passwords",
            Self::Iso(_) => "ISO9660 does not use passwords",
            Self::AndroidSparse(_) => "Android sparse images do not use passwords",
            Self::Rpm(_) => "RPM does not use passwords",
            Self::Nsis(_) => "NSIS installers do not use passwords",
            Self::Wim(_) => "WIM images do not use passwords",
            Self::Initramfs(_) => "Initramfs does not use passwords",
            Self::Debian(_) => "Debian packages do not use passwords",
            Self::Squash(_) => "SquashFS and AppImage do not use passwords",
            _ => unreachable!(),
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
