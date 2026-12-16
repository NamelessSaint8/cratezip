use super::{Notice, background, file_name};
use crate::{ExtractionControl, pq};
use dioxus::prelude::*;
use rfd::AsyncFileDialog;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq)]
enum Operation {
    Seal,
    Restore,
    Generate,
}

#[component]
pub(super) fn PostQuantum(
    active: bool,
    mut busy: Signal<Option<&'static str>>,
    mut notice: Signal<Option<Notice>>,
) -> Element {
    let mut operation = use_signal(|| Operation::Seal);
    let archive = use_signal(|| None::<PathBuf>);
    let envelope = use_signal(|| None::<PathBuf>);
    let identity = use_signal(|| None::<PathBuf>);
    let mut recipient = use_signal(String::new);
    let mut generated_recipient = use_signal(|| None::<String>);
    let mut transfer = use_signal(|| None::<ExtractionControl>);

    if !active {
        return rsx! {};
    }
    let working = busy().is_some();
    let seal = move |_| async move {
        if busy().is_some() {
            return;
        }
        let Some(input) = archive() else { return };
        let recipient = recipient().trim().to_owned();
        if recipient.is_empty() {
            return;
        }
        notice.set(None);
        busy.set(Some("Choosing where to save the sealed archive…"));
        let name = format!("{}.age", file_name(&input));
        if let Some(output) = save_path("Save new sealed archive", &name, input.parent()).await {
            busy.set(Some("Sealing archive…"));
            let label = output.display().to_string();
            let control = ExtractionControl::default();
            transfer.set(Some(control.clone()));
            match background(move || pq::seal_controlled(&input, &output, &recipient, &control))
                .await
            {
                Ok(()) => notice.set(Some(Notice::Success(format!(
                    "Sealed archive saved to {label}"
                )))),
                Err(error) => notice.set(Some(Notice::Error(format!("{error:#}")))),
            }
        }
        transfer.set(None);
        busy.set(None);
    };
    let restore = move |_| async move {
        if busy().is_some() {
            return;
        }
        let (Some(input), Some(key)) = (envelope(), identity()) else {
            return;
        };
        notice.set(None);
        busy.set(Some("Choosing where to save the restored archive…"));
        if let Some(output) = save_path(
            "Save new restored archive",
            &restored_name(&input),
            input.parent(),
        )
        .await
        {
            busy.set(Some("Authenticating and restoring archive…"));
            let label = output.display().to_string();
            let control = ExtractionControl::default();
            transfer.set(Some(control.clone()));
            match background(move || pq::open_controlled(&input, &output, &key, &control)).await {
                Ok(()) => notice.set(Some(Notice::Success(format!(
                    "Restored archive to {label}"
                )))),
                Err(error) => notice.set(Some(Notice::Error(format!("{error:#}")))),
            }
        }
        transfer.set(None);
        busy.set(None);
    };
    let generate = move |_| async move {
        if busy().is_some() {
            return;
        }
        notice.set(None);
        busy.set(Some("Choosing where to save the private identity…"));
        if let Some(output) =
            save_path("Save new private identity", "cratezip-identity.txt", None).await
        {
            busy.set(Some("Generating identity…"));
            let saved = output.clone();
            match background(move || pq::keygen(&output)).await {
                Ok(public) => {
                    generated_recipient.set(Some(public));
                    let label = saved.display();
                    notice.set(Some(Notice::Success(format!(
                        "Saved private identity to {label}"
                    ))));
                }
                Err(error) => notice.set(Some(Notice::Error(format!("{error:#}")))),
            }
        }
        busy.set(None);
    };

    rsx! {
        header { class: "toolbar",
            div { class: "title-block",
                h1 { "Post-quantum encryption" }
                p { "Seal and restore complete archives with hybrid age encryption." }
            }
        }
        section { class: "pane encryption", aria_label: "Post-quantum operations",
            div { class: "list-tools",
                div { class: "segmented", role: "group", aria_label: "Encryption operation",
                    for (choice, label) in [
                        (Operation::Seal, "Seal archive"),
                        (Operation::Restore, "Open sealed archive"),
                        (Operation::Generate, "Generate identity"),
                    ] {
                        button {
                            disabled: working, aria_pressed: operation() == choice,
                            onclick: move |_| {
                                operation.set(choice);
                                notice.set(None);
                            },
                            "{label}"
                        }
                    }
                }
            }
            div { class: "encryption-fields",
                match operation() {
                    Operation::Seal => rsx! {
                        FilePicker { label: "Archive to seal", path: archive, busy }
                        label { class: "encryption-field",
                            span { "Public recipient" }
                            input {
                                disabled: working, value: "{recipient}", placeholder: "age1pq1…",
                                spellcheck: "false", autocomplete: "off", autocapitalize: "none",
                                oninput: move |event| recipient.set(event.value()),
                            }
                        }
                    },
                    Operation::Restore => rsx! {
                        FilePicker { label: "Sealed archive", path: envelope, busy }
                        FilePicker { label: "Private identity file", path: identity, busy }
                    },
                    Operation::Generate => rsx! {
                        p { class: "muted", "Keep the private identity file and its backup secure. Share the public recipient to receive sealed archives." }
                        if let Some(public) = generated_recipient() {
                            label { class: "encryption-field",
                                span { "Public recipient" }
                                input { readonly: true, value: "{public}", spellcheck: "false" }
                            }
                            div {
                                button {
                                    disabled: working,
                                    onclick: move |_| {
                                        recipient.set(public.clone());
                                        operation.set(Operation::Seal);
                                        notice.set(None);
                                    },
                                    "Use recipient to seal an archive"
                                }
                            }
                        }
                    },
                }
            }
            div { class: "create-footer",
                if transfer.read().is_some() {
                    button {
                        onclick: move |_| {
                            if let Some(control) = transfer.write().take() {
                                busy.set(Some(if control.cancel() { "Cancelling transfer…" } else { "Finishing transfer…" }));
                            }
                        },
                        "Cancel transfer"
                    }
                }
                match operation() {
                    Operation::Seal => rsx! {
                        button {
                            class: "primary", disabled: working || archive.read().is_none() || recipient.read().trim().is_empty(),
                            onclick: seal, "Seal and save…"
                        }
                    },
                    Operation::Restore => rsx! {
                        button {
                            class: "primary", disabled: working || envelope.read().is_none() || identity.read().is_none(),
                            onclick: restore, "Restore and save…"
                        }
                    },
                    Operation::Generate => rsx! {
                        button { class: "primary", disabled: working, onclick: generate, "Generate and save…" }
                    },
                }
            }
        }
    }
}

