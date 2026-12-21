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
    listing(archive, volumes, packed_size)
}

fn listing(archive: Archive, volumes: usize, packed_size: u64) -> Result<ArchiveInfo> {
    let plain = |format, entries| ArchiveInfo {
        format,
        volumes,
        packed_size,
        entries,
        password_protected: false,
        apple_volumes: Vec::new(),
    };
    Ok(match archive {
        Archive::Seven(archive) => ArchiveInfo {
            password_protected: archive.protected,
            ..plain(Format::SevenZip, archive.entries)
        },
        Archive::Zip(_, entries, protected) => ArchiveInfo {
            password_protected: protected,
            ..plain(Format::Zip, entries)
        },
        Archive::LockedDmg => ArchiveInfo {
            password_protected: true,
            ..plain(Format::Dmg, Vec::new())
        },
        Archive::Dmg(archive) => ArchiveInfo {
            apple_volumes: archive.volume_names(),
            password_protected: archive.encrypted,
            ..plain(archive.format, archive.entries)
        },
        Archive::Cabinet(archive) => plain(Format::Cabinet, archive.entries),
        Archive::Squash(archive) => plain(archive.format, archive.entries),
        Archive::Iso(archive) => plain(Format::Iso, archive.entries),
        Archive::AndroidSparse(archive) => plain(Format::AndroidSparse, archive.entries),
        Archive::Wim(archive) => plain(Format::Wim, archive.entries),
        other => {
            let (format, entries) = read_streamed(other)?;
            plain(format, entries)
        }
    })
}

fn read_streamed(mut archive: Archive) -> Result<(Format, Vec<Entry>)> {
    let format = match &mut archive {
        Archive::Nsis(archive) => return Ok((Format::Nsis, archive.inspect()?)),
        Archive::Stream(archive) => return Ok((archive.format, archive.inspect()?)),
        Archive::Basic(archive) => archive.format,
        Archive::Debian(_) => Format::Debian,
        Archive::Rpm(_) => Format::Rpm,
        Archive::Initramfs(_) => Format::Initramfs,
        _ => unreachable!(),
    };
    let mut entries = Vec::new();
    archive.process(None, |entry, _| {
        entries.push(entry.listed(entry.size, Default::default()));
        Ok(())
    })?;
    Ok((format, entries))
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
