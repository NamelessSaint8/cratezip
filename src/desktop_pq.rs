use super::dialogs::{DialogKind, DialogRequest};
use super::{Notice, background, file_name};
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
        match operation {
            Operation::Seal => {
                self.archive.read().is_some() && !self.recipient.read().trim().is_empty()
            }
            Operation::Restore => self.envelope.read().is_some() && self.identity.read().is_some(),
            Operation::Generate => true,
        }
    }

    async fn perform(
        self,
        operation: Operation,
        busy: Signal<Option<&'static str>>,
        notice: Signal<Option<Notice>>,
    ) {
        match operation {
            Operation::Seal => self.run_transfer(self.seal_request(), busy, notice).await,
            Operation::Restore => {
                self.run_transfer(self.restore_request(), busy, notice)
                    .await
            }
            Operation::Generate => self.generate_identity(busy, notice).await,
        }
    }

    fn seal_request(self) -> Option<TransferRequest> {
        let input = (self.archive)()?;
        let recipient = self.recipient.read().trim().to_owned();
        if recipient.is_empty() {
            return None;
        }
        Some(TransferRequest {
            input,
            method: TransferMethod::Seal(recipient),
        })
    }

    fn restore_request(self) -> Option<TransferRequest> {
        Some(TransferRequest {
            input: (self.envelope)()?,
            method: TransferMethod::Restore((self.identity)()?),
        })
    }

    async fn run_transfer(
        mut self,
        request: Option<TransferRequest>,
        mut busy: Signal<Option<&'static str>>,
        mut notice: Signal<Option<Notice>>,
    ) {
        if busy.read().is_some() {
            return;
        }
        let Some(request) = request else { return };
        let labels = request.labels();
        notice.set(None);
        busy.set(Some(labels.choosing));
        if let Some(output) =
            save_path(labels.title, &request.output_name(), request.input.parent()).await
        {
            busy.set(Some(labels.working));
            let label = output.display().to_string();
            let control = ExtractionControl::default();
            self.transfer.set(Some(control.clone()));
            match background(move || request.execute(&output, &control)).await {
                Ok(()) => notice.set(Some(Notice::Success(format!("{}{label}", labels.success)))),
                Err(error) => notice.set(Some(Notice::Error(format!("{error:#}")))),
            }
        }
        self.transfer.set(None);
        busy.set(None);
    }

    async fn generate_identity(
        mut self,
        mut busy: Signal<Option<&'static str>>,
        mut notice: Signal<Option<Notice>>,
    ) {
        if busy.read().is_some() {
            return;
        }
        notice.set(None);
        busy.set(Some("Choosing where to save the private identity…"));
        if let Some(output) =
            save_path("Save new private identity", "cratezip-identity.txt", None).await
        {
            busy.set(Some("Generating identity…"));
            let label = output.display().to_string();
            match background(move || pq::keygen(&output)).await {
                Ok(public) => {
                    self.generated_recipient.set(Some(public));
                    notice.set(Some(Notice::Success(format!(
                        "Saved private identity to {label}"
                    ))));
                }
                Err(error) => notice.set(Some(Notice::Error(format!("{error:#}")))),
            }
        }
        busy.set(None);
    }
}

struct TransferRequest {
    input: PathBuf,
    method: TransferMethod,
}

enum TransferMethod {
    Seal(String),
    Restore(PathBuf),
}

struct TransferLabels {
    choosing: &'static str,
    title: &'static str,
    working: &'static str,
    success: &'static str,
}

impl TransferRequest {
    fn labels(&self) -> TransferLabels {
        match self.method {
            TransferMethod::Seal(_) => TransferLabels {
                choosing: "Choosing where to save the sealed archive…",
                title: "Save new sealed archive",
                working: "Sealing archive…",
                success: "Sealed archive saved to ",
            },
            TransferMethod::Restore(_) => TransferLabels {
                choosing: "Choosing where to save the restored archive…",
                title: "Save new restored archive",
                working: "Authenticating and restoring archive…",
                success: "Restored archive to ",
            },
        }
    }

