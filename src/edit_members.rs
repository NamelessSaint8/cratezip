use super::{ArchiveEdit, ArchiveMemberNotFound};
use crate::{
    InputEntry, InputPaths, Selection, archive_paths::validate_layout, edit_time::UpdateTime,
    existing_metadata, safe_path,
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
        let (pairs, remainder) = actions.as_bytes().as_chunks::<2>();
        ensure!(
            !pairs.is_empty() && remainder.is_empty(),
            "Expected update state/action pairs"
        );
        for pair in pairs {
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
        (b'p' | b'q', b'2') => anyhow::bail!("An archive-only file has no disk source"),
        (_, b'2') => Ok(Compress),
        (b'r', _) => anyhow::bail!("A disk-only file can only be omitted or compressed"),
        (_, b'1') => Ok(Retain),
        _ => anyhow::bail!("Choose update actions 0, 1 or 2"),
    }
}

pub(super) struct EditMembers {
    pub(super) retained: Vec<Option<String>>,
    pub(super) additions: Vec<InputEntry>,
}

impl EditMembers {
    pub(super) fn retaining(entries: &[ExistingMember]) -> Self {
        Self {
            retained: entries
                .iter()
                .map(|entry| Some(entry.name.clone()))
                .collect(),
            additions: Vec::new(),
        }
    }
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
}

fn indexed_entries(entries: &[ExistingMember]) -> BTreeMap<&str, (usize, &ExistingMember)> {
    entries
        .iter()
        .enumerate()
        .map(|(index, entry)| (entry.name.as_str(), (index, entry)))
        .collect()
}

