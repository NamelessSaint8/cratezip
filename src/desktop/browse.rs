use super::{Notice, ShellAction, Workspace, background, byte_size, dropped_paths, file_name};
use crate::{ArchiveInfo, EntryKind};
use anyhow::Result;
use dioxus::core::Task;
use dioxus::prelude::*;
use futures_channel::mpsc;
use futures_util::StreamExt;
use rfd::AsyncFileDialog;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

const PAGE_SIZE: usize = 150;

pub(super) struct Opened {
    pub(super) path: PathBuf,
    pub(super) info: ArchiveInfo,
    names_locked: bool,
    selected: BTreeSet<String>,
}

impl Opened {
    pub(super) fn new(path: PathBuf, info: ArchiveInfo) -> Self {
        let names_locked = info.password_protected && info.entries.is_empty();
        Self {
            path,
            info,
            names_locked,
            selected: BTreeSet::new(),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct BrowseState {
    pub(super) opened: Signal<Option<Opened>>,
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
        self.opened.set(Some(archive));
        self.apple_volume.set(None);
        self.filter.set(String::new());
        self.page.set(0);
    }

    pub(super) async fn open_shell(self, workspace: Workspace, path: PathBuf) {
        match open_archive(path).await {
            Ok(archive) => self.show(archive),
            Err(error) => workspace.error(format!("{error:#}")),
        }
    }

    pub(super) async fn extract_shell(self, mut workspace: Workspace, path: PathBuf, choose: bool) {
        let archive = match open_archive(path).await {
            Ok(archive) => archive,
            Err(error) => {
                workspace.error(format!("{error:#}"));
                return;
            }
        };
        if archive.info.password_protected {
            self.show(archive);
            let button = if choose {
                "Extract to…"
            } else {
                "Extract here"
            };
            workspace.notice.set(Some(Notice::Success(format!(
                "Enter the archive password, then choose {button}."
            ))));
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

    async fn unlock(mut self, mut workspace: Workspace) {
        let Some(path) = self
            .opened
            .read()
            .as_ref()
            .map(|archive| archive.path.clone())
        else {
            return;
        };
        let Some(password) = take_archive_password(&mut self.archive_password) else {
            workspace.error("Enter the archive password to list its contents.");
            return;
        };
        workspace.busy.set(Some("Unlocking archive listing…"));
        workspace.notice.set(None);
        match background(move || {
            let info = crate::inspect_with_password(&path, Some(&password))?;
            Ok(Opened {
                path,
                info,
                names_locked: false,
                selected: BTreeSet::new(),
            })
        })
        .await
        {
            Ok(archive) => {
                self.opened.set(Some(archive));
                self.apple_volume.set(None);
                self.page.set(0);
            }
            Err(error) => workspace.error(format!("{error:#}")),
        }
        workspace.busy.set(None);
    }

    async fn test(mut self, mut workspace: Workspace) {
        let Some(path) = self
            .opened
            .read()
            .as_ref()
            .map(|archive| archive.path.clone())
        else {
            return;
        };
        workspace.busy.set(Some("Testing archive integrity…"));
        workspace.notice.set(None);
        let password = take_archive_password(&mut self.archive_password);
        let selected = (self.apple_volume)();
        match background(move || {
            crate::test_with_options(
                &path,
                crate::ArchiveReadOptions {
                    password: password.as_deref(),
                    apple_volume: selected,
                    ..Default::default()
                },
            )
        })
        .await
        {
            Ok(count) => workspace
                .notice
                .set(Some(Notice::Success(format!("Verified {count} entries")))),
            Err(error) => workspace.error(format!("{error:#}")),
        }
        workspace.busy.set(None);
    }

    async fn extract(mut self, workspace: Workspace, choose: bool) {
        let Some((path, selected_entries)) = self
            .opened
            .read()
            .as_ref()
            .map(|archive| (archive.path.clone(), archive.selected.clone()))
        else {
            return;
        };
        let mut selection = crate::Selection::default();
        for name in selected_entries {
            if let Err(error) = selection.add("--member", &name) {
                workspace.error(error);
                return;
            }
        }
        let Some(destination) = extraction_destination(workspace, &path, choose).await else {
            return;
        };
        let password = take_archive_password(&mut self.archive_password);
        let selected = (self.apple_volume)();
        self.extract_archive(
            workspace,
            ExtractionRequest {
                path,
                destination,
                selection,
                password,
                apple_volume: selected,
            },
        )
        .await;
    }

    async fn extract_archive(mut self, mut workspace: Workspace, request: ExtractionRequest) {
        let ExtractionRequest {
            path,
            destination,
            selection,
            password,
            apple_volume,
        } = request;
        workspace.busy.set(Some("Extracting archive…"));
        workspace.notice.set(None);
        let (control, updates) = extraction_progress(self.extraction_bytes);
        self.extraction.set(Some(control.clone()));
        match background(move || {
            crate::extract_selected_controlled(
                &path,
                destination.as_deref(),
                crate::ArchiveReadOptions {
                    password: password.as_deref(),
                    apple_volume,
                    ..Default::default()
                },
                &selection,
                false,
                &control,
            )
        })
        .await
        {
            Ok((output, count)) => workspace.notice.set(Some(Notice::Success(format!(
                "Extracted {count} to {}",
                output.display()
            )))),
            Err(error) => workspace.error(format!("{error:#}")),
        }
        updates.cancel();
        self.extraction.set(None);
        workspace.busy.set(None);
    }
}

#[derive(Default)]
struct ExtractionRequest {
    path: PathBuf,
    destination: Option<PathBuf>,
    selection: crate::Selection,
    password: Option<Vec<u8>>,
    apple_volume: Option<usize>,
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
    match crate::split::one_archive_selection(dropped_paths(&event)) {
        Ok(path) => workspace.enqueue(action(path)),
        Err(error) => workspace.error(error),
    }
}

pub(super) async fn pick_archive(mut workspace: Workspace) {
    workspace.busy.set(Some("Choosing an archive…"));
    if let Some(files) = AsyncFileDialog::new()
        .set_title("Open an archive or select parts of one archive")
        .pick_files()
        .await
    {
        match crate::split::one_archive_selection(
            files
                .into_iter()
                .map(|file| file.path().to_owned())
                .collect(),
        ) {
            Ok(path) => workspace.enqueue(ShellAction::Open(path)),
            Err(error) => workspace.error(error),
        }
    }
    workspace.busy.set(None);
}

pub(super) async fn pick_sparse_bundle(mut workspace: Workspace) {
    workspace.busy.set(Some("Choosing a sparse bundle…"));
    if let Some(folder) = AsyncFileDialog::new()
        .set_title("Choose an Apple .sparsebundle folder")
        .pick_folder()
        .await
    {
        workspace.enqueue(ShellAction::Open(folder.path().to_owned()));
    }
    workspace.busy.set(None);
}

// The outer option distinguishes a cancelled picker from extraction beside the archive.
async fn extraction_destination(
    mut workspace: Workspace,
    path: &Path,
    choose: bool,
) -> Option<Option<PathBuf>> {
    if !choose {
        return Some(None);
    }
    workspace.busy.set(Some("Choosing an extraction location…"));
    let destination = pick_extraction_destination(path).await;
    if destination.is_none() {
        workspace.busy.set(None);
    }
    destination.map(Some)
}

#[component]
pub(super) fn Browse(workspace: Workspace, state: BrowseState) -> Element {
    let working = workspace.working();
    rsx! {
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
                ondragover: move |event| event.prevent_default(),
                ondrop: move |event| drop_archive(workspace, event, ShellAction::Open),
                div { class: "archive-icon", aria_hidden: "true", span {} }
                h2 { "Open an archive" }
                p { "Drop or choose an archive. For split archives, use any part." }
                button { class: "primary", disabled: working, onclick: move |_| pick_archive(workspace), "Choose archive…" }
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
        header { class: "toolbar",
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
                }
            }
            div { class: "actions",
                button { disabled: working, onclick: move |_| pick_archive(workspace), "Open" }
                button { disabled: working, onclick: move |_| state.test(workspace), "Test" }
                button { disabled: working, onclick: move |_| state.extract(workspace, true),
                    if archive.selected.is_empty() { "Extract to…" } else { "Extract selected to…" }
                }
                button { class: "primary", disabled: working, onclick: move |_| state.extract(workspace, false),
                    if archive.selected.is_empty() { "Extract here" } else { "Extract selected here" }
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
    let opened = state.opened;
    let current = opened.read();
    let Some(archive) = current.as_ref() else {
        return rsx! {};
    };
    let filter = state.filter;
    let mut page = state.page;
    let apple_volume = state.apple_volume;
    let query = filter().trim().to_lowercase();
    let selected_prefix = apple_volume().map(|n| format!("Volume {n}"));
    let filtered: Vec<_> = archive
        .info
        .entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| entry_matches(&entry.name, &query, selected_prefix.as_deref()))
        .map(|(index, _)| index)
        .collect();
    let total = filtered.len();
    let pages = total.div_ceil(PAGE_SIZE).max(1);
    let index = page().min(pages - 1);
    rsx! {
        section { class: "pane", aria_label: "Archive contents",
            ArchiveSearch { workspace, state, total, query_empty: query.is_empty() }
            if total == 0 {
                p { class: "empty-list",
                    if archive.names_locked {
                        "Enter the archive password to show the contents."
                    } else if query.is_empty() {
                        "This archive is empty."
                    } else {
                        "No entries match your filter."
                    }
                }
            } else {
                ArchiveTable { workspace, state, indices: filtered.into_iter().skip(index * PAGE_SIZE).take(PAGE_SIZE).collect::<Vec<_>>() }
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
    let mut opened = state.opened;
    let current = opened.read();
    let Some(archive) = current.as_ref() else {
        return rsx! {};
    };
    let mut filter = state.filter;
    let mut page = state.page;
    rsx! {
        div { class: "list-tools",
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
            if !query_empty {
                span { class: "muted", "{total} matches" }
            }
            if !archive.selected.is_empty() {
                button { disabled: working,
                    onclick: move |_| {
                        if let Some(archive) = opened.write().as_mut() {
                            archive.selected.clear();
                        }
                    },
                    "Clear selection ({archive.selected.len()})"
                }
            }
        }
    }
}

#[component]
fn ArchiveTable(workspace: Workspace, state: BrowseState, indices: Vec<usize>) -> Element {
    let working = workspace.working();
    let mut opened = state.opened;
    let current = opened.read();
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
                    for entry in indices.iter().filter_map(|index| archive.info.entries.get(*index)) {
                        tr {
                            td {
                                input {
                                    r#type: "checkbox",
                                    aria_label: "Select {entry.name}",
                                    checked: archive.selected.contains(&entry.name),
                                    disabled: working || entry.kind == EntryKind::Special,
                                    onchange: {
                                        let name = entry.name.clone();
                                        move |event: Event<FormData>| {
                                            if let Some(archive) = opened.write().as_mut() {
                                                if event.checked() {
                                                    archive.selected.insert(name.clone());
                                                } else {
                                                    archive.selected.remove(&name);
                                                }
                                            }
                                        }
                                    },
                                }
                            }
                            td { class: "entry-name", title: "{entry.name}", "{entry.name}" }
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
            }
        }
    }
}

fn entry_matches(name: &str, query: &str, prefix: Option<&str>) -> bool {
    let volume_matches = prefix.is_none_or(|prefix| {
        name == prefix
            || name
                .strip_prefix(prefix)
                .is_some_and(|tail| tail.starts_with('/'))
    });
    volume_matches && (query.is_empty() || name.to_lowercase().contains(query))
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

async fn pick_extraction_destination(path: &Path) -> Option<PathBuf> {
    let mut dialog = AsyncFileDialog::new().set_title("Extract to a new folder");
    if let Ok(default) = crate::suggested_destination(path) {
        dialog = dialog.set_file_name(file_name(&default));
    }
    if let Some(parent) = path.parent() {
        dialog = dialog.set_directory(parent);
    }
    dialog
        .save_file()
        .await
        .map(|folder| folder.path().to_owned())
}

async fn open_archive(path: PathBuf) -> Result<Opened> {
    background(move || {
        let info = crate::inspect(&path)?;
        Ok(Opened::new(path, info))
    })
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
