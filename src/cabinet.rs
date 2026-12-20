use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

use crate::{ArchiveSource, Entry, split::parent_dir};
use anyhow::{Context, Result, ensure};
mod part;
mod stream;

use part::{Folder, Part, Tables};
use stream::FolderStream;

const FRAME: usize = 32 * 1024;
const PACKED_LIMIT: usize = FRAME + 6144;
const WORK_LIMIT: u64 = 32 << 30;
const BLOCK_LIMIT: usize = 1_000_000;
const MEMBER_LIMIT: usize = 262_144;
const PART_LIMIT: usize = 256;
const FROM_PREVIOUS: u16 = 0xfffd;
const TO_NEXT: u16 = 0xfffe;
const BOTH: u16 = 0xffff;

pub(crate) struct CabinetArchive {
    parts: Vec<ArchiveSource>,
    folders: Vec<Folder>,
    pub(super) entries: Vec<Entry>,
}

impl CabinetArchive {
    pub(crate) fn open(source: ArchiveSource, path: &Path) -> Result<(Self, usize, u64)> {
        let set = CabinetSet::open(source, path)?;
        let volume_count = set.parts.len().max(set.physical);
        let packed = set.parts.iter().map(|(_, part)| part.source.length()).sum();
        let mut archive = Self {
            parts: Vec::with_capacity(set.parts.len()),
            folders: Vec::new(),
            entries: Vec::new(),
        };
        for (_, part) in set.parts {
            archive.add_part(part)?;
        }
        archive.collect_entries()?;
        Ok((archive, volume_count, packed))
    }

    fn add_part(&mut self, mut part: Part) -> Result<()> {
        for block in part
            .folders
            .iter_mut()
            .flat_map(|folder| &mut folder.blocks)
        {
            block.part = self.parts.len();
        }
        let left = self.folders.last_mut();
        let continued = left.as_ref().is_some_and(|folder| to_next(folder));
        ensure!(
            continued == part.folders.first().is_some_and(from_previous),
            "CAB folder continuation does not match"
        );
        if continued {
            merge(
                left.context("Missing preceding CAB folder")?,
                part.folders.remove(0),
            )?;
        }
        self.folders.extend(part.folders);
        self.parts.push(part.source);
        Ok(())
    }

    fn collect_entries(&mut self) -> Result<()> {
        let mut names = HashSet::new();
        let mut work = 0;
        for folder in &mut self.folders {
            ensure!(
                folder.members.iter().all(|member| member.continuation == 0),
                "Incomplete CAB folder"
            );
            let capacity = folder.validate_frames()?;
            work += capacity;
            folder.members.sort_by_key(|member| member.offset);
            let mut position = 0;
            for member in &folder.members {
                let end = member.offset + member.size;
                ensure!(end <= capacity, "CAB member extends past its folder");
                if member.offset < position && member.size != 0 {
                    work += position;
                }
                position = end;
                ensure!(work <= WORK_LIMIT, "CAB decode-work limit exceeded");
                ensure!(
                    names.insert(member.name.replace('\\', "/").to_ascii_lowercase()),
                    "Duplicate CAB entry: {:?}",
                    member.name
                );
                self.entries.push(member.entry());
            }
        }
        Ok(())
    }

    pub(crate) fn process(
        &mut self,
        mut visit: impl FnMut(&Entry, &mut dyn Read) -> Result<()>,
    ) -> Result<usize> {
        for folder in &self.folders {
            let mut stream = FolderStream::new(&mut self.parts, folder)?;
            for member in &folder.members {
                let entry = member.entry();
                if member.size == 0 {
                    visit(&entry, &mut io::empty())?;
                    continue;
                }
                if stream.position > member.offset {
                    stream = FolderStream::new(stream.parts, folder)?;
                }
                let skip = member.offset - stream.position;
                ensure!(
                    io::copy(&mut (&mut stream).take(skip), &mut io::sink())? == skip,
                    "Truncated CAB folder"
                );
                let mut limited = (&mut stream).take(member.size);
                visit(&entry, &mut limited)?;
                ensure!(
                    limited.limit() == 0,
                    "Truncated CAB entry: {:?}",
                    member.name
                );
            }
            io::copy(&mut stream, &mut io::sink())?;
        }
        Ok(self.entries.len())
    }
}

