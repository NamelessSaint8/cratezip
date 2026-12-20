use super::abi::PanelItem;
use super::callback::{text, wide};
use anyhow::{Result, ensure};
use cratezip::{ArchiveReadOptions, EntryKind, Selection};
use std::{collections::BTreeMap, fs, path::PathBuf};

pub(super) const DIRECTORY: usize = 0x10;
pub(super) const NORMAL_FILE: usize = 0x80;

pub(super) struct Panel {
    path: PathBuf,
    pub(super) host: Vec<u16>,
    current: String,
    pub(super) current_wide: Vec<u16>,
    items: BTreeMap<String, Item>,
}

#[derive(Clone, Copy)]
struct Item {
    directory: bool,
    size: u64,
}

pub(super) struct Listing {
    _names: Vec<Vec<u16>>,
    pub(super) rows: Box<[PanelItem]>,
}

impl Panel {
    pub(super) fn open(path: PathBuf) -> Result<Self> {
        let path = fs::canonicalize(path)?;
        ensure!(path.is_file(), "Choose an archive file");
        let archive = cratezip::inspect(&path)?;
        ensure!(
            !archive.password_protected,
            "Open password-protected archives in CrateZip"
        );
        let mut items = BTreeMap::new();
        for entry in archive.entries {
            let name = entry.name.replace('\\', "/");
            let name = name.trim_end_matches('/');
            if entry.kind == EntryKind::Special || !name.split('/').all(valid_component) {
                continue;
            }
            items.insert(
                name.to_owned(),
                Item {
                    directory: entry.kind == EntryKind::Directory,
                    size: entry.size,
                },
            );
            insert_parents(&mut items, name);
            ensure!(items.len() <= 262_144, "FAR panel entry limit exceeded");
        }
        Ok(Self {
            host: wide(path.as_os_str()),
            path,
            current: String::new(),
            current_wide: vec![0],
            items,
        })
    }

    fn prefix(&self) -> String {
        if self.current.is_empty() {
            String::new()
        } else {
            format!("{}/", self.current)
        }
    }

    fn member(&self, name: &str) -> String {
        self.prefix() + name
    }

    pub(super) fn listing(&self) -> Listing {
        let prefix = self.prefix();
        let (names, rows): (Vec<_>, Vec<_>) = self
            .items
            .range(prefix.clone()..)
            .map_while(|(path, item)| Some((path.strip_prefix(&prefix)?, item)))
            .filter(|(name, _)| !name.is_empty() && !name.contains('/'))
            .map(|(name, item)| {
                let name: Vec<_> = name.encode_utf16().chain([0]).collect();
                let mut row = PanelItem::default();
                row.name = name.as_ptr() as usize;
                row.size = item.size;
                row.attributes = if item.directory {
                    DIRECTORY
                } else {
                    NORMAL_FILE
                };
                (name, row)
            })
            .unzip();
        Listing {
            _names: names,
            rows: rows.into_boxed_slice(),
        }
    }

    pub(super) fn navigate(&mut self, target: &str) -> Option<()> {
        let name = match target {
            ".." => self
                .current
                .rsplit_once('/')
                .map_or("", |(parent, _)| parent)
                .to_owned(),
            "/" | "\\" | "" => String::new(),
            "." => self.current.clone(),
            name => self.member(name),
        };
        if !name.is_empty() && !self.items.get(&name).is_some_and(|item| item.directory) {
            return None;
        }
        self.current_wide = name.encode_utf16().chain([0]).collect();
        self.current = name;
        Some(())
    }

    pub(super) fn copy_request(
        &self,
        rows: &[PanelItem],
        destination: PathBuf,
    ) -> Option<CopyRequest> {
        let selection = rows
            .iter()
            .try_fold(Selection::default(), |mut selection, row| {
                let name = unsafe { text(row.name as *const u16)? };
                let name = name.to_str().filter(|name| valid_component(name))?;
                let member = self.member(name);
                self.items.get(&member)?;
                selection.add("--member", &member).ok()?;
                Some(selection)
            })?;
        Some(CopyRequest {
            archive: self.path.clone(),
            current: self.current.clone(),
            destination,
            selection,
        })
    }
}

// Snapshot the requested members before extraction so the FAR panel state is
// never locked while the archive backend performs filesystem I/O.
pub(super) struct CopyRequest {
    archive: PathBuf,
    current: String,
    destination: PathBuf,
    selection: Selection,
}

impl CopyRequest {
    pub(super) fn execute(self) -> Result<()> {
        cratezip::ExtractionRequest::new(
            ArchiveReadOptions::default(),
            &self.selection,
            false,
            &cratezip::ExtractionControl::default(),
        )
        .into_directory(
            &self.archive,
            &self.destination,
            (!self.current.is_empty()).then_some(self.current.as_str()),
        )
        .map(|_| ())
    }
}

fn valid_component(name: &str) -> bool {
    !matches!(name, "" | "." | "..")
        && !name.contains([':', '\\', '/'])
        && !name.chars().any(char::is_control)
}

fn insert_parents(items: &mut BTreeMap<String, Item>, mut child: &str) {
    while let Some((parent, _)) = child.rsplit_once('/') {
        items.entry(parent.to_owned()).or_insert(Item {
            directory: true,
            size: 0,
        });
        child = parent;
    }
}
