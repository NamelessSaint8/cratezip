use super::{ArchiveEdit, ArchiveMemberNotFound};
use crate::{
    InputEntry, InputPaths, Selection, edit_time::UpdateTime, safe_path, selection::slash_path,
};
use anyhow::{Context, Result, ensure};
use std::{
    cmp::Ordering,
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum UpdateAction {
    Omit,
    Retain,
    Compress,
}

/// 7-Zip update actions for ordinary ZIP and 7z archives.
#[derive(Clone, Copy)]
pub struct UpdatePolicy([UpdateAction; 7]);

const UPDATE_STATES: &[u8; 7] = b"pqrxyzw";

impl UpdatePolicy {
    pub fn new(only_newer: bool) -> Self {
        use UpdateAction::{Compress, Retain};
        let unchanged = if only_newer { Retain } else { Compress };
        Self([
            Retain, Retain, Compress, unchanged, Compress, unchanged, Compress,
        ])
    }

    /// Override one or more state/action pairs, preserving defaults for the rest.
    pub fn apply(&mut self, actions: &str) -> Result<()> {
        ensure!(
            !actions.is_empty() && actions.len() % 2 == 0,
            "Expected update state/action pairs"
        );
        for pair in actions.as_bytes().chunks_exact(2) {
            self.0[state_index(pair[0])?] = update_action(pair)?;
        }
        Ok(())
    }

    pub fn adds_new_files(self) -> bool {
        self.0[2] == UpdateAction::Compress
    }

    pub fn needs_scope(self) -> bool {
        self.0[0] != self.0[1]
    }

    fn matching(self, member: &ExistingMember, source: &InputEntry) -> UpdateAction {
        let state = match member.compare_source(source) {
            Some(Ordering::Less) => 3,
            Some(Ordering::Greater) => 4,
            Some(Ordering::Equal) if member.directory || member.size == source.size => 5,
            _ => 6,
        };
        self.0[state]
    }
}

fn state_index(state: u8) -> Result<usize> {
    UPDATE_STATES
        .iter()
        .position(|&key| key == state)
        .context("Unknown update state")
}

fn update_action(pair: &[u8]) -> Result<UpdateAction> {
    use UpdateAction::{Compress, Omit, Retain};
    match (pair[0], pair[1]) {
        (_, b'0') => Ok(Omit),
        (b'r', b'2') => Ok(Compress),
        (b'r', _) => anyhow::bail!("A disk-only file can only be omitted or compressed"),
        (_, b'1') => Ok(Retain),
        (b'p' | b'q', b'2') => anyhow::bail!("An archive-only file has no disk source"),
        (_, b'2') => Ok(Compress),
        _ => anyhow::bail!("Choose update actions 0, 1 or 2"),
    }
}

pub(super) struct EditMembers {
    pub(super) retained: Vec<Option<String>>,
    pub(super) additions: Vec<InputEntry>,
}

#[derive(Clone)]
pub(super) struct ExistingMember {
    pub(super) name: String,
    pub(super) directory: bool,
    pub(super) size: u64,
    pub(super) modified: Option<UpdateTime>,
}

impl ExistingMember {
    fn compare_source(&self, source: &InputEntry) -> Option<Ordering> {
        self.modified
            .zip(source.modified)
            .and_then(|(old, new)| old.compare(new))
    }

    fn accepts_update(&self, source: &InputEntry) -> bool {
        match self.compare_source(source) {
            Some(Ordering::Equal) => !self.directory && self.size != source.size,
            Some(Ordering::Less) => false,
            Some(Ordering::Greater) | None => true,
        }
    }
}

pub(super) fn apply_update(
    entries: &[ExistingMember],
    retained: &mut [Option<String>],
    sources: &[PathBuf],
    scope: &Selection,
    policy: UpdatePolicy,
) -> Result<Vec<InputEntry>> {
    let mut existing = indexed_entries(entries);
    let inputs = update_inputs(sources)?;
    let additions = select_update_inputs(&mut existing, retained, inputs, policy)?;
    omit_missing_updates(existing, retained, scope, policy)?;
    Ok(additions)
}

fn indexed_entries(entries: &[ExistingMember]) -> BTreeMap<&str, (usize, &ExistingMember)> {
    entries
        .iter()
        .enumerate()
        .map(|(index, entry)| (entry.name.as_str(), (index, entry)))
        .collect()
}

fn update_inputs(sources: &[PathBuf]) -> Result<Vec<InputEntry>> {
    if sources.is_empty() {
        Ok(Vec::new())
    } else {
        InputPaths::Relative(sources).entries(false)
    }
}

fn select_update_inputs(
    existing: &mut BTreeMap<&str, (usize, &ExistingMember)>,
    retained: &mut [Option<String>],
    inputs: Vec<InputEntry>,
    policy: UpdatePolicy,
) -> Result<Vec<InputEntry>> {
    let mut additions = Vec::new();
    for source in inputs {
        let Some((index, member)) = existing.remove(source.name.as_str()) else {
            if policy.adds_new_files() {
                additions.push(source);
            }
            continue;
        };
        ensure!(
            source.directory == member.directory,
            "Archive member type changed: {}",
            member.name
        );
        match policy.matching(member, &source) {
            UpdateAction::Retain => {}
            UpdateAction::Omit => retained[index] = None,
            UpdateAction::Compress => {
                retained[index] = None;
                additions.push(source);
            }
        }
    }
    Ok(additions)
}

fn omit_missing_updates(
    existing: BTreeMap<&str, (usize, &ExistingMember)>,
    retained: &mut [Option<String>],
    scope: &Selection,
    policy: UpdatePolicy,
) -> Result<()> {
    for (name, (index, _)) in existing {
        let selected = selected_update_member(name, scope, policy);
        if policy.0[usize::from(selected)] == UpdateAction::Omit {
            ensure_missing_source_is_absent(name, selected)?;
            retained[index] = None;
        }
    }
    Ok(())
}

fn selected_update_member(name: &str, scope: &Selection, policy: UpdatePolicy) -> bool {
    policy.needs_scope()
        && Path::new(name)
            .ancestors()
            .take_while(|parent| !parent.as_os_str().is_empty())
            .any(|parent| scope.matches(parent))
}

fn ensure_missing_source_is_absent(name: &str, selected: bool) -> Result<()> {
    if !selected {
        return Ok(());
    }
    match Path::new(name).symlink_metadata() {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("Check update source {name:?}")),
        Ok(_) => anyhow::bail!("Update did not scan an existing source: {name:?}"),
    }
}

