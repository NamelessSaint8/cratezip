use super::browse::{BrowseState, Opened, take_archive_password};
use super::dialogs::{DialogKind, DialogRequest};
use super::{View, Workspace, dropped_paths, file_name};
use crate::{
    CreationOptions, Format, InputPaths,
    creation_progress::{CreationProgress, CreationUpdate},
};
use anyhow::{Context, Result};
use dioxus::{core::Task, prelude::*};
use futures_channel::mpsc;
use futures_util::StreamExt;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

#[derive(Clone, Copy, PartialEq)]
pub(super) struct CreateState {
    sources: Signal<Vec<PathBuf>>,
    format: Signal<Format>,
    protect_new: Signal<bool>,
    encrypt_names: Signal<bool>,
    new_password: Signal<String>,
    confirm_password: Signal<String>,
    volume_mib: Signal<String>,
}

impl CreateState {
    pub(super) fn new() -> Self {
        Self {
            sources: use_signal(Vec::<PathBuf>::new),
            format: use_signal(|| Format::SevenZip),
            protect_new: use_signal(|| false),
            encrypt_names: use_signal(|| true),
            new_password: use_signal(String::new),
            confirm_password: use_signal(String::new),
            volume_mib: use_signal(String::new),
        }
    }

    pub(super) fn add_sources(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        let mut items = self.sources.write();
        for path in paths {
            if !items.contains(&path) {
                items.push(path);
            }
        }
    }

    pub(super) fn drop_sources(mut self, mut workspace: Workspace, event: DragEvent) {
        event.prevent_default();
        if workspace.working() {
            return;
        }
        let dropped = dropped_paths(&event);
        if dropped.is_empty() {
            workspace.error("Drop files or folders from your file manager.");
            return;
        }
        self.add_sources(dropped);
        workspace.notice.set(None);
        workspace.view.set(View::Create);
    }

    async fn pick_sources(mut self, workspace: Workspace, folders: bool) {
        let (message, title, kind) = if folders {
            ("Choosing a folder…", "Add folder", DialogKind::Folder)
        } else {
            ("Choosing files…", "Add files", DialogKind::Files)
        };
        workspace
            .pick(message, DialogRequest::new(kind, title).choose(), |paths| {
                self.add_sources(paths);
            })
            .await;
    }

    fn set_protection(mut self, enabled: bool) {
        self.protect_new.set(enabled);
        if !enabled {
            self.new_password.set(String::new());
            self.confirm_password.set(String::new());
        }
    }

    fn settings(self) -> Result<Settings> {
        let selected = (self.format)();
        let protected_format = matches!(selected, Format::Zip | Format::SevenZip);
        let split_size = if protected_format {
            volume_bytes(self.volume_mib.read().trim())?
        } else {
            None
        };
        let protecting = protected_format && (self.protect_new)();
        let hide_names = protecting && selected == Format::SevenZip && (self.encrypt_names)();
        if protecting && !self.passwords_match() {
            anyhow::bail!("Enter matching nonempty passwords.");
        }
        Ok(Settings {
            selected,
            split_size,
            protecting,
            hide_names,
        })
    }

    fn passwords_match(self) -> bool {
        let password = self.new_password.read();
        !password.is_empty() && *password == *self.confirm_password.read()
    }

