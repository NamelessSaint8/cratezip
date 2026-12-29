use super::dialogs::{DialogKind, DialogRequest};
use super::{ShellAction, Workspace, background, byte_size, dropped_paths, file_name};
use crate::{ArchiveInfo, Entry, EntryKind, MemberScope};
use anyhow::Result;
use dioxus::core::Task;
use dioxus::prelude::*;
use futures_channel::mpsc;
use futures_util::StreamExt;
use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
};

const PAGE_SIZE: usize = 150;

pub(super) struct Opened {
    pub(super) path: PathBuf,
    pub(super) info: ArchiveInfo,
    names_locked: bool,
}

impl Opened {
    pub(super) fn inspect(path: PathBuf, password: Option<&[u8]>) -> Result<Self> {
        let info = crate::inspect_with_password(&path, password)?;
        let names_locked = password.is_none() && info.password_protected && info.entries.is_empty();
        Ok(Self {
            path,
            info,
            names_locked,
        })
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct BrowseState {
    pub(super) opened: Signal<Option<Opened>>,
    selected: Signal<BTreeMap<String, MemberScope>>,
    selection_anchor: Signal<Option<usize>>,
    filter: Signal<String>,
    apple_volume: Signal<Option<usize>>,
    archive_password: Signal<String>,
    page: Signal<usize>,
    pub(super) extraction: Signal<Option<crate::ExtractionControl>>,
    pub(super) extraction_bytes: Signal<u64>,
}

impl BrowseState {
    pub(super) fn new() -> Self {
        Self {
            opened: use_signal(|| None::<Opened>),
            selected: use_signal(BTreeMap::new),
            selection_anchor: use_signal(|| None),
            filter: use_signal(String::new),
            apple_volume: use_signal(|| None::<usize>),
            archive_password: use_signal(String::new),
            page: use_signal(|| 0usize),
            extraction: use_signal(|| None::<crate::ExtractionControl>),
            extraction_bytes: use_signal(|| 0u64),
        }
    }

    pub(super) fn clear_password(mut self) {
        self.archive_password.set(String::new());
    }

    pub(super) fn show(mut self, archive: Opened) {
        self.replace_archive(archive);
        self.filter.set(String::new());
    }

    fn replace_archive(mut self, archive: Opened) {
        self.clear_selection();
        self.opened.set(Some(archive));
        self.apple_volume.set(None);
        self.page.set(0);
    }

    fn clear_selection(mut self) {
        self.selected.write().clear();
        self.selection_anchor.set(None);
    }

    fn volume_prefix(self) -> Option<String> {
        (self.apple_volume)().map(|n| format!("Volume {n}"))
    }

    fn query(self) -> String {
        self.filter.read().trim().to_lowercase()
    }

    fn select_entries(mut self, query: &str) {
        let volume = self.volume_prefix();
        let current = self.opened.read();
        let Some(archive) = current.as_ref() else {
            return;
        };
        self.selected.set(
            archive
                .info
                .entries
                .iter()
                .filter(|entry| bulk_matches(entry, query, volume.as_deref()))
                .map(|entry| (entry.name.clone(), MemberScope::Exact))
                .collect(),
        );
        self.selection_anchor.set(None);
    }

    fn can_select_entries(self, query: &str) -> bool {
        let volume = self.volume_prefix();
        self.opened
            .read()
            .iter()
            .flat_map(|archive| &archive.info.entries)
            .any(|entry| bulk_matches(entry, query, volume.as_deref()))
    }

    fn check_member(mut self, index: usize, name: &str, checked: bool) {
        if checked {
            self.selected
                .write()
                .insert(name.to_owned(), MemberScope::Recursive);
        } else {
            self.selected.write().remove(name);
        }
        self.selection_anchor.set(Some(index));
    }

    fn select_row(mut self, indices: &[usize], position: usize, modifiers: Modifiers) {
        let opened = self.opened.read();
        let Some(archive) = opened.as_ref() else {
            return;
        };
        let index = indices[position];
        let Some(entry) = archive.info.entries.get(index) else {
            return;
        };
        let toggle = if cfg!(target_os = "macos") {
            Modifiers::META
        } else {
            Modifiers::CONTROL
        };
        let additive = modifiers.contains(toggle);
        let range_start = self.range_start(indices, modifiers);
        let mut selected = self.selected.write();
        if let Some(start) = range_start {
            if !additive {
                selected.clear();
            }
            let range = start.min(position)..=start.max(position);
            selected.extend(
                indices[range]
                    .iter()
                    .filter_map(|index| archive.info.entries.get(*index))
                    .filter(|entry| entry.kind != EntryKind::Special)
                    .map(|entry| (entry.name.clone(), MemberScope::Recursive)),
            );
            return;
        }
        toggle_row(&mut selected, &entry.name, additive);
        self.selection_anchor.set(Some(index));
    }

    fn range_start(self, indices: &[usize], modifiers: Modifiers) -> Option<usize> {
        if !modifiers.contains(Modifiers::SHIFT) {
            return None;
        }
        // shortcut: ranges use the current page, revisit if pagination becomes a continuous list.
        let anchor = (self.selection_anchor)()?;
        indices.iter().position(|index| *index == anchor)
    }

    pub(super) async fn open_shell(
        self,
        workspace: Workspace,
        path: PathBuf,
        extract_with_picker: Option<bool>,
    ) {
        let archive = match inspect_with_folder_access(path, workspace.folder_grants).await {
            Ok(archive) => archive,
            Err(error) => {
                workspace.error(format!("{error:#}"));
                return;
            }
        };
        let Some(choose) = extract_with_picker else {
            self.show(archive);
            return;
        };
        if archive.info.password_protected {
            self.show(archive);
            let button = if choose || workspace.folder_grants {
                "Extract to…"
            } else {
                "Extract here"
            };
            workspace.success(format!("Enter the archive password, then choose {button}."));
            return;
        }
        let Some(destination) = extraction_destination(workspace, &archive.path, choose).await
        else {
            return;
        };
        self.extract_archive(
            workspace,
            ExtractionRequest {
                path: archive.path,
                destination,
                ..Default::default()
            },
        )
        .await;
    }

    fn current_path(self) -> Option<PathBuf> {
        self.opened
            .read()
            .as_ref()
            .map(|archive| archive.path.clone())
    }

    async fn unlock(mut self, workspace: Workspace) {
        let Some(path) = self.current_path() else {
            return;
        };
        let Some(password) = take_archive_password(&mut self.archive_password) else {
            workspace.error("Enter the archive password to list its contents.");
            return;
        };
        workspace
            .run(
                "Unlocking archive listing…",
                move || Opened::inspect(path, Some(&password)),
                |archive| self.replace_archive(archive),
            )
            .await;
    }

    async fn test(self, workspace: Workspace) {
        let Some(path) = self.current_path() else {
            return;
        };
        let read = self.take_read_settings();
        workspace
            .run(
                "Testing archive integrity…",
                move || crate::test_with_options(&path, read.options()),
                |count| workspace.success(format!("Verified {count} entries")),
            )
            .await;
    }

    async fn extract(self, workspace: Workspace, choose: bool) {
        let Some(path) = self.current_path() else {
            return;
        };
        let selection = crate::Selection::from_members(
            self.selected
                .read()
                .iter()
                .map(|(name, scope)| (name.as_str(), *scope)),
        );
        let selection = match selection {
            Ok(selection) => selection,
            Err(error) => {
                workspace.error(error);
                return;
            }
        };
        let Some(destination) = extraction_destination(workspace, &path, choose).await else {
            return;
        };
        self.extract_archive(
            workspace,
            ExtractionRequest {
                path,
                destination,
                selection,
                read: self.take_read_settings(),
            },
        )
        .await;
    }

    fn take_read_settings(mut self) -> ReadSettings {
        ReadSettings {
            password: take_archive_password(&mut self.archive_password),
            apple_volume: (self.apple_volume)(),
        }
    }

    async fn extract_archive(mut self, workspace: Workspace, request: ExtractionRequest) {
        let (control, updates) = extraction_progress(self.extraction_bytes);
        self.extraction.set(Some(control.clone()));
        workspace
            .run(
                "Extracting archive…",
                move || {
                    crate::ExtractionRequest::new(
                        request.read.options(),
                        &request.selection,
                        false,
                        &control,
                    )
                    .extract(&request.path, request.destination.as_deref())
                },
                |(output, report)| workspace.extracted(output, report),
            )
            .await;
        updates.cancel();
        self.extraction.set(None);
    }
}

#[derive(Default)]
struct ExtractionRequest {
    path: PathBuf,
    destination: Option<PathBuf>,
    selection: crate::Selection,
    read: ReadSettings,
}

#[derive(Default)]
struct ReadSettings {
    password: Option<Vec<u8>>,
    apple_volume: Option<usize>,
}

impl ReadSettings {
    fn options(&self) -> crate::ArchiveReadOptions<'_> {
        crate::ArchiveReadOptions {
            password: self.password.as_deref(),
            apple_volume: self.apple_volume,
            ..Default::default()
        }
    }
}

pub(super) fn drop_archive(
    workspace: Workspace,
    event: DragEvent,
    action: fn(PathBuf) -> ShellAction,
) {
    event.prevent_default();
    if workspace.working() {
        return;
    }
    enqueue_archive_selection(workspace, dropped_paths(&event), action);
}

fn enqueue_archive_selection(
    workspace: Workspace,
    files: Vec<PathBuf>,
    action: fn(PathBuf) -> ShellAction,
) {
    match crate::split::one_archive_selection(files) {
        Ok(path) => workspace.enqueue(action(path)),
        Err(error) => workspace.error(error),
    }
}

pub(super) async fn pick_archive(mut workspace: Workspace) {
    let request = DialogRequest::new(
        DialogKind::Files,
        "Open an archive or select parts of one archive",
    );
    if let Some(files) = workspace
        .choose("Choosing an archive…", request.choose())
        .await
    {
        enqueue_archive_selection(workspace, files, ShellAction::Open);
        workspace.busy.set(None);
    }
}

pub(super) async fn pick_sparse_bundle(mut workspace: Workspace) {
    let request = DialogRequest::new(DialogKind::Folder, "Choose an Apple .sparsebundle folder");
    if let Some(folder) = workspace
        .choose("Choosing a sparse bundle…", request.choose_one())
        .await
    {
        workspace.enqueue(ShellAction::Open(folder));
        workspace.busy.set(None);
    }
}

async fn inspect_with_folder_access(path: PathBuf, folder_grants: bool) -> Result<Opened> {
    let selected = path.clone();
    let result = background(move || Opened::inspect(selected, None)).await;
    let Err(error) = result else { return result };
    let denied = error.chain().any(|cause| {
        cause
            .downcast_ref::<io::Error>()
            .is_some_and(|error| error.kind() == io::ErrorKind::PermissionDenied)
    });
    if !folder_grants || !denied {
        return Err(error);
    }
    let parent = crate::parent_dir(&path);
    let directory = DialogRequest::new(
        DialogKind::Folder,
        "Choose the folder containing the archive",
    )
    .directory(Some(parent))
    .choose_one()
    .await;
    if directory.as_deref() != Some(parent) {
        return Err(error);
    }
    background(move || Opened::inspect(path, None)).await
}

// The outer option distinguishes a cancelled picker from extraction beside the archive.
async fn extraction_destination(
    workspace: Workspace,
    path: &Path,
    choose: bool,
) -> Option<Option<PathBuf>> {
    if !choose && !workspace.folder_grants {
        return Some(None);
    }
    workspace
        .choose(
            "Choosing an extraction location…",
            pick_extraction_destination(workspace, path),
        )
        .await
        .map(Some)
}

#[component]
pub(super) fn Browse(workspace: Workspace, state: BrowseState) -> Element {
    let working = workspace.working();
    rsx! {
        section { class: "browse", aria_label: "Archive browser",
            ondragover: move |event| event.prevent_default(),
            ondrop: move |event| drop_archive(workspace, event, ShellAction::Open),
            if state.opened.read().is_some() {
                ArchiveToolbar { workspace, state }
                ArchiveOptions { workspace, state }
                ArchiveContents { workspace, state }
            } else {
                header { class: "toolbar",
                    div { class: "title-block",
                        h1 { "Browse archive" }
                        p { "Inspect, test, or extract an archive." }
                    }
                }
                section { class: "pane empty",
                    div { class: "archive-icon", aria_hidden: "true", span {} }
                    h2 { "Open an archive" }
                    p { "Drop or choose an archive. For split archives, use any part." }
                    button { class: "primary", disabled: working, onclick: move |_| pick_archive(workspace), "Choose archive…" }
                }
            }
        }
    }
}

#[component]
fn ArchiveToolbar(workspace: Workspace, state: BrowseState) -> Element {
    let working = workspace.working();
    let current = state.opened.read();
    let Some(archive) = current.as_ref() else {
        return rsx! {};
    };
    rsx! {
        header { class: "toolbar browse-toolbar",
            div { class: "title-block",
                h1 { title: "{archive.path.display()}", "{file_name(&archive.path)}" }
                p {
                    "{archive.info.format} · "
                    if archive.names_locked {
                        "Encrypted contents · "
                    } else {
                        "{archive.info.entries.len()} entries · "
                    }
                    if !archive.info.apple_volumes.is_empty() {
                        "{archive.info.apple_volumes.len()} APFS volumes"
                    } else if archive.info.volumes == 1 { "1 volume" } else { "{archive.info.volumes} volumes" }
                    if archive.info.packed_size > 0 {
                        " · {byte_size(archive.info.packed_size)}"
                    }
                }
            }
            div { class: "actions", role: "group", aria_label: "Archive actions",
                button { disabled: working, onclick: move |_| pick_archive(workspace), "Open" }
                button { disabled: working, onclick: move |_| state.test(workspace), "Test" }
                ExtractionActions { workspace, state }
            }
        }
    }
}

#[component]
fn ExtractionActions(workspace: Workspace, state: BrowseState) -> Element {
    let working = workspace.working();
    let extract = if state.selected.read().is_empty() {
        "Extract"
    } else {
        "Extract selected"
    };
    rsx! {
        div { class: "extract-actions", role: "group", aria_label: "Extraction",
            button { class: if workspace.folder_grants { "primary" } else { "" },
                disabled: working, onclick: move |_| state.extract(workspace, true),
                aria_label: "{extract} to…", "Extract to…"
            }
            if !workspace.folder_grants {
                button { class: "primary", disabled: working, onclick: move |_| state.extract(workspace, false),
                    aria_label: "{extract} here", "Extract here"
                }
            }
        }
    }
}

#[component]
fn ArchiveOptions(workspace: Workspace, state: BrowseState) -> Element {
    let working = workspace.working();
    let current = state.opened.read();
    let Some(archive) = current.as_ref() else {
        return rsx! {};
    };
    let mut apple_volume = state.apple_volume;
    let mut archive_password = state.archive_password;
    let mut page = state.page;
    rsx! {
        if !archive.info.apple_volumes.is_empty() {
            label {
                "APFS volume "
                select {
                    disabled: working,
                    value: apple_volume().unwrap_or_default().to_string(),
                    onchange: move |event| {
                        apple_volume.set(event.value().parse::<usize>().ok().filter(|n| *n != 0));
                        page.set(0);
                    },
                    option { value: "0", "All volumes" }
                    for (index, name) in archive.info.apple_volumes.iter().enumerate() {
                        option { value: (index + 1).to_string(), "{index + 1}. {name}" }
                    }
                }
            }
        }
        if archive.info.password_protected {
            label {
                "Archive password "
                input { r#type: "password", autocomplete: "off", maxlength: "4096",
                    disabled: working, value: "{archive_password}",
                    oninput: move |event| archive_password.set(event.value()),
                }
            }
        }
        if archive.names_locked {
            button { disabled: working, onclick: move |_| state.unlock(workspace), "Show archive contents" }
        }
    }
}

#[component]
fn ArchiveContents(workspace: Workspace, state: BrowseState) -> Element {
    let filtered = use_memo(move || {
        let query = state.query();
        let prefix = state.volume_prefix();
        (!query.is_empty() || prefix.is_some()).then(|| {
            state
                .opened
                .read()
                .iter()
                .flat_map(|archive| &archive.info.entries)
                .enumerate()
                .filter(|(_, entry)| entry_matches(&entry.name, &query, prefix.as_deref()))
                .map(|(index, _)| index)
                .collect::<Vec<_>>()
        })
    });
    let current = state.opened.read();
    let Some(archive) = current.as_ref() else {
        return rsx! {};
    };
    let query_empty = state.filter.read().trim().is_empty();
    let mut page = state.page;
    let filtered = filtered.read();
    let total = filtered
        .as_ref()
        .map_or(archive.info.entries.len(), Vec::len);
    let pages = total.div_ceil(PAGE_SIZE).max(1);
    let index = page().min(pages - 1);
    let start = index * PAGE_SIZE;
    let visible = start..total.min(start.saturating_add(PAGE_SIZE));
    let indices = match filtered.as_ref() {
        Some(indices) => indices[visible].to_vec(),
        None => visible.collect(),
    };
    rsx! {
        section { class: "pane", aria_label: "Archive contents",
            ondragover: move |event| event.prevent_default(),
            ondrop: move |event| drop_archive(workspace, event, ShellAction::Open),
            ArchiveSearch { workspace, state, total, query_empty }
            if total == 0 {
                p { class: "empty-list",
                    if archive.names_locked {
                        "Enter the archive password to show the contents."
                    } else if query_empty {
                        "This archive is empty."
                    } else {
                        "No entries match your filter."
                    }
                }
            } else {
                ArchiveTable { workspace, state, indices }
                if pages > 1 {
                    div { class: "pagination",
                        button { disabled: index == 0, onclick: move |_| page.set(index - 1), "Previous" }
                        span { class: "muted", "Page {index + 1} of {pages}" }
                        button { disabled: index + 1 >= pages, onclick: move |_| page.set(index + 1), "Next" }
                    }
                }
            }
        }
    }
}

#[component]
fn ArchiveSearch(
    workspace: Workspace,
    state: BrowseState,
    total: usize,
    query_empty: bool,
) -> Element {
    let working = workspace.working();
    let mut filter = state.filter;
    let mut page = state.page;
    let can_select_all = use_memo(move || state.can_select_entries(""));
    let can_select_matches = use_memo(move || state.can_select_entries(&state.query()));
    rsx! {
        div { class: "list-tools archive-search",
            label { class: "search",
                span { class: "sr-only", "Filter contents" }
                input {
                    r#type: "search", placeholder: "Filter contents",
                    value: "{filter}",
                    oninput: move |event| {
                        filter.set(event.value());
                        page.set(0);
                    },
                }
            }
            div { class: "selection-actions", role: "group", aria_label: "File selection",
                if !query_empty && can_select_matches() {
                    button { disabled: working, onclick: move |_| state.select_entries(&state.query()), "Select matching files" }
                }
                if can_select_all() {
                    button { disabled: working, onclick: move |_| state.select_entries(""), "Select all items" }
                }
                if !state.selected.read().is_empty() {
                    button { disabled: working, aria_label: "Clear selection ({state.selected.read().len()})",
                        onclick: move |_| state.clear_selection(), "Clear"
                    }
                }
            }
            SelectionScope { state, total, query_empty }
        }
    }
}

#[component]
fn SelectionScope(state: BrowseState, total: usize, query_empty: bool) -> Element {
    let selected = state.selected.read();
    let count = selected.len();
    let hidden = if query_empty {
        0
    } else {
        let query = state.query();
        selected
            .keys()
            .filter(|name| !entry_matches(name, &query, None))
            .count()
    };
    rsx! {
        div { class: "selection-scope muted", role: "status",
            if !query_empty { span { "{total} matches" } }
            if count == 0 {
                span { "Extract all files" }
            } else {
                span { "{count} selected" }
            }
            if hidden > 0 {
                span { "{hidden} hidden by filter" }
            }
        }
    }
}

#[component]
fn ArchiveTable(workspace: Workspace, state: BrowseState, indices: Vec<usize>) -> Element {
    let working = workspace.working();
    let select_row = {
        let indices = indices.clone();
        use_callback(move |(position, modifiers)| state.select_row(&indices, position, modifiers))
    };
    let current = state.opened.read();
    let Some(archive) = current.as_ref() else {
        return rsx! {};
    };
    rsx! {
        div { class: "table-scroll",
            table {
                thead {
                    tr {
                        th { class: "selection-column", span { class: "sr-only", "Select" } }
                        th { "Name" }
                        th { class: "kind-column", "Kind" }
                        th { class: "numeric", "Size" }
                    }
                }
                tbody {
                    for (position, &index) in indices.iter().enumerate() {
                        {archive_row(state, (index, &archive.info.entries[index]), working,
                            move |modifiers| select_row.call((position, modifiers)))}
                    }
                }
            }
        }
    }
}

fn archive_row(
    state: BrowseState,
    (index, entry): (usize, &Entry),
    working: bool,
    select: impl Fn(Modifiers) + 'static,
) -> Element {
    let checked = state.selected.read().contains_key(&entry.name);
    let disabled = working || entry.kind == EntryKind::Special;
    let (parent, name) = entry
        .name
        .trim_end_matches('/')
        .rsplit_once('/')
        .unwrap_or(("", &entry.name));
    rsx! {
        tr {
            class: if checked { "selected" },
            onclick: move |event| {
                if !disabled {
                    select(event.modifiers());
                }
            },
            td { class: "selection-column",
                label { onclick: move |event| event.stop_propagation(),
                    input {
                        r#type: "checkbox", aria_label: "Select {entry.name}", checked, disabled,
                        onchange: {
                            let name = entry.name.clone();
                            move |event: Event<FormData>| state.check_member(index, &name, event.checked())
                        },
                    }
                }
            }
            td { class: "entry-name", title: "{entry.name}",
                span { class: "sr-only", "{entry.name}" }
                span { aria_hidden: "true", "{name}" }
                small { class: "entry-parent muted", aria_hidden: "true", "{parent}" }
            }
            td { class: "muted",
                match entry.kind {
                    EntryKind::File => "File",
                    EntryKind::Directory => "Folder",
                    EntryKind::Special => "Special",
                }
            }
            td { class: "numeric muted",
                if entry.kind == EntryKind::Directory { "—" } else { "{byte_size(entry.size)}" }
            }
        }
    }
}

fn toggle_row(selected: &mut BTreeMap<String, MemberScope>, name: &str, additive: bool) {
    let deselect = (additive || selected.len() == 1) && selected.remove(name).is_some();
    if !additive {
        selected.clear();
    }
    if !deselect {
        selected.insert(name.to_owned(), MemberScope::Recursive);
    }
}

fn bulk_matches(entry: &Entry, query: &str, volume: Option<&str>) -> bool {
    entry.kind != EntryKind::Special
        && (query.is_empty() || entry.kind == EntryKind::File)
        && entry_matches(&entry.name, query, volume)
}

fn entry_matches(name: &str, query: &str, volume: Option<&str>) -> bool {
    volume.is_none_or(|volume| name.split('/').next() == Some(volume))
        && (query.is_empty() || name.to_lowercase().contains(query))
}

#[cfg(test)]
mod tests {
    use super::entry_matches;
    #[test]
    fn filter_uses_complete_volume_names_and_case_insensitive_query() {
        assert!(entry_matches(
            "Volume 1/Resume.TXT",
            "resume",
            Some("Volume 1")
        ));
        assert!(entry_matches("Volume 1", "", Some("Volume 1")));
        assert!(!entry_matches(
            "Volume 10/Resume.TXT",
            "resume",
            Some("Volume 1")
        ));
        assert!(entry_matches("Resume.TXT", "resume", None));
        assert!(!entry_matches("Resume.TXT", "other", None));
    }
}

async fn pick_extraction_destination(workspace: Workspace, path: &Path) -> Option<PathBuf> {
    if workspace.folder_grants {
        let directory = DialogRequest::new(DialogKind::Folder, "Choose the extraction folder")
            .directory(path.parent())
            .choose_one()
            .await?;
        let destination = if directory.is_dir() {
            crate::suggested_destination(&directory.join(path.file_name()?))
        } else {
            Err(anyhow::anyhow!("Choose an existing extraction folder."))
        };
        return match destination {
            Ok(destination) => Some(destination),
            Err(error) => {
                workspace.error(error);
                None
            }
        };
    }
    let name = crate::suggested_destination(path)
        .ok()
        .map(|default| file_name(&default));
    DialogRequest::new(DialogKind::Save, "Extract to a new folder")
        .name(name)
        .directory(path.parent())
        .choose_one()
        .await
}

fn extraction_progress(mut bytes: Signal<u64>) -> (crate::ExtractionControl, Task) {
    bytes.set(0);
    let (mut sender, mut receiver) = mpsc::channel(1);
    let control = crate::ExtractionControl::with_progress(move |count| {
        let _ = sender.try_send(count);
    });
    let updates = spawn(async move {
        while let Some(count) = receiver.next().await {
            bytes.set(count);
        }
    });
    (control, updates)
}

pub(super) fn take_archive_password(password: &mut Signal<String>) -> Option<Vec<u8>> {
    let value = std::mem::take(&mut *password.write());
    (!value.is_empty()).then(|| value.into_bytes())
}
