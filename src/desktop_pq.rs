use super::dialogs::{DialogKind, DialogRequest};
use super::{Workspace, file_name};
use crate::{ExtractionControl, pq};
use dioxus::prelude::*;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq)]
enum Operation {
    Seal,
    Restore,
    Generate,
}

#[derive(Clone, Copy, PartialEq)]
struct PqState {
    operation: Signal<Operation>,
    archive: Signal<Option<PathBuf>>,
    envelope: Signal<Option<PathBuf>>,
    identity: Signal<Option<PathBuf>>,
    recipient: Signal<String>,
    generated_recipient: Signal<Option<String>>,
    transfer: Signal<Option<ExtractionControl>>,
}

impl PqState {
    fn new() -> Self {
        Self {
            operation: use_signal(|| Operation::Seal),
            archive: use_signal(|| None::<PathBuf>),
            envelope: use_signal(|| None::<PathBuf>),
            identity: use_signal(|| None::<PathBuf>),
            recipient: use_signal(String::new),
            generated_recipient: use_signal(|| None::<String>),
            transfer: use_signal(|| None::<ExtractionControl>),
        }
    }

    fn ready(self, operation: Operation) -> bool {
        self.with_request(operation, |_| ()).is_some()
    }

    fn with_request<T>(
        self,
        operation: Operation,
        accept: impl FnOnce(Request<&Path, &str>) -> T,
    ) -> Option<T> {
        match operation {
            Operation::Seal => {
                let archive = self.archive.read();
                let input = archive.as_deref()?;
                let recipient = self.recipient.read();
                let recipient = recipient.trim();
                if recipient.is_empty() {
                    return None;
                }
                Some(accept(Request::Seal(input, recipient)))
            }
            Operation::Restore => {
                let envelope = self.envelope.read();
                let input = envelope.as_deref()?;
                let identity = self.identity.read();
                Some(accept(Request::Restore(input, identity.as_deref()?)))
            }
            Operation::Generate => Some(accept(Request::Generate)),
        }
    }

    async fn perform(mut self, operation: Operation, mut workspace: Workspace) {
        if workspace.working() {
            return;
        }
        let Some(request) = self.with_request(operation, |request| request.into_owned()) else {
            return;
        };
        let details = request.details();
        workspace.notice.set(None);
        let Some(output) = workspace
            .choose(
                details.choosing,
                details.dialog.choose_output(workspace.folder_grants),
            )
            .await
        else {
            return;
        };
        let label = output.display().to_string();
        let control = ExtractionControl::default();
        self.transfer
            .set((operation != Operation::Generate).then(|| control.clone()));
        workspace
            .run(
                details.working,
                move || request.execute(&output, &control),
                |public| {
                    if let Some(public) = public {
                        self.generated_recipient.set(Some(public));
                    }
                    workspace.success(format!("{}{label}", details.success));
                },
            )
            .await;
        self.transfer.set(None);
    }
}

enum Request<P, R> {
    Seal(P, R),
    Restore(P, P),
    Generate,
}

impl Request<&Path, &str> {
    fn into_owned(self) -> Request<PathBuf, String> {
        match self {
            Self::Seal(input, recipient) => Request::Seal(input.to_owned(), recipient.to_owned()),
            Self::Restore(input, key) => Request::Restore(input.to_owned(), key.to_owned()),
            Self::Generate => Request::Generate,
        }
    }
}

struct OperationDetails {
    choosing: &'static str,
    working: &'static str,
    success: &'static str,
    dialog: DialogRequest,
}