    async fn save(mut self, mut workspace: Workspace, browse: BrowseState) {
        let items = self.sources.read().clone();
        let settings = match self.settings() {
            Ok(settings) => settings,
            Err(error) => {
                workspace.error(error);
                return;
            }
        };
        let Some(path) = workspace
            .choose(
                "Choosing where to save the archive…",
                save_archive_path(settings.selected, &items),
            )
            .await
        else {
            return;
        };
        let label = if settings.split_size.is_some() {
            path.with_added_extension("parts")
        } else {
            path.clone()
        };
        let label = label.display().to_string();
        let password = settings
            .protecting
            .then(|| take_archive_password(&mut self.new_password))
            .flatten();
        self.confirm_password.set(String::new());
        let (progress, updates) = creation_progress(workspace.creation);
        workspace
            .run(
                "Creating archive…",
                move || {
                    let encryption = crate::CreateEncryption::from_password(
                        password.as_deref(),
                        settings.hide_names,
                    );
                    let options = CreationOptions::new(encryption, Default::default())
                        .with_progress(&progress);
                    settings.write(&items, path, options)
                },
                |(count, archive)| {
                    workspace.success(format!("Archived {count} entries in {label}"));
                    browse.clear_password();
                    browse.show(archive);
                    workspace.view.set(View::Browse);
                    self.sources.set(Vec::new());
                },
            )
            .await;
        updates.cancel();
        workspace.creation.set(None);
    }
}

fn creation_progress(mut status: Signal<Option<CreationUpdate>>) -> (CreationProgress, Task) {
    status.set(Some(CreationUpdate::Preparing));
    let latest = Arc::new(Mutex::new(None));
    let pending = Arc::clone(&latest);
    let (mut sender, mut receiver) = mpsc::channel(1);
    let progress = CreationProgress::new(move |event| {
        *pending.lock().unwrap() = Some(event);
        let _ = sender.try_send(());
    });
    let updates = spawn(async move {
        while receiver.next().await.is_some() {
            if let Some(event) = latest.lock().unwrap().take() {
                status.set(Some(event));
            }
        }
    });
    (progress, updates)
}

struct Settings {
    selected: Format,
    split_size: Option<u64>,
    protecting: bool,
    hide_names: bool,
}

impl Settings {
    fn write(
        self,
        items: &[PathBuf],
        path: PathBuf,
        options: CreationOptions<'_>,
    ) -> Result<(usize, Opened)> {
        let (count, path) = if let Some(bytes) = self.split_size {
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .context("Use a Unicode file name for the split archive")?;
            let folder = path.with_added_extension("parts");
            let (count, _) = crate::NumberedDestination {
                volume_folder: &folder,
                archive_name: name,
                bytes_per_volume: bytes,
            }
            .create(items, options)?;
            (count, folder.join(format!("{name}.001")))
        } else {
            (options.create(InputPaths::Basenames(items), &path)?, path)
        };
        Ok((count, Opened::inspect(path, None)?))
    }
}

fn volume_bytes(raw_size: &str) -> Result<Option<u64>> {
    if raw_size.is_empty() {
        return Ok(None);
    }
    raw_size
        .parse::<u64>()
        .ok()
        .and_then(|mib| mib.checked_mul(1024 * 1024))
        .filter(|bytes| *bytes > 0)
        .map(Some)
        .context("Enter a positive whole number for the volume size.")
}

async fn save_archive_path(selected: Format, items: &[PathBuf]) -> Option<PathBuf> {
    let extension = selected.extension();
    let directory = items.first().and_then(|path| path.parent());
    let path = DialogRequest::new(DialogKind::Save, "Save new archive")
        .name(Some(format!("Archive.{extension}")))
        .directory(directory)
        .choose_one()
        .await?;
    Some(if Format::from_output_path(&path) != Some(selected) {
        path.with_added_extension(extension)
    } else {
        path
    })
}