    fn output_name(&self) -> String {
        match self.method {
            TransferMethod::Seal(_) => format!("{}.age", file_name(&self.input)),
            TransferMethod::Restore(_) => restored_name(&self.input),
        }
    }

    fn execute(self, output: &Path, control: &ExtractionControl) -> anyhow::Result<()> {
        match self.method {
            TransferMethod::Seal(recipient) => {
                pq::seal_controlled(&self.input, output, &recipient, control)
            }
            TransferMethod::Restore(key) => pq::open_controlled(&self.input, output, &key, control),
        }
    }
}

#[component]
pub(super) fn PostQuantum(
    active: bool,
    busy: Signal<Option<&'static str>>,
    notice: Signal<Option<Notice>>,
) -> Element {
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
            OperationTabs { operation: state.operation, busy, notice }
            OperationFields { state, busy, notice }
            TransferButtons { state, busy, notice }
        }
    }
}

#[component]
fn OperationTabs(
    mut operation: Signal<Operation>,
    busy: Signal<Option<&'static str>>,
    mut notice: Signal<Option<Notice>>,
) -> Element {
    rsx! {
        div { class: "list-tools",
            div { class: "segmented", role: "group", aria_label: "Encryption operation",
                for (choice, label) in [
                    (Operation::Seal, "Seal archive"),
                    (Operation::Restore, "Open sealed archive"),
                    (Operation::Generate, "Generate identity"),
                ] {
                    button {
                        disabled: busy().is_some(), aria_pressed: operation() == choice,
                        onclick: move |_| {
                            operation.set(choice);
                            notice.set(None);
                        },
                        "{label}"
                    }
                }
            }
        }
    }
}

#[component]
fn OperationFields(
    mut state: PqState,
    busy: Signal<Option<&'static str>>,
    mut notice: Signal<Option<Notice>>,
) -> Element {
    let recipient = state.recipient;
    let working = busy().is_some();
    rsx! {
        div { class: "encryption-fields",
            match (state.operation)() {
                Operation::Seal => rsx! {
                    FilePicker { label: "Archive to seal", path: state.archive, busy }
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
                    FilePicker { label: "Sealed archive", path: state.envelope, busy }
                    FilePicker { label: "Private identity file", path: state.identity, busy }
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
                                    notice.set(None);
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
fn TransferButtons(
    mut state: PqState,
    mut busy: Signal<Option<&'static str>>,
    notice: Signal<Option<Notice>>,
) -> Element {
    let working = busy().is_some();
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
                            busy.set(Some(if control.cancel() { "Cancelling transfer…" } else { "Finishing transfer…" }));
                        }
                    },
                    "Cancel transfer"
                }
            }
            button {
                class: "primary", disabled: working || !state.ready(operation),
                onclick: move |_| state.perform(operation, busy, notice),
                "{label}"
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
                        let directory = path.read().as_deref().and_then(Path::parent).map(Path::to_owned);
                        if let Some(file) = DialogRequest::new(DialogKind::File, label).directory(directory.as_deref()).choose_one().await {
                            path.set(Some(file));
                        }
                        busy.set(None);
                    },
                    "Choose file…"
                }
            }
        }
    }
}

async fn save_path(title: &'static str, name: &str, directory: Option<&Path>) -> Option<PathBuf> {
    DialogRequest::new(DialogKind::Save, title)
        .name(Some(name.to_owned()))
        .directory(directory)
        .choose_one()
        .await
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
        let busy = use_signal(|| Some("Sealing archive…"));
        let notice = use_signal(|| None::<Notice>);
        use_hook(move || state.transfer.set(Some(control)));
        rsx! {
            TransferButtons { state, busy, notice }
            p { "{busy().unwrap_or_default()}" }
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
        let seal = TransferRequest {
            input: "archive.zip".into(),
            method: TransferMethod::Seal("recipient".into()),
        };
        let restore = TransferRequest {
            input: "archive.zip.AGE".into(),
            method: TransferMethod::Restore("identity.txt".into()),
        };
        assert_eq!(seal.output_name(), "archive.zip.age");
        assert_eq!(restore.output_name(), "Restored archive.zip");
        assert_eq!(restored_name(Path::new("envelope")), "Restored archive");
    }
}
