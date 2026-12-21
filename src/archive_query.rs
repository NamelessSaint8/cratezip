use crate::{
    Archive, ArchiveInfo, ArchiveMemberNotFound, ArchiveReadOptions, Entry, Format, Selection,
    safe_path,
};
use anyhow::{Result, ensure};
use std::io;
use std::path::Path;

pub fn inspect(path: &Path) -> Result<ArchiveInfo> {
    inspect_with_password(path, None)
}

pub fn inspect_with_password(path: &Path, password: Option<&[u8]>) -> Result<ArchiveInfo> {
    inspect_with_options(path, ArchiveReadOptions::for_password(password))
}

pub fn inspect_with_options(path: &Path, options: ArchiveReadOptions<'_>) -> Result<ArchiveInfo> {
    let (archive, volumes, packed_size) = Archive::open(path, options, false)?;
    if let Archive::Rar(archive) = archive {
        return archive.inspect(options.password);
    }
    let listing = Listing::from_archive(archive)?;
    Ok(ArchiveInfo {
        format: listing.format,
        volumes,
        packed_size,
        entries: listing.entries,
        password_protected: listing.password_protected,
        apple_volumes: listing.apple_volumes,
    })
}

struct Listing {
    format: Format,
    entries: Vec<Entry>,
    password_protected: bool,
    apple_volumes: Vec<String>,
}

impl Listing {
    fn new(format: Format, entries: Vec<Entry>) -> Self {
        Self {
            format,
            entries,
            password_protected: false,
            apple_volumes: Vec::new(),
        }
    }

    fn protected(mut self, protected: bool) -> Self {
        self.password_protected = protected;
        self
    }

    fn from_archive(archive: Archive) -> Result<Self> {
        Ok(match archive {
            Archive::Seven(archive) => {
                Self::new(Format::SevenZip, archive.entries).protected(archive.protected)
            }
            Archive::Zip(_, entries, protected) => {
                Self::new(Format::Zip, entries).protected(protected)
            }
            Archive::LockedDmg => Self::new(Format::Dmg, Vec::new()).protected(true),
            Archive::Dmg(archive) => Self {
                apple_volumes: archive.volume_names(),
                format: archive.format,
                entries: archive.entries,
                password_protected: archive.encrypted,
            },
            Archive::Cabinet(archive) => Self::new(Format::Cabinet, archive.entries),
            Archive::Squash(archive) => Self::new(archive.format, archive.entries),
            Archive::Iso(archive) => Self::new(Format::Iso, archive.entries),
            Archive::AndroidSparse(archive) => Self::new(Format::AndroidSparse, archive.entries),
            Archive::Wim(archive) => Self::new(Format::Wim, archive.entries),
            other => return Self::read_streamed(other),
        })
    }

    fn read_streamed(mut archive: Archive) -> Result<Self> {
        let format = match &mut archive {
            Archive::Nsis(archive) => return Ok(Self::new(Format::Nsis, archive.inspect()?)),
            Archive::Stream(archive) => return Ok(Self::new(archive.format, archive.inspect()?)),
            Archive::Basic(archive) => archive.format,
            Archive::Debian(_) => Format::Debian,
            Archive::Rpm(_) => Format::Rpm,
            Archive::Initramfs(_) => Format::Initramfs,
            _ => unreachable!(),
        };
        let mut entries = Vec::new();
        archive.process(None, |entry, _| {
            entries.push(Entry {
                name: entry.name.clone(),
                kind: entry.kind,
                size: entry.size,
                has_stream: entry.has_stream,
                metadata: Default::default(),
            });
            Ok(())
        })?;
        Ok(Self::new(format, entries))
    }
}

pub fn inspect_selected(
    path: &Path,
    options: ArchiveReadOptions<'_>,
    selection: &Selection,
) -> Result<ArchiveInfo> {
    let mut info = inspect_with_options(path, options)?;
    if !selection.is_empty() {
        let names_locked = info.password_protected && info.entries.is_empty();
        let mut selected = Vec::new();
        for entry in info.entries {
            if selection.matches(&safe_path(&entry.name)?) {
                selected.push(entry);
            }
        }
        if selected.is_empty() {
            ensure!(
                !names_locked,
                "An archive password is required to select members"
            );
            return Err(ArchiveMemberNotFound("No archive members match".into()).into());
        }
        info.entries = selected;
    }
    Ok(info)
}

pub fn test(path: &Path) -> Result<usize> {
    test_with_password(path, None)
}

/// Verify all entries, optionally decrypting supported formats.
pub fn test_with_password(path: &Path, password: Option<&[u8]>) -> Result<usize> {
    test_with_options(path, ArchiveReadOptions::for_password(password))
}

pub fn test_with_options(path: &Path, options: ArchiveReadOptions<'_>) -> Result<usize> {
    let (mut archive, _, _) = Archive::open(path, options, false)?;
    match archive {
        Archive::Rar(archive) => archive.test(options.password),
        Archive::Wim(mut image) => {
            ensure!(
                options.password.is_none(),
                "WIM images do not use passwords"
            );
            image.test()
        }
        _ => archive.write_members::<io::Sink>(options.password, |_| Ok(None)),
    }
}