#[component]
pub(super) fn Create(workspace: Workspace, state: CreateState, browse: BrowseState) -> Element {
    let working = workspace.working();
    let mut sources = state.sources;
    rsx! {
        header { class: "toolbar create-toolbar",
            div { class: "title-block",
                h1 { "Create archive" }
                p { "Pack files and folders into a new archive." }
            }
            div { class: "actions",
                button { disabled: working, onclick: move |_| state.pick_sources(workspace, false), "Add files" }
                button { disabled: working, onclick: move |_| state.pick_sources(workspace, true), "Add folder" }
            }
        }
        section { class: "pane", aria_label: "Archive sources",
          div { class: "create-scroll",
            CreateSettings { workspace, state }
            div {
                class: if sources.read().is_empty() { "drop-action source-drop source-drop-empty" } else { "drop-action source-drop" },
                ondragover: move |event| event.prevent_default(),
                ondrop: move |event| state.drop_sources(workspace, event),
                "Drop files or folders here to compress"
            }
            if !sources.read().is_empty() {
                ul { class: "source-list",
                    for (index, path) in sources.read().iter().enumerate() {
                        li {
                            div {
                                strong { "{file_name(path)}" }
                                small { "{path.display()}" }
                            }
                            button {
                                class: "remove", disabled: working, aria_label: "Remove {file_name(path)}",
                                onclick: move |_| { sources.write().remove(index); },
                                "Remove"
                            }
                        }
                    }
                }
            }
          }
            div { class: "create-footer",
                button { class: "primary", disabled: working || sources.read().is_empty(), onclick: move |_| state.save(workspace, browse), "Save archive…" }
            }
        }
    }
}

#[component]
fn CreateSettings(workspace: Workspace, state: CreateState) -> Element {
    let working = workspace.working();
    let mut format = state.format;
    let mut volume_mib = state.volume_mib;
    rsx! {
        div { class: "list-tools",
            span { class: "muted", "{state.sources.read().len()} selected" }
            label {
                "Archive format "
                select { disabled: working, value: format().extension(),
                    onchange: move |event| {
                        let value = event.value();
                        if let Some(candidate) = Format::WRITABLE.iter().find(|candidate| candidate.extension() == value) {
                            format.set(*candidate);
                            state.set_protection(false);
                        }
                    },
                    for option in Format::WRITABLE.iter().copied() {
                        option { value: option.extension(), "{option}" }
                    }
                }
            }
        }
        if matches!(format(), Format::Zip | Format::SevenZip) {
            div { class: "list-tools",
                label { "Volume size (MiB, optional) "
                    input { r#type: "number", min: "1", step: "1", disabled: working,
                        value: "{volume_mib}", oninput: move |event| volume_mib.set(event.value()) }
                }
                span { "Saves all numbered parts in a new .parts folder." }
            }
            div { class: "list-tools password-settings",
                label {
                    class: "protection-toggle",
                    input { r#type: "checkbox", checked: (state.protect_new)(), disabled: working,
                        onchange: move |event| state.set_protection(event.checked())
                    }
                    "Password protect archive (AES-256)"
                }
                PasswordFields { workspace, state }
            }
        }
    }
}

#[component]
fn PasswordFields(workspace: Workspace, state: CreateState) -> Element {
    let working = workspace.working();
    let mut encrypt_names = state.encrypt_names;
    let mut new_password = state.new_password;
    let mut confirm_password = state.confirm_password;
    rsx! {
        if (state.protect_new)() {
            label { "Password "
                input { r#type: "password", autocomplete: "new-password", maxlength: "4096",
                    value: "{new_password}", disabled: working,
                    oninput: move |event| new_password.set(event.value()) }
            }
            label { "Confirm password "
                input { r#type: "password", autocomplete: "new-password", maxlength: "4096",
                    value: "{confirm_password}", disabled: working,
                    oninput: move |event| confirm_password.set(event.value()) }
            }
            if (state.format)() == Format::SevenZip {
                label {
                    input { r#type: "checkbox", checked: encrypt_names(), disabled: working,
                        onchange: move |event| encrypt_names.set(event.checked()) }
                    "Encrypt file names"
                }
            } else {
                span { "ZIP file names remain visible." }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::volume_bytes;
    #[test]
    fn volume_size_is_positive_and_bounded() {
        assert_eq!(volume_bytes("").unwrap(), None);
        assert_eq!(volume_bytes("2").unwrap(), Some(2 * 1024 * 1024));
        for invalid in ["0", "1.5", "-1", "18446744073709551615"] {
            assert!(volume_bytes(invalid).is_err());
        }
    }
}