impl Request<PathBuf, String> {
    fn details(&self) -> OperationDetails {
        match self {
            Self::Seal(input, _) => OperationDetails {
                choosing: "Choosing where to save the sealed archive…",
                working: "Sealing archive…",
                success: "Sealed archive saved to ",
                dialog: DialogRequest::new(DialogKind::Save, "Save new sealed archive")
                    .name(Some(format!("{}.age", file_name(input))))
                    .directory(input.parent()),
            },
            Self::Restore(input, _) => OperationDetails {
                choosing: "Choosing where to save the restored archive…",
                working: "Authenticating and restoring archive…",
                success: "Restored archive to ",
                dialog: DialogRequest::new(DialogKind::Save, "Save new restored archive")
                    .name(Some(restored_name(input)))
                    .directory(input.parent()),
            },
            Self::Generate => OperationDetails {
                choosing: "Choosing where to save the private identity…",
                working: "Generating identity…",
                success: "Saved private identity to ",
                dialog: DialogRequest::new(DialogKind::Save, "Save new private identity")
                    .name(Some("cratezip-identity.txt".into())),
            },
        }
    }

    fn execute(self, output: &Path, control: &ExtractionControl) -> anyhow::Result<Option<String>> {
        match self {
            Self::Seal(input, recipient) => {
                pq::seal_controlled(&input, output, &recipient, control).map(|()| None)
            }
            Self::Restore(input, key) => {
                pq::open_controlled(&input, output, &key, control).map(|()| None)
            }
            Self::Generate => pq::keygen(output).map(Some),
        }
    }
}

#[component]
pub(super) fn PostQuantum(active: bool, workspace: Workspace) -> Element {
    let state = PqState::new();
    if !active {
        return rsx! {};
    }
    rsx! {
        header { class: "toolbar",
            div { class: "title-block",
                h1 { "Post-quantum encryption" }
                p { "Seal and restore complete archives with hybrid age encryption." }
            }
        }
        section { class: "pane encryption", aria_label: "Post-quantum operations",
            OperationTabs { operation: state.operation, workspace }
            OperationFields { state, workspace }
            TransferButtons { state, workspace }
        }
    }
}

#[component]
fn OperationTabs(mut operation: Signal<Operation>, mut workspace: Workspace) -> Element {
    rsx! {
        div { class: "list-tools",
            div { class: "segmented", role: "group", aria_label: "Encryption operation",
                for (choice, label) in [
                    (Operation::Seal, "Seal archive"),
                    (Operation::Restore, "Open sealed archive"),
                    (Operation::Generate, "Generate identity"),
                ] {
                    button {
                        disabled: workspace.working(), aria_pressed: operation() == choice,
                        onclick: move |_| {
                            operation.set(choice);
                            workspace.notice.set(None);
                        },
                        "{label}"
                    }
                }
            }
        }
    }
}

#[component]
fn OperationFields(mut state: PqState, mut workspace: Workspace) -> Element {
    let recipient = state.recipient;
    let working = workspace.working();
    rsx! {
        div { class: "encryption-fields",
            match (state.operation)() {
                Operation::Seal => rsx! {
                    FilePicker { label: "Archive to seal", path: state.archive, workspace }
                    label { class: "encryption-field",
                        span { "Public recipient" }
                        input {
                            disabled: working, value: "{recipient}", placeholder: "age1pq1…",
                            spellcheck: "false", autocomplete: "off", autocapitalize: "none",
                            oninput: move |event| state.recipient.set(event.value()),
                        }
                    }
                },
                Operation::Restore => rsx! {
                    FilePicker { label: "Sealed archive", path: state.envelope, workspace }
                    FilePicker { label: "Private identity file", path: state.identity, workspace }
                },
                Operation::Generate => rsx! {
                    p { class: "muted", "Keep the private identity file and its backup secure. Share the public recipient to receive sealed archives." }
                    if let Some(public) = (state.generated_recipient)() {
                        label { class: "encryption-field",
                            span { "Public recipient" }
                            input { readonly: true, value: "{public}", spellcheck: "false" }
                        }
                        div {
                            button {
                                disabled: working,
                                onclick: move |_| {
                                    state.recipient.set(public.clone());
                                    state.operation.set(Operation::Seal);
                                    workspace.notice.set(None);
                                },
                                "Use recipient to seal an archive"
                            }
                        }
                    }
                },
            }
        }
    }
}