pub(super) fn canonical_member(value: &str) -> Result<String> {
    let canonical = slash_path(&safe_path(value)?);
    ensure!(
        !canonical.is_empty() && canonical == value.trim_end_matches('/'),
        "Unsupported archive member name: {value:?}"
    );
    Ok(canonical)
}

fn file_input(path: &Path, name: String) -> Result<InputEntry> {
    let metadata = path.symlink_metadata()?;
    ensure!(metadata.is_file(), "Choose a regular replacement file");
    Ok(InputEntry {
        path: path.to_owned(),
        name,
        directory: false,
        symlink: false,
        size: metadata.len(),
        modified: metadata.modified().ok(),
    })
}

pub(super) fn member_plan(
    entries: &[ExistingMember],
    edit: ArchiveEdit<'_>,
    allow_symlinks: bool,
) -> Result<EditMembers> {
    let mut retained: Vec<Option<String>> = entries
        .iter()
        .map(|entry| Some(entry.name.clone()))
        .collect();
    let additions = plan_edit(entries, &mut retained, edit, allow_symlinks)?;
    validate_member_layout(entries, &retained, &additions)?;
    Ok(EditMembers {
        retained,
        additions,
    })
}

fn plan_edit(
    entries: &[ExistingMember],
    retained: &mut [Option<String>],
    edit: ArchiveEdit<'_>,
    allow_symlinks: bool,
) -> Result<Vec<InputEntry>> {
    match edit {
        ArchiveEdit::Add(paths)
        | ArchiveEdit::AddOrReplace(paths)
        | ArchiveEdit::AddNewer(paths) => {
            plan_additions(entries, retained, edit, paths, allow_symlinks)
        }
        ArchiveEdit::ApplyUpdate {
            sources,
            scope,
            policy,
        } => apply_update(entries, retained, sources, scope, policy),
        ArchiveEdit::Update { member, input } => plan_replacement(entries, retained, member, input),
        ArchiveEdit::Delete { member, recursive } => {
            plan_deletion(entries, retained, member, recursive)?;
            Ok(Vec::new())
        }
        ArchiveEdit::DeleteSelected(selection) => {
            plan_selection_deletion(entries, retained, selection)?;
            Ok(Vec::new())
        }
        ArchiveEdit::Rename { from, to } => {
            plan_rename(entries, retained, from, to)?;
            Ok(Vec::new())
        }
        ArchiveEdit::DeleteWimImage(_) => anyhow::bail!("Image deletion requires a WIM archive"),
    }
}

fn plan_additions(
    entries: &[ExistingMember],
    retained: &mut [Option<String>],
    edit: ArchiveEdit<'_>,
    paths: &[PathBuf],
    allow_symlinks: bool,
) -> Result<Vec<InputEntry>> {
    let inputs = input_paths(edit, paths).entries(allow_symlinks)?;
    if matches!(edit, ArchiveEdit::Add(_)) {
        return Ok(inputs);
    }
    replace_existing_inputs(
        entries,
        retained,
        inputs,
        matches!(edit, ArchiveEdit::AddNewer(_)),
    )
}

fn input_paths<'a>(edit: ArchiveEdit<'a>, paths: &'a [PathBuf]) -> InputPaths<'a> {
    match edit {
        ArchiveEdit::Add(_) => InputPaths::Basenames(paths),
        _ => InputPaths::Relative(paths),
    }
}

