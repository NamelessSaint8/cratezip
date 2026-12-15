use anyhow::{Context, Result, ensure};
use atlas_fs_core::io::{block::BlockSource, file::FileSource};
use std::{path::Path, sync::Arc};

#[cfg(windows)]
#[path = "apple_sparse/windows.rs"]
mod windows;

/// Return (decoded disk, is a banded bundle, physical bytes if known).
pub(super) fn open(path: &Path) -> Result<Option<(Arc<dyn BlockSource>, bool, u64)>> {
    let extension = path.extension().and_then(|v| v.to_str()).unwrap_or("");
    if extension.eq_ignore_ascii_case("sparsebundle") {
        #[cfg(any(
            target_vendor = "apple",
            target_os = "linux",
            target_os = "android",
            windows
        ))]
        return Ok(Some((Arc::new(bundle::Bundle::open(path)?), true, 0)));
        #[cfg(not(any(
            target_vendor = "apple",
            target_os = "linux",
            target_os = "android",
            windows
        )))]
        anyhow::bail!("Apple sparse bundles are not supported on this platform");
    }
    if !extension.eq_ignore_ascii_case("sparseimage") {
        return Ok(None);
    }
    let metadata = std::fs::metadata(path)?;
    ensure!(
        metadata.is_file(),
        "An Apple sparse image must be a regular file"
    );
    let file = Arc::new(FileSource::open(path).context("Open Apple sparse image")?);
    let disk = atlas_sparsebundle::sparseimage::SparseImageSource::new(file)
        .context("Read Apple sparse image")?;
    Ok(Some((Arc::new(disk), false, metadata.len())))
}

#[cfg(any(
    target_vendor = "apple",
    target_os = "linux",
    target_os = "android",
    windows
))]
mod bundle {
    #[cfg(windows)]
    use super::windows::{directory, read_exact_at, regular, root};
    use super::*;
    use atlas_fs_core::{
        error::{Error, IoContext, Result as BlockResult},
        io::block::check_range,
    };
    use std::{fs::File, io::Read};
    #[cfg(not(windows))]
    use unix::{directory, read_exact_at, regular, root};

    const MAX_PLIST: u64 = 1 << 20;

    pub(super) struct Bundle {
        bands: File,
        band_size: u64,
        len: u64,
    }

    #[cfg(not(windows))]
    mod unix {
        use super::*;
        use rustix::fs::{CWD, Mode, OFlags, openat};
        use std::io;
        use std::os::unix::{
            fs::{FileExt, MetadataExt},
            io::AsFd,
        };

        pub(super) fn root(path: &Path) -> io::Result<File> {
            open_directory(CWD, path)
        }

        pub(super) fn directory(parent: &File, name: &str) -> io::Result<File> {
            open_directory(parent, Path::new(name))
        }

        pub(super) fn read_exact_at(file: &File, out: &mut [u8], offset: u64) -> io::Result<()> {
            file.read_exact_at(out, offset)
        }
        fn open_directory(parent: impl AsFd, path: &Path) -> io::Result<File> {
            let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::DIRECTORY | OFlags::CLOEXEC;
            Ok(openat(parent, path, flags, Mode::empty())?.into())
        }

        /// Use a stable directory descriptor and a single child name. NOFOLLOW
        /// rejects symlinks at open; NONBLOCK avoids blocking on a malicious FIFO.
        pub(super) fn regular(parent: &File, name: &str) -> io::Result<Option<File>> {
            let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
            let file: File = match openat(parent, name, flags, Mode::empty()) {
                Ok(fd) => fd.into(),
                Err(rustix::io::Errno::NOENT) => return Ok(None),
                Err(e) => return Err(e.into()),
            };
            let meta = file.metadata()?;
            if !meta.is_file() || meta.nlink() != 1 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Sparse-bundle member is not a private regular file",
                ));
            }
            Ok(Some(file))
        }
    }

    impl Bundle {
        pub(super) fn open(path: &Path) -> Result<Self> {
            let root = root(path).context("Open Apple sparse bundle directory")?;
            if let Some(token) = regular(&root, "token").context("Read sparse bundle token")? {
                ensure!(
                    token.metadata()?.len() == 0,
                    "Encrypted Apple sparse bundles are not supported"
                );
            }
            let info = match regular(&root, "Info.plist")? {
                Some(file) => file,
                None => regular(&root, "Info.bckup")?
                    .context("Missing Apple sparse bundle property list")?,
            };
            let mut xml = Vec::new();
            info.take(MAX_PLIST + 1).read_to_end(&mut xml)?;
            ensure!(
                xml.len() as u64 <= MAX_PLIST,
                "Apple sparse bundle property list exceeds limit"
            );
            let plist =
                atlas_dmg::plist::parse(&xml).context("Parse Apple sparse bundle property list")?;
            let kind = plist.get("diskimage-bundle-type").and_then(|x| x.as_str());
            ensure!(
                kind == Some("com.apple.diskimage.sparsebundle"),
                "Unsupported Apple disk-image bundle type"
            );
            let value = |key: &str| {
                plist
                    .get(key)
                    .and_then(|x| x.as_u64())
                    .with_context(|| format!("Missing or invalid Apple sparse bundle {key}"))
            };
            ensure!(
                value("bundle-backingstore-version")? == 1,
                "Unsupported Apple sparse bundle backing-store version"
            );
            let band_size = value("band-size")?;
            ensure!(
                (512..=1 << 30).contains(&band_size) && band_size.is_multiple_of(512),
                "Invalid Apple sparse bundle band size"
            );
            let len = value("size")?;
            ensure!(
                len != 0 && len <= 1 << 40 && len.is_multiple_of(512),
                "Invalid Apple sparse bundle disk size"
            );
            let bands =
                directory(&root, "bands").context("Open Apple sparse bundle band directory")?;
            Ok(Self {
                bands,
                band_size,
                len,
            })
        }
    }

    impl BlockSource for Bundle {
        fn len(&self) -> u64 {
            self.len
        }
        fn sector_size(&self) -> u32 {
            512
        }

        fn read_at(&self, offset: u64, mut buf: &mut [u8]) -> BlockResult<()> {
            check_range(offset, buf.len(), self.len)?;
            let mut position = offset;
            while !buf.is_empty() {
                let index = position / self.band_size;
                let within = position % self.band_size;
                let count = (self.band_size - within).min(buf.len() as u64) as usize;
                let (chunk, tail) = buf.split_at_mut(count);
                let map_err = |err| {
                    Error::io(
                        IoContext::Read {
                            offset: position,
                            len: count as u64,
                        },
                        err,
                    )
                };
                chunk.fill(0);
                if let Some(file) = regular(&self.bands, &format!("{index:x}")).map_err(map_err)? {
                    let size = file.metadata().map_err(map_err)?.len();
                    if size > self.band_size {
                        return Err(Error::unsupported("oversized Apple sparse bundle band"));
                    }
                    let available = size.saturating_sub(within).min(count as u64) as usize;
                    read_exact_at(&file, &mut chunk[..available], within).map_err(map_err)?;
                }
                position += count as u64;
                buf = tail;
            }
            Ok(())
        }
    }
}
