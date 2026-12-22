#[cfg(windows)]
use super::NORMAL_FILE;
use super::{MemberPath, WimWriter, entry, filetime};
use crate::{InputEntry, WimCaptureOptions, wim_image::EditDentry};
use anyhow::{Context, Result, ensure};
use burnout_wim::{ATTRIBUTE_REPARSE_POINT, Dentry, ExtraStream};
use std::{
    fs::{self, File},
    path::Path,
};

struct CaptureSource<'a> {
    item: &'a InputEntry,
    file: Option<File>,
    metadata: fs::Metadata,
}

impl<'a> CaptureSource<'a> {
    fn open(item: &'a InputEntry, capture: WimCaptureOptions) -> Result<Self> {
        let file = if item.symlink && !capture.security {
            None
        } else {
            Some(open_capture_source(
                &item.path,
                item.directory || item.symlink,
                capture.security,
            )?)
        };
        let metadata = match &file {
            Some(file) => file.metadata()?,
            None => item.path.symlink_metadata()?,
        };
        let source = Self {
            item,
            file,
            metadata,
        };
        source.validate_type(capture)?;
        Ok(source)
    }

    fn validate_type(&self, capture: WimCaptureOptions) -> Result<()> {
        let item = self.item;
        let metadata = &self.metadata;
        let matches = if item.symlink {
            capture.symlinks && metadata.is_symlink()
        } else if item.directory {
            metadata.is_dir()
        } else {
            metadata.is_file()
        };
        ensure!(
            matches && (item.symlink || !is_reparse(metadata)),
            "WIM source type changed: {}",
            item.path.display()
        );
        Ok(())
    }

    #[cfg(windows)]
    fn handle(&self) -> Result<&File> {
        self.file.as_ref().context("Missing WIM source handle")
    }
}

impl WimWriter<'_> {
    pub(crate) fn add(
        &mut self,
        destination: MemberPath<'_>,
        item: &InputEntry,
        previous: Option<EditDentry>,
    ) -> Result<()> {
        let MemberPath { image, name } = destination;
        let source = CaptureSource::open(item, self.capture)?;
        ensure!(
            !name.is_empty() || item.directory,
            "A numbered WIM image root must be a directory"
        );
        let mut record = previous.unwrap_or_else(|| {
            if name.is_empty() {
                self.images[image].root.clone()
            } else {
                entry(name.to_owned(), item.directory, 0)
            }
        });
        self.capture_attributes(image, &source, &mut record)?;
        if item.symlink {
            self.capture_symlink(&source, &mut record, name)?;
            return self.images[image].insert_member(record, name);
        }
        #[cfg(windows)]
        if self.capture.streams {
            self.capture_named_streams(&source, &mut record.entry)?;
        }
        if name.is_empty() {
            self.images[image].root = record;
            return Ok(());
        }
        if !item.directory {
            self.capture_file(image, &mut record.entry, source)?;
        }
        self.images[image].insert_member(record, name)
    }

    fn capture_attributes(
        &mut self,
        _image: usize,
        source: &CaptureSource<'_>,
        record: &mut EditDentry,
    ) -> Result<()> {
        let entry = &mut record.entry;
        let metadata = &source.metadata;
        ensure!(
            entry.reparse_tag.is_none() || source.item.symlink,
            "Replacing a WIM reparse point is unsupported"
        );
        if entry.creation_time == 0 {
            entry.creation_time = metadata.created().ok().map_or(0, filetime);
        }
        entry.last_access_time = metadata.accessed().ok().map_or(0, filetime);
        entry.last_write_time = metadata.modified().ok().map_or(0, filetime);
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            const PORTABLE_ATTRIBUTES: u32 = 0x0000_2027; // Read-only, hidden, system, archive, not content indexed.
            entry.attributes |= metadata.file_attributes() & PORTABLE_ATTRIBUTES;
            if entry.attributes != NORMAL_FILE {
                entry.attributes &= !NORMAL_FILE;
            }
            if self.capture.security {
                let descriptor = crate::wim_native::capture_security(source.handle()?)?;
                entry.security_id = Some(self.images[_image].intern_security(&descriptor)?);
            }
        }
        #[cfg(unix)]
        if self.capture.unix_data {
            capture_unix_tag(metadata, &mut record.extra.tagged)?;
        }
        Ok(())
    }

    fn capture_symlink(
        &mut self,
        source: &CaptureSource<'_>,
        record: &mut EditDentry,
        name: &str,
    ) -> Result<()> {
        let data = crate::wim_links::encode(Path::new(name), &fs::read_link(&source.item.path)?)?;
        let entry = &mut record.entry;
        entry.attributes = ATTRIBUTE_REPARSE_POINT;
        entry.reparse_tag = Some(crate::wim_links::SYMLINK_TAG);
        record.extra.reparse_tail = [0; 4];
        entry.hard_link_group = 0;
        entry.streams.clear();
        entry.hash = self.store_file(data.as_slice(), data.len() as u64)?;
        Ok(())
    }

    #[cfg(windows)]
    fn capture_named_streams(
        &mut self,
        source: &CaptureSource<'_>,
        entry: &mut Dentry,
    ) -> Result<()> {
        entry.streams.clear();
        if source.item.directory {
            entry.hash = [0; 20];
        }
        let identity = crate::wim_native::source_identity(source.handle()?)?.0;
        for (name, bytes) in crate::wim_native::named_streams(&source.item.path)? {
            let path = crate::archive_paths::stream_path(&source.item.path, &name)?;
            let stream = open_capture_source(Path::new(&path), false, false)?;
            ensure!(
                crate::wim_native::source_identity(&stream)?.0 == identity,
                "WIM named stream source changed during capture"
            );
            entry.streams.push(ExtraStream {
                name,
                hash: self.store_file(stream, bytes)?,
            });
        }
        Ok(())
    }

    fn capture_file(
        &mut self,
        image: usize,
        entry: &mut Dentry,
        source: CaptureSource<'_>,
    ) -> Result<()> {
        let file = source.file.context("Missing WIM source handle")?;
        entry.hard_link_group = 0;
        let hard_link = if self.capture.hard_links {
            capture_link_identity(&file, &source.metadata)?
        } else {
            None
        };
        let hash = self.store_file(file, source.item.size)?;
        entry.streams.retain(|stream| !stream.name.is_empty());
        entry.hash = if entry.streams.is_empty() {
            hash
        } else {
            entry.streams.insert(
                0,
                ExtraStream {
                    name: String::new(),
                    hash,
                },
            );
            [0; 20]
        };
        if let Some(identity) = hard_link {
            entry.hard_link_group =
                self.images[image].capture_link(identity, hash, &entry.streams)?;
        }
        Ok(())
    }
}