fn replace_existing_inputs(
    entries: &[ExistingMember],
    retained: &mut [Option<String>],
    inputs: Vec<InputEntry>,
    only_newer: bool,
) -> Result<Vec<InputEntry>> {
    let existing = indexed_entries(entries);
    let mut selected = Vec::with_capacity(inputs.len());
    for item in inputs {
        if let Some(&(index, entry)) = existing.get(item.name.as_str()) {
            ensure!(
                item.directory == entry.directory,
                "Archive member type changed: {}",
                item.name
            );
            if only_newer && !entry.accepts_update(&item) {
                continue;
            }
            retained[index] = None;
        }
        selected.push(item);
    }
    Ok(selected)
}

fn plan_replacement(
    entries: &[ExistingMember],
    retained: &mut [Option<String>],
    member: &str,
    input: &Path,
) -> Result<Vec<InputEntry>> {
    let name = canonical_member(member)?;
    let (index, entry) = entries
        .iter()
        .enumerate()
        .find(|(_, entry)| entry.name == name)
        .context("Update requires an existing archive member")?;
    ensure!(!entry.directory, "Update requires a regular file member");
    retained[index] = None;
    Ok(vec![file_input(input, name)?])
}

fn plan_deletion(
    entries: &[ExistingMember],
    retained: &mut [Option<String>],
    member: &str,
    recursive: bool,
) -> Result<()> {
    let member = canonical_member(member)?;
    let mut found = false;
    for (index, entry) in entries.iter().enumerate() {
        if member_matches(entry, &member) {
            ensure!(
                recursive || (entry.name == member && !entry.directory),
                "Deleting a directory requires --recursive"
            );
            retained[index] = None;
            found = true;
        }
    }
    ensure!(found, "No archive member matches {member:?}");
    Ok(())
}

fn member_matches(entry: &ExistingMember, member: &str) -> bool {
    entry.name == member || descendant(&entry.name, member)
}

fn plan_selection_deletion(
    entries: &[ExistingMember],
    retained: &mut [Option<String>],
    selection: &Selection,
) -> Result<()> {
    ensure!(
        !selection.is_empty(),
        "Choose at least one member to delete"
    );
    let mut found = false;
    for (index, entry) in entries.iter().enumerate() {
        if selection.matches(Path::new(&entry.name)) {
            retained[index] = None;
            found = true;
        }
    }
    if found {
        Ok(())
    } else {
        Err(ArchiveMemberNotFound("No archive members match the selection".into()).into())
    }
}

fn plan_rename(
    entries: &[ExistingMember],
    retained: &mut [Option<String>],
    from: &str,
    to: &str,
) -> Result<()> {
    let from = canonical_member(from)?;
    let to = canonical_member(to)?;
    ensure_rename_source(entries, &from)?;
    ensure!(
        from != to && !descendant(&to, &from),
        "Choose a different member destination"
    );
    for (index, entry) in entries.iter().enumerate() {
        if member_matches(entry, &from) {
            retained[index] = Some(format!("{to}{}", &entry.name[from.len()..]));
        } else {
            ensure_rename_does_not_collide(&entry.name, &to)?;
        }
    }
    Ok(())
}

fn ensure_rename_source(entries: &[ExistingMember], from: &str) -> Result<()> {
    if entries.iter().any(|entry| member_matches(entry, from)) {
        Ok(())
    } else {
        Err(ArchiveMemberNotFound(format!("No archive member matches {from:?}")).into())
    }
}

fn ensure_rename_does_not_collide(name: &str, to: &str) -> Result<()> {
    let name = name.to_ascii_lowercase();
    let destination = to.to_ascii_lowercase();
    ensure!(
        name != destination && !descendant(&name, &destination),
        "Archive member collision: {to}"
    );
    Ok(())
}

fn validate_member_layout(
    entries: &[ExistingMember],
    retained: &[Option<String>],
    additions: &[InputEntry],
) -> Result<()> {
    validate_layout(
        entries
            .iter()
            .map(|entry| (entry.name.as_str(), entry.directory)),
    )?;
    validate_layout(
        retained
            .iter()
            .zip(entries)
            .filter_map(|(name, entry)| name.as_deref().map(|name| (name, entry.directory)))
            .chain(
                additions
                    .iter()
                    .map(|entry| (entry.name.as_str(), entry.directory)),
            ),
    )
}

pub(crate) fn no_update_changes(edit: ArchiveEdit<'_>, plan: &EditMembers) -> bool {
    matches!(
        edit,
        ArchiveEdit::AddNewer(_) | ArchiveEdit::ApplyUpdate { .. }
    ) && plan.additions.is_empty()
        && plan.retained.iter().all(Option::is_some)
}

fn descendant(name: &str, parent: &str) -> bool {
    name.strip_prefix(parent)
        .is_some_and(|tail| tail.starts_with('/'))
}

pub(crate) fn validate_layout<'a>(entries: impl Iterator<Item = (&'a str, bool)>) -> Result<()> {
    let mut names = BTreeMap::new();
    for (name, directory) in entries {
        ensure!(
            names.insert(name.to_ascii_lowercase(), directory).is_none(),
            "Archive member collision: {name}"
        );
    }
    for name in names.keys() {
        for (position, _) in name.match_indices('/') {
            ensure!(
                names.get(&name[..position]) != Some(&false),
                "File blocks a member path: {name}"
            );
        }
    }
    Ok(())
}