struct CabinetSet {
    parts: VecDeque<(PathBuf, Part)>,
    paths: HashSet<PathBuf>,
    tables: Tables,
    physical: usize,
}

impl CabinetSet {
    fn open(source: ArchiveSource, path: &Path) -> Result<Self> {
        let physical = source.volume_count();
        let mut tables = Tables::default();
        let selected = Part::read(source, &mut tables).context("Validate CAB layout")?;
        let mut set = Self {
            parts: VecDeque::from([(path.to_owned(), selected)]),
            paths: HashSet::from([fs::canonicalize(path)?]),
            tables,
            physical,
        };
        set.follow(true)?;
        set.follow(false)?;
        ensure!(set.parts[0].1.index == 0, "Missing initial CAB volume");
        Ok(set)
    }

    fn follow(&mut self, previous: bool) -> Result<()> {
        loop {
            let (current, link) = if previous {
                let current = &self.parts[0];
                (current, &current.1.previous)
            } else {
                let current = &self.parts[self.parts.len() - 1];
                (current, &current.1.next)
            };
            let Some(link) = link else { return Ok(()) };
            ensure!(
                self.physical == 1,
                "Cannot combine native CAB and byte-split volumes"
            );
            ensure!(
                self.parts.len() < PART_LIMIT,
                "CAB set exceeds the volume limit"
            );
            let path = neighbor(parent_dir(&current.0), link)?;
            ensure!(
                self.paths.insert(fs::canonicalize(&path)?),
                "Cyclic CAB set"
            );
            let part = Part::read(ArchiveSource::open(&path)?, &mut self.tables)?;
            let next = (path, part);
            if previous {
                verify_link(&next, current)?;
                self.parts.push_front(next);
            } else {
                verify_link(current, &next)?;
                self.parts.push_back(next);
            }
        }
    }
}

fn verify_link(left: &(PathBuf, Part), right: &(PathBuf, Part)) -> Result<()> {
    ensure!(
        left.1.id == right.1.id
            && left.1.index.checked_add(1) == Some(right.1.index)
            && names_file(left.1.next.as_deref(), &right.0)
            && names_file(right.1.previous.as_deref(), &left.0),
        "CAB neighbor does not belong to the selected set"
    );
    Ok(())
}

fn from_previous(folder: &Folder) -> bool {
    folder
        .members
        .iter()
        .any(|member| matches!(member.continuation, FROM_PREVIOUS | BOTH))
}

fn to_next(folder: &Folder) -> bool {
    folder
        .members
        .iter()
        .any(|member| matches!(member.continuation, TO_NEXT | BOTH))
}

fn merge(left: &mut Folder, right: Folder) -> Result<()> {
    ensure!(
        left.method == right.method,
        "CAB folder compression changed between volumes"
    );
    let mut pending: BTreeMap<_, _> = left
        .members
        .iter_mut()
        .filter(|member| matches!(member.continuation, TO_NEXT | BOTH))
        .map(|member| (member.name.clone(), member))
        .collect();
    let mut new_members = Vec::new();
    for mut member in right.members {
        if matches!(member.continuation, FROM_PREVIOUS | BOTH) {
            let left = pending
                .remove(&member.name)
                .context("Missing continued CAB member")?;
            let continuation = if member.continuation == BOTH {
                TO_NEXT
            } else {
                0
            };
            member.continuation = left.continuation;
            ensure!(
                *left == member,
                "Continued CAB member metadata does not match"
            );
            left.continuation = continuation;
        } else {
            new_members.push(member);
        }
    }
    ensure!(pending.is_empty(), "Incomplete CAB member continuation");
    left.members.extend(new_members);
    left.blocks.extend(right.blocks);
    Ok(())
}

fn names_file(name: Option<&str>, path: &Path) -> bool {
    name.zip(path.file_name().and_then(|name| name.to_str()))
        .is_some_and(|(actual, expected)| actual.eq_ignore_ascii_case(expected))
}

fn neighbor(directory: &Path, name: &str) -> Result<PathBuf> {
    let mut found = None;
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if names_file(Some(name), &entry.path()) {
            ensure!(
                entry.file_type()?.is_file() && found.is_none(),
                "Invalid or ambiguous CAB volume {name:?}"
            );
            found = Some(entry.path());
        }
    }
    found.with_context(|| format!("Missing CAB volume {name:?}"))
}