pub(super) fn update_inputs(sources: &[PathBuf]) -> Result<Vec<InputEntry>> {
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
        let action = if let Some((index, member)) = existing.remove(source.name.as_str()) {
            ensure!(
                source.directory == member.directory,
                "Archive member type changed: {}",
                member.name
            );
            let action = policy.matching(member, &source);
            if action != UpdateAction::Retain {
                retained[index] = None;
            }
            action
        } else {
            policy.0[2]
        };
        if action == UpdateAction::Compress {
            additions.push(source);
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
            if selected {
                ensure!(
                    existing_metadata(Path::new(name))
                        .with_context(|| format!("Check update source {name:?}"))?
                        .is_none(),
                    "Update did not scan an existing source: {name:?}"
                );
            }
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

pub(super) fn canonical_member(value: &str) -> Result<&str> {
    let path = safe_path(value)?;
    let canonical = value.trim_end_matches('/');
    ensure!(
        !canonical.is_empty() && path.iter().eq(canonical.split('/')),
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
    let mut plan = EditMembers::retaining(entries);
    plan.additions = plan_edit(entries, &mut plan.retained, edit, allow_symlinks)?;
    validate_member_layout(entries, &plan.retained, &plan.additions)?;
    Ok(plan)
}

fn plan_edit(
    entries: &[ExistingMember],
    retained: &mut [Option<String>],
    edit: ArchiveEdit<'_>,
    allow_symlinks: bool,
) -> Result<Vec<InputEntry>> {
    match edit {
        ArchiveEdit::Add(paths) => return InputPaths::Basenames(paths).entries(allow_symlinks),
        ArchiveEdit::AddOrReplace(paths) | ArchiveEdit::AddNewer(paths) => {
            let inputs = InputPaths::Relative(paths).entries(allow_symlinks)?;
            let policy = UpdatePolicy::new(matches!(edit, ArchiveEdit::AddNewer(_)));
            return select_update_inputs(&mut indexed_entries(entries), retained, inputs, policy);
        }
        ArchiveEdit::ApplyUpdate {
            sources,
            scope,
            policy,
        } => {
            let mut existing = indexed_entries(entries);
            let inputs = update_inputs(sources)?;
            let additions = select_update_inputs(&mut existing, retained, inputs, policy)?;
            omit_missing_updates(existing, retained, scope, policy)?;
            return Ok(additions);
        }
        ArchiveEdit::Update { member, input } => {
            return plan_replacement(entries, retained, member, input);
        }
        ArchiveEdit::Delete { member, recursive } => {
            plan_deletion(entries, retained, member, recursive)
        }
        ArchiveEdit::DeleteSelected(selection) => {
            plan_selection_deletion(entries, retained, selection)
        }
        ArchiveEdit::Rename { from, to } => plan_rename(entries, retained, from, to),
        ArchiveEdit::DeleteWimImage(_) => anyhow::bail!("Image deletion requires a WIM archive"),
    }?;
    Ok(Vec::new())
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
    Ok(vec![file_input(input, name.to_owned())?])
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
        if member_matches(entry, member) {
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
    ensure_rename_source(entries, from)?;
    ensure!(
        from != to && !descendant(to, from),
        "Choose a different member destination"
    );
    let destination = to.to_ascii_lowercase();
    for (index, entry) in entries.iter().enumerate() {
        if member_matches(entry, from) {
            retained[index] = Some(format!("{to}{}", &entry.name[from.len()..]));
        } else {
            let name = entry.name.to_ascii_lowercase();
            ensure!(
                name != destination && !descendant(&name, &destination),
                "Archive member collision: {to}"
            );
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
    // A subset of a valid layout is valid without rechecking its paths.
    let retained = retained.iter().zip(entries);
    if additions.is_empty()
        && retained
            .clone()
            .all(|(name, entry)| name.as_deref().is_none_or(|name| name == entry.name))
    {
        return Ok(());
    }
    validate_layout(
        retained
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};

    #[test]
    fn member_paths_match_the_previous_canonicalization() {
        for name in [
            "",
            ".",
            "/",
            "\\",
            "folder",
            "folder//",
            "folder//member",
            "folder/./member",
            "folder\\member",
            "folder/../member",
            "member\0name",
            "member:name",
            "CON",
            "NUL.txt",
            "COM¹",
            "member.",
            "member ",
            "directory/文件/é/📦",
            "directory/é/",
        ] {
            let previous = || -> Result<String> {
                let canonical = crate::selection::slash_path(&safe_path(name)?);
                ensure!(
                    !canonical.is_empty() && canonical == name.trim_end_matches('/'),
                    "Unsupported archive member name: {name:?}"
                );
                Ok(canonical)
            };
            assert_eq!(
                canonical_member(name)
                    .map(str::to_owned)
                    .map_err(|error| error.to_string()),
                previous().map_err(|error| error.to_string()),
                "{name:?}"
            );
        }
    }

    #[test]
    fn disk_only_and_archive_only_update_actions_preserve_diagnostics() {
        let mut policy = UpdatePolicy::new(false);
        policy.apply("r0").unwrap();
        assert!(!policy.adds_new_files());
        policy.apply("r2").unwrap();
        assert!(policy.adds_new_files());
        policy.apply("p0q1").unwrap();
        for (pair, diagnostic) in [
            ("r1", "A disk-only file can only be omitted or compressed"),
            ("r9", "A disk-only file can only be omitted or compressed"),
            ("p2", "An archive-only file has no disk source"),
            ("q2", "An archive-only file has no disk source"),
            ("x9", "Choose update actions 0, 1 or 2"),
        ] {
            assert_eq!(policy.apply(pair).unwrap_err().to_string(), diagnostic);
        }
    }

    #[test]
    fn default_update_plans_cover_timestamp_and_size_states() {
        for (label, directory, modified, source_time, source_size, replace) in [
            ("older", false, Some(100), Some(99), 8, false),
            ("newer", false, Some(100), Some(101), 8, true),
            ("unchanged", false, Some(100), Some(100), 8, false),
            ("changed size", false, Some(100), Some(100), 9, true),
            ("directory", true, Some(100), Some(100), 9, false),
            ("unknown stored time", false, None, Some(100), 8, true),
            ("unknown source time", false, Some(100), None, 8, true),
        ] {
            let entries = [ExistingMember {
                name: "member".into(),
                directory,
                size: 8,
                modified: modified.map(UpdateTime::Unix),
            }];
            for (only_newer, should_replace) in [(false, true), (true, replace)] {
                let input = InputEntry {
                    path: "member".into(),
                    name: "member".into(),
                    directory,
                    symlink: false,
                    size: source_size,
                    modified: source_time.map(|seconds| UNIX_EPOCH + Duration::from_secs(seconds)),
                };
                let mut retained = [Some("member".into())];
                let additions = select_update_inputs(
                    &mut indexed_entries(&entries),
                    &mut retained,
                    vec![input],
                    UpdatePolicy::new(only_newer),
                )
                .unwrap();
                assert_eq!(additions.len(), usize::from(should_replace), "{label}");
                assert_eq!(retained[0].is_none(), should_replace, "{label}");
            }
        }
    }
}
