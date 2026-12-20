use super::browse::{BrowseState, Opened, take_archive_password};
use super::{Notice, View, Workspace, background, dropped_paths, file_name};
use crate::Format;
use anyhow::{Context, Result};
use dioxus::prelude::*;
use rfd::AsyncFileDialog;
use std::path::PathBuf;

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

    async fn pick_sources(mut self, mut workspace: Workspace, folders: bool) {
        let paths = if folders {
            workspace.busy.set(Some("Choosing a folder…"));
            AsyncFileDialog::new()
                .set_title("Add folder")
                .pick_folder()
                .await
                .into_iter()
                .map(|folder| folder.path().to_owned())
                .collect::<Vec<_>>()
        } else {
            workspace.busy.set(Some("Choosing files…"));
            AsyncFileDialog::new()
                .set_title("Add files")
                .pick_files()
                .await
                .unwrap_or_default()
                .into_iter()
                .map(|file| file.path().to_owned())
                .collect()
        };
        self.add_sources(paths);
        workspace.busy.set(None);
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
        workspace
            .busy
            .set(Some("Choosing where to save the archive…"));
        let Some(path) = save_archive_path(settings.selected, &items).await else {
            workspace.busy.set(None);
            return;
        };
        let label = if settings.split_size.is_some() {
            path.with_added_extension("parts")
        } else {
            path.clone()
        };
        let label = label.display().to_string();
        workspace.busy.set(Some("Creating archive…"));
        workspace.notice.set(None);
        let password = settings
            .protecting
            .then(|| take_archive_password(&mut self.new_password))
            .flatten();
        self.confirm_password.set(String::new());
        match background(move || settings.write(items, path, password)).await {
            Ok((count, archive)) => {
                workspace.notice.set(Some(Notice::Success(format!(
                    "Archived {count} entries in {label}"
                ))));
                browse.clear_password();
                browse.show(archive);
                workspace.view.set(View::Browse);
                self.sources.set(Vec::new());
            }
            Err(error) => workspace.error(format!("{error:#}")),
        }
        workspace.busy.set(None);
    }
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
        items: Vec<PathBuf>,
        path: PathBuf,
        password: Option<Vec<u8>>,
    ) -> Result<(usize, Opened)> {
        let encryption = password
            .as_deref()
            .map_or(crate::CreateEncryption::None, |password| {
                crate::CreateEncryption::Password {
                    password,
                    hide_names: self.hide_names,
                }
            });
        let (count, path) = if let Some(bytes) = self.split_size {
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .context("Use a Unicode file name for the split archive")?;
            let folder = path.with_added_extension("parts");
            let (count, _) = crate::create_numbered(&items, &folder, name, bytes, encryption)?;
            (count, folder.join(format!("{name}.001")))
        } else {
            (
                crate::create_with_encryption(&items, &path, encryption)?,
                path,
            )
        };
        let info = crate::inspect(&path)?;
        Ok((count, Opened::new(path, info)))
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
    let mut dialog = AsyncFileDialog::new()
        .set_title("Save new archive")
        .set_file_name(format!("Archive.{extension}"));
    if let Some(parent) = items.first().and_then(|path| path.parent()) {
        dialog = dialog.set_directory(parent);
    }
    let file = dialog.save_file().await?;
    let path = file.path().to_owned();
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
        header { class: "toolbar",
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
            div { class: "create-footer",
                button { class: "primary", disabled: working || sources.read().is_empty(), onclick: move |_| state.save(workspace, browse), "Save archive…" }
            }
        }
    }
}

#[component]
fn CreateSettings(workspace: Workspace, state: CreateState) -> Element {
    let working = workspace.working();
    let sources = state.sources;
    let mut format = state.format;
    let mut protect_new = state.protect_new;
    let mut new_password = state.new_password;
    let mut confirm_password = state.confirm_password;
    let mut volume_mib = state.volume_mib;
    rsx! {
        div { class: "list-tools",
            span { class: "muted", "{sources.read().len()} selected" }
            label {
                "Archive format "
                select { disabled: working, value: format().extension(),
                    onchange: move |event| {
                        if let Some(value) = Format::WRITABLE.iter()
                            .find(|candidate| candidate.extension() == event.value()) {
                            format.set(*value);
                            protect_new.set(false);
                            new_password.set(String::new());
                            confirm_password.set(String::new());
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
            div { class: "list-tools",
                label {
                    input { r#type: "checkbox", checked: protect_new(), disabled: working,
                        onchange: move |event| {
                            protect_new.set(event.checked());
                            if !event.checked() {
                                new_password.set(String::new());
                                confirm_password.set(String::new());
                            }
                        }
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
    let format = state.format;
    let protect_new = state.protect_new;
    let mut encrypt_names = state.encrypt_names;
    let mut new_password = state.new_password;
    let mut confirm_password = state.confirm_password;
    rsx! {
        if protect_new() {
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
            if format() == Format::SevenZip {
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