#[component]
fn FilePicker(
    label: &'static str,
    mut path: Signal<Option<PathBuf>>,
    mut busy: Signal<Option<&'static str>>,
) -> Element {
    let selected = path();
    let name = selected
        .as_deref()
        .map_or_else(|| "No file selected".into(), file_name);
    let title = selected.as_deref().map(|path| path.display().to_string());
    rsx! {
        div { class: "encryption-field",
            span { "{label}" }
            div { class: "file-picker",
                span { title, class: if selected.is_some() { "chosen-file" } else { "chosen-file muted" }, "{name}" }
                button {
                    aria_label: "Choose {label}", disabled: busy().is_some(),
                    onclick: move |_| async move {
                        if busy().is_some() {
                            return;
                        }
                        busy.set(Some("Choosing a file…"));
                        let mut dialog = AsyncFileDialog::new().set_title(label);
                        if let Some(parent) = path.read().as_deref().and_then(Path::parent) {
                            dialog = dialog.set_directory(parent);
                        }
                        if let Some(file) = dialog.pick_file().await {
                            path.set(Some(file.path().into()));
                        }
                        busy.set(None);
                    },
                    "Choose file…"
                }
            }
        }
    }
}

async fn save_path(title: &str, name: &str, directory: Option<&Path>) -> Option<PathBuf> {
    let mut dialog = AsyncFileDialog::new().set_title(title).set_file_name(name);
    if let Some(directory) = directory {
        dialog = dialog.set_directory(directory);
    }
    dialog.save_file().await.map(|file| file.path().into())
}

fn restored_name(envelope: &Path) -> String {
    if envelope
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("age"))
        && let Some(stem) = envelope.file_stem()
    {
        return format!("Restored {}", stem.to_string_lossy());
    }
    "Restored archive".into()
}
