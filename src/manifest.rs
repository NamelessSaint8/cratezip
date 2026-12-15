use crate::{Archive, ArchiveReadOptions, Entry, EntryKind, Selection, safe_path};
use anyhow::{Result, ensure};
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

impl ArchiveManifestEntry {
    fn new(entry: &Entry, hashed: Option<(Sha256, u64)>) -> Self {
        let size = hashed.as_ref().map_or(entry.size, |(_, count)| *count);
        Self {
            name: entry.name.clone(),
            kind: entry.kind,
            size,
            sha256: hashed.map(|(hash, _)| format!("{:x}", hash.finalize())),
            metadata: entry.metadata,
        }
    }
}

#[derive(Clone, Default)]
struct DigestSink(Rc<RefCell<(Sha256, u64)>>);

impl Write for DigestSink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut state = self.0.borrow_mut();
        state.0.update(buf);
        state.1 += buf.len() as u64;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Read and verify the archive before returning hashes for the selected regular files.
pub fn manifest(
    path: &Path,
    options: ArchiveReadOptions<'_>,
    selection: &Selection,
) -> Result<Vec<ArchiveManifestEntry>> {
    let (mut archive, _, _) = Archive::open(path, options.password)?;
    archive.select_apple_volume(options.apple_volume)?;
    let mut rows = Vec::new();
    if let Archive::Rar(archive) = archive {
        let mut pending = Vec::new();
        archive.extract(options.password, |entry| {
            if !selection.matches(&safe_path(&entry.name)?) {
                return Ok(Box::new(io::sink()));
            }
            let digest = (entry.kind == EntryKind::File).then(DigestSink::default);
            let sink: Box<dyn Write> = match &digest {
                Some(digest) => Box::new(digest.clone()),
                None => Box::new(io::sink()),
            };
            pending.push((ArchiveManifestEntry::new(entry, None), digest));
            Ok(sink)
        })?;
        for (mut row, digest) in pending {
            if let Some(digest) = digest {
                let state = digest.0.borrow();
                ensure!(state.1 == row.size, "Wrong extracted size for {}", row.name);
                row.sha256 = Some(format!("{:x}", state.0.clone().finalize()));
            }
            rows.push(row);
        }
    } else {
        archive.process(options.password, |entry, member| {
            if !selection.matches(&safe_path(&entry.name)?) {
                io::copy(member, &mut io::sink())?;
                return Ok(());
            }
            let hashed = if entry.kind == EntryKind::File {
                let mut hash = Sha256::new();
                let count = io::copy(member, &mut hash)?;
                Some((hash, count))
            } else {
                io::copy(member, &mut io::sink())?;
                None
            };
            rows.push(ArchiveManifestEntry::new(entry, hashed));
            Ok(())
        })?;
    }
    ensure!(
        selection.is_empty() || !rows.is_empty(),
        "No archive members match"
    );
    rows.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(rows)
}
