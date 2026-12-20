use crate::{Archive, ArchiveReadOptions, EntryKind, Selection, safe_path, streams};
use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    fmt,
    io::{self, Write},
    path::Path,
    rc::Rc,
};

#[derive(Clone, Copy, Debug)]
pub enum MemberTime {
    Unix(i64),
    Zip(zip::DateTime),
}

impl fmt::Display for MemberTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unix(seconds) => write!(f, "unix:{seconds}"),
            Self::Zip(date) => write!(f, "zip-local:{date}"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct MemberMetadata {
    pub mtime: Option<MemberTime>,
    pub mode: Option<u32>,
}

pub struct ArchiveManifestEntry {
    pub name: String,
    pub kind: EntryKind,
    pub size: u64,
    pub sha256: Option<String>,
    pub metadata: MemberMetadata,
}

struct DigestSink {
    rows: Rc<RefCell<Vec<ArchiveManifestEntry>>>,
    index: usize,
    hash: Sha256,
    count: u64,
}

impl Write for DigestSink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.hash.update(buf);
        self.count += buf.len() as u64;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        // Both reader paths finish each file writer before advancing the manifest.
        let mut rows = self.rows.borrow_mut();
        let row = &mut rows[self.index];
        if row.size != streams::STREAM_LENGTH && self.count != row.size {
            return Err(io::Error::other(format!(
                "Wrong extracted size for {}",
                row.name
            )));
        }
        row.size = self.count;
        row.sha256 = Some(format!("{:x}", self.hash.clone().finalize()));
        Ok(())
    }
}

/// Read and verify the archive before returning hashes for the selected regular files.
pub fn manifest(
    path: &Path,
    options: ArchiveReadOptions<'_>,
    selection: &Selection,
) -> Result<Vec<ArchiveManifestEntry>> {
    let (mut archive, _, _) = Archive::open(path, options, false)?;
    let rows = Rc::new(RefCell::new(Vec::new()));
    archive.write_members(options.password, |entry| {
        if !selection.matches(&safe_path(&entry.name)?) {
            return Ok(None);
        }
        let mut entries = rows.borrow_mut();
        let index = entries.len();
        entries.push(ArchiveManifestEntry {
            name: entry.name.clone(),
            kind: entry.kind,
            size: entry.size,
            sha256: None,
            metadata: entry.metadata,
        });
        Ok((entry.kind == EntryKind::File).then(|| DigestSink {
            rows: Rc::clone(&rows),
            index,
            hash: Sha256::new(),
            count: 0,
        }))
    })?;
    let mut rows = Rc::into_inner(rows)
        .context("Manifest writers are still open")?
        .into_inner();
    if !selection.is_empty() && rows.is_empty() {
        return Err(crate::ArchiveMemberNotFound("No archive members match".into()).into());
    }
    rows.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(rows)
}