#[component]
fn TransferButtons(mut state: PqState, mut workspace: Workspace) -> Element {
    let working = workspace.working();
    let operation = (state.operation)();
    let label = match operation {
        Operation::Seal => "Seal and save…",
        Operation::Restore => "Restore and save…",
        Operation::Generate => "Generate and save…",
    };
    rsx! {
        div { class: "create-footer",
            if state.transfer.read().is_some() {
                button {
                    onclick: move |_| {
                        if let Some(control) = state.transfer.write().take() {
                            workspace.busy.set(Some(if control.cancel() { "Cancelling transfer…" } else { "Finishing transfer…" }));
                        }
                    },
                    "Cancel transfer"
                }
            }
            button {
                class: "primary", disabled: working || !state.ready(operation),
                onclick: move |_| state.perform(operation, workspace),
                "{label}"
            }
        }
    }
}

#[component]
fn FilePicker(
    label: &'static str,
    mut path: Signal<Option<PathBuf>>,
    workspace: Workspace,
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
                    aria_label: "Choose {label}", disabled: workspace.working(),
                    onclick: move |_| async move {
                        if workspace.working() {
                            return;
                        }
                        let directory = path.read().as_deref().and_then(Path::parent).map(Path::to_owned);
                        workspace.pick(
                            "Choosing a file…",
                            DialogRequest::new(DialogKind::File, label).directory(directory.as_deref()).choose_one(),
                            |file| path.set(Some(file)),
                        ).await;
                    },
                    "Choose file…"
                }
            }
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn cancelling_transfer_fixture(control: ExtractionControl) -> Element {
        let mut state = PqState::new();
        let mut workspace = Workspace::new(false);
        use_hook(move || {
            workspace.busy.set(Some("Sealing archive…"));
            state.transfer.set(Some(control));
        });
        rsx! {
            TransferButtons { state, workspace }
            p { "{(workspace.busy)().unwrap_or_default()}" }
        }
    }

    #[test]
    fn transfer_cancel_button_reports_running_and_publishing() {
        use super::super::ui_tests::{dispatch, vnode_text};
        use dioxus::core::NoOpMutations;
        use dioxus::html::{
            SerializedHtmlEventConverter, SerializedMouseData, set_event_converter,
        };
        set_event_converter(Box::new(SerializedHtmlEventConverter));
        for publishing in [false, true] {
            let control = ExtractionControl::default();
            if publishing {
                control.begin_publication().unwrap();
            }
            let mut dom = VirtualDom::new_with_props(cancelling_transfer_fixture, control.clone());
            dom.rebuild(&mut NoOpMutations);
            dispatch(
                &mut dom,
                "click",
                "Cancel transfer",
                Box::<SerializedMouseData>::default(),
            );
            let expected = if publishing {
                "Finishing transfer…"
            } else {
                "Cancelling transfer…"
            };
            let text = vnode_text(&dom, dom.base_scope().root_node());
            assert!(text.contains(expected));
            assert!(!text.contains("Cancel transfer"));
            assert_eq!(control.check_cancelled().is_ok(), publishing);
        }
    }

    #[test]
    fn transfer_requests_preserve_output_names() {
        let seal = Request::Seal("archive.zip".into(), "recipient".into());
        let restore = Request::Restore("archive.zip.AGE".into(), "identity.txt".into());
        assert_eq!(
            seal.details().dialog.name.as_deref(),
            Some("archive.zip.age")
        );
        assert_eq!(
            restore.details().dialog.name.as_deref(),
            Some("Restored archive.zip")
        );
        assert_eq!(
            Request::Generate.details().dialog.name.as_deref(),
            Some("cratezip-identity.txt")
        );
        assert_eq!(restored_name(Path::new("envelope")), "Restored archive");
    }
}