#[cfg(windows)]
fn open_capture_source(path: &Path, directory: bool, security: bool) -> Result<File> {
    Ok(crate::wim_native::open_source(path, directory, security)?)
}

#[cfg(any(target_vendor = "apple", target_os = "linux", target_os = "android"))]
fn open_capture_source(path: &Path, _directory: bool, _security: bool) -> Result<File> {
    use rustix::fs::{Mode, OFlags};
    Ok(rustix::fs::open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?
    .into())
}

#[cfg(not(any(
    windows,
    target_vendor = "apple",
    target_os = "linux",
    target_os = "android"
)))]
fn open_capture_source(path: &Path, _directory: bool, _security: bool) -> Result<File> {
    Ok(File::open(path)?)
}

#[cfg(windows)]
fn is_reparse(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    metadata.file_attributes() & ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_reparse(metadata: &fs::Metadata) -> bool {
    metadata.is_symlink()
}

fn capture_link_identity(_file: &File, _metadata: &fs::Metadata) -> Result<Option<(u64, u64)>> {
    #[cfg(windows)]
    let (identity, count) = crate::wim_native::source_identity(_file)?;
    #[cfg(unix)]
    let (identity, count) = {
        use std::os::unix::fs::MetadataExt;
        ((_metadata.dev(), _metadata.ino()), _metadata.nlink())
    };
    #[cfg(not(any(windows, unix)))]
    let (identity, count) = ((0, 0), 0);
    Ok((count > 1).then_some(identity))
}

#[cfg(unix)]
fn capture_unix_tag(metadata: &fs::Metadata, tagged: &mut Vec<u8>) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    const UNIX_DATA: u32 = 0x337d_d873;
    let mut output = Vec::with_capacity(tagged.len() + 24);
    let mut remaining = tagged.as_slice();
    while !remaining.is_empty() {
        let header = remaining
            .get(..8)
            .context("Incomplete WIM tagged metadata")?;
        let tag = u32::from_le_bytes(header[..4].try_into().unwrap());
        let length = u32::from_le_bytes(header[4..].try_into().unwrap()) as usize;
        let total = 8 + length.next_multiple_of(8);
        let record = remaining
            .get(..total)
            .context("Invalid WIM tagged metadata length")?;
        if tag != UNIX_DATA {
            output.extend_from_slice(record);
        }
        remaining = &remaining[total..];
    }
    for value in [
        UNIX_DATA,
        16,
        metadata.uid(),
        metadata.gid(),
        metadata.mode(),
        u32::try_from(metadata.rdev())?,
    ] {
        output.extend_from_slice(&value.to_le_bytes());
    }
    *tagged = output;
    Ok(())
}
