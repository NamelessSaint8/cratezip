use anyhow::{Context, Result};
use dioxus::desktop::{Config, LogicalSize, WindowBuilder, launch::launch_virtual_dom};
use dioxus::html::HasFileData;
use dioxus::prelude::*;
use futures_channel::{mpsc, oneshot};
use futures_util::StreamExt;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::rc::Rc;

#[cfg(target_os = "macos")]
#[path = "mac_services.rs"]
mod mac_services;
#[path = "desktop_pq.rs"]
mod post_quantum;
use post_quantum::PostQuantum;

mod browse;
mod create;
mod dialogs;
#[cfg(test)]
mod ui_tests;
use browse::{Browse, BrowseState};
use create::{Create, CreateState};

pub enum ShellAction {
    Open(PathBuf),
    ExtractHere(PathBuf),
    ExtractTo(PathBuf),
    Compress(PathBuf),
}

impl ShellAction {
    pub fn from_command(command: &str, path: PathBuf) -> Option<Self> {
        match command {
            "open" => Some(Self::Open(path)),
            "extract-here" => Some(Self::ExtractHere(path)),
            "extract-to" => Some(Self::ExtractTo(path)),
            "compress" => Some(Self::Compress(path)),
            _ => None,
        }
    }
}

type ShellInbox = Rc<RefCell<Option<mpsc::UnboundedReceiver<ShellAction>>>>;

fn workspace_dom(
    initial_action: Option<ShellAction>,
) -> (mpsc::UnboundedSender<ShellAction>, VirtualDom) {
    let (sender, receiver) = mpsc::unbounded();
    if let Some(action) = initial_action {
        let _ = sender.unbounded_send(action);
    }
    let mut dom = VirtualDom::new(app);
    let inbox: ShellInbox = Rc::new(RefCell::new(Some(receiver)));
    dom.insert_any_root_context(Box::new(inbox));
    (sender, dom)
}

pub fn launch(initial_action: Option<ShellAction>) {
    let (sender, dom) = workspace_dom(initial_action);
    #[cfg(not(target_os = "macos"))]
    let _shell_sender = sender;
    let window = WindowBuilder::new()
        .with_title("CrateZip")
        .with_inner_size(LogicalSize::new(1050, 680))
        .with_min_inner_size(LogicalSize::new(675, 480));
    let config = Config::new()
        .with_window(window)
        .with_background_color((16, 20, 27, 255))
        .with_custom_head(format!(
            "<style>{}</style>",
            include_str!("../assets/style.css")
        ));
    #[cfg(target_os = "linux")]
    let config = config.with_icon(
        dioxus::desktop::icon_from_memory(include_bytes!("../packaging/CrateZip.png"))
            .expect("Decode the bundled CrateZip window icon"),
    );
    #[cfg(target_os = "macos")]
    let config = config.with_on_window(move |window, _| {
        mac_services::register(sender.clone(), window);
    });
    #[cfg(target_os = "windows")]
    let config = match serialize_webview_startup(config) {
        Ok(config) => config,
        Err(error) => {
            rfd::MessageDialog::new()
                .set_title("CrateZip")
                .set_description(format!("Could not start the desktop window: {error:#}"))
                .set_level(rfd::MessageLevel::Error)
                .show();
            std::process::exit(1);
        }
    };
    launch_virtual_dom(dom, config);
}

#[cfg(target_os = "windows")]
fn serialize_webview_startup(config: Config) -> Result<Config> {
    use dioxus::desktop::tao::event::Event;
    use std::{env, fs};

    let app_data =
        PathBuf::from(env::var_os("LOCALAPPDATA").context("Find local app data")?).join("CrateZip");
    fs::create_dir_all(&app_data).context("Create the CrateZip local app data directory")?;
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(app_data.join("WebView2-startup.lock"))
        .context("Open the WebView2 startup lock")?;
    lock.lock().context("Lock WebView2 startup")?;

    // Explorer starts one process per archive. WebView2 can share the profile
    // after initialization, but starting two windows at once can fail.
    let mut lock = Some(lock);
    Ok(config.with_custom_event_handler(move |event, _| {
        // Dioxus constructs the first webview during StartCause::Init.
        if matches!(event, Event::MainEventsCleared) {
            drop(lock.take());
        }
    }))
}

#[derive(Clone, Copy, PartialEq)]
enum View {
    Browse,
    Create,
    PostQuantum,
}

enum Notice {
    Success(String),
    Extracted(PathBuf, crate::ExtractionReport),
    Error(String),
}

#[derive(Clone, Copy, PartialEq)]
struct Workspace {
    view: Signal<View>,
    busy: Signal<Option<&'static str>>,
    creation: Signal<Option<crate::creation_progress::CreationUpdate>>,
    notice: Signal<Option<Notice>>,
    shell_actions: Signal<VecDeque<ShellAction>>,
}

impl Workspace {
    fn new() -> Self {
        Self {
            view: use_signal(|| View::Browse),
            busy: use_signal(|| None::<&'static str>),
            creation: use_signal(|| None),
            notice: use_signal(|| None::<Notice>),
            shell_actions: use_signal(VecDeque::new),
        }
    }

    async fn choose<T>(
        mut self,
        message: &'static str,
        picker: impl std::future::Future<Output = Option<T>>,
    ) -> Option<T> {
        self.busy.set(Some(message));
        let result = picker.await;
        // A selected path can start another job immediately. Keep the
        // workspace occupied until that caller has accepted the selection.
        if result.is_none() {
            self.busy.set(None);
        }
        result
    }

    async fn pick<T>(
        mut self,
        message: &'static str,
        picker: impl std::future::Future<Output = Option<T>>,
        accept: impl FnOnce(T),
    ) {
        if let Some(selection) = self.choose(message, picker).await {
            accept(selection);
            self.busy.set(None);
        }
    }

    async fn run<T: Send + 'static>(
        mut self,
        message: &'static str,
        job: impl FnOnce() -> Result<T> + Send + 'static,
        success: impl FnOnce(T),
    ) {
        self.busy.set(Some(message));
        self.notice.set(None);
        match background(job).await {
            Ok(value) => success(value),
            Err(error) => self.error(format!("{error:#}")),
        }
        self.busy.set(None);
    }

    fn success(mut self, message: String) {
        self.notice.set(Some(Notice::Success(message)));
    }

    fn extracted(mut self, path: PathBuf, report: crate::ExtractionReport) {
        self.notice.set(Some(Notice::Extracted(path, report)));
    }

    fn working(self) -> bool {
        self.busy.read().is_some()
    }

    fn error(mut self, error: impl std::fmt::Display) {
        self.notice.set(Some(Notice::Error(error.to_string())));
    }

    fn enqueue(mut self, action: ShellAction) {
        self.shell_actions.write().push_back(action);
    }
}

fn app() -> Element {
    let workspace = Workspace::new();
    let browse = BrowseState::new();
    let create = CreateState::new();
    use_shell_actions(workspace, browse, create);
    let view = workspace.view;
    rsx! {
        div { class: "app",
            Sidebar { workspace }
            main {
                match view() {
                    View::Browse => rsx! { Browse { workspace, state: browse } },
                    View::Create => rsx! { Create { workspace, state: create, browse } },
                    View::PostQuantum => rsx! {},
                }
                PostQuantum { active: view() == View::PostQuantum, workspace }
                if view() != View::PostQuantum {
                    DropActions { workspace, create }
                }
                Status { workspace, browse }
            }
        }
    }
}

fn use_shell_actions(mut workspace: Workspace, browse: BrowseState, mut create: CreateState) {
    let inbox = use_context::<ShellInbox>();
    use_future(move || {
        let receiver = inbox.borrow_mut().take();
        async move {
            if let Some(mut receiver) = receiver {
                while let Some(action) = receiver.next().await {
                    workspace.enqueue(action);
                }
            }
        }
    });
    use_effect(move || {
        if workspace.working() || workspace.shell_actions.read().is_empty() {
            return;
        }
        let Some(action) = workspace.shell_actions.write().pop_front() else {
            return;
        };
        let (path, extract_with_picker) = match action {
            ShellAction::Compress(path) => {
                create.add_sources([path]);
                workspace.view.set(View::Create);
                workspace.notice.set(None);
                return;
            }
            ShellAction::Open(path) => (path, None),
            ShellAction::ExtractHere(path) => (path, Some(false)),
            ShellAction::ExtractTo(path) => (path, Some(true)),
        };
        workspace.busy.set(Some("Reading archive…"));
        workspace.notice.set(None);
        spawn(async move {
            workspace.view.set(View::Browse);
            browse.clear_password();
            browse
                .open_shell(workspace, path, extract_with_picker)
                .await;
            workspace.busy.set(None);
        });
    });
}

#[component]
fn Sidebar(mut workspace: Workspace) -> Element {
    let view = workspace.view;
    let working = workspace.working();
    rsx! {
        aside { class: "sidebar",
            div { class: "brand",
                span { class: "brand-mark", aria_hidden: "true", dangerous_inner_html: include_str!("../assets/branding/CrateZip-mark.svg") }
                span { "CrateZip" }
            }
            nav { aria_label: "Workspace",
                for (choice, label) in [(View::Browse, "Browse archive"), (View::Create, "Create archive"), (View::PostQuantum, "Post-quantum")] {
                    button {
                        class: if view() == choice { "nav-button active" } else { "nav-button" },
                        aria_current: if view() == choice { "page" } else { "false" },
                        disabled: working,
                        onclick: move |_| {
                            workspace.view.set(choice);
                            if choice == View::PostQuantum {
                                workspace.notice.set(None);
                            }
                        },
                        "{label}"
                    }
                }
            }
        }
    }
}

#[component]
fn DropActions(workspace: Workspace, create: CreateState) -> Element {
    let working = workspace.working();
    rsx! {
        div { class: "drop-row", role: "group", aria_label: "Archive shortcuts",
            div { class: "drop-action", ondragover: move |event| event.prevent_default(),
                ondrop: move |event| browse::drop_archive(workspace, event, ShellAction::ExtractHere),
                "Drop to extract here"
            }
            if (workspace.view)() == View::Browse {
                div { class: "drop-action", ondragover: move |event| event.prevent_default(),
                    ondrop: move |event| create.drop_sources(workspace, event),
                    "Drop files to compress"
                }
            }
            if cfg!(any(windows, target_vendor = "apple", target_os = "linux", target_os = "android")) {
                button { disabled: working, onclick: move |_| browse::pick_sparse_bundle(workspace), "Open sparse bundle…" }
            }
        }
    }
}

#[component]
fn Status(workspace: Workspace, browse: BrowseState) -> Element {
    let busy = workspace.busy;
    let notice = workspace.notice;
    rsx! {
        footer { class: "status",
            if let Some(update) = (workspace.creation)() {
                CreationStatus { update }
            } else if let Some(message) = busy() {
                RunningStatus { workspace, browse, message }
            } else {
                match notice.read().as_ref() {
                    Some(Notice::Error(message)) => rsx! { p { role: "alert", class: "error", "{message}" } },
                    Some(Notice::Success(message)) => rsx! { p { role: "status", class: "success", "{message}" } },
                    Some(Notice::Extracted(path, report)) => {
                        let path = path.clone();
                        rsx! {
                            div { class: "extraction-result",
                                p { role: "status", class: "success", "Extracted {report} to {path.display()}" }
                                button { onclick: move |_| show_extracted(workspace, path.clone()), "Show extracted files" }
                            }
                        }
                    }
                    None => rsx! { p { role: "status", "Ready" } },
                }
            }
        }
    }
}

async fn show_extracted(workspace: Workspace, path: PathBuf) {
    let open = move || {
        let path = std::path::absolute(path)?;
        anyhow::ensure!(
            path.is_dir(),
            "The extracted folder is unavailable at {}",
            path.display()
        );
        open_directory(&path)
            .with_context(|| format!("Could not open the extracted folder at {}", path.display()))
    };
    // The Windows desktop thread already has the OLE apartment Explorer needs.
    #[cfg(windows)]
    let result = open();
    #[cfg(not(windows))]
    let result = background(open).await;
    if let Err(error) = result {
        workspace.error(format!("{error:#}"));
    }
}

#[cfg(windows)]
fn open_directory(path: &Path) -> Result<()> {
    use std::{os::windows::ffi::OsStrExt, ptr::null};
    use windows_sys::{
        Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
        w,
    };

    let directory: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    // The verb and directory are NUL-terminated, and the optional arguments are null.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            w!("explore"),
            directory.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    } as isize;
    anyhow::ensure!(result > 32, "Explorer returned error {result}");
    Ok(())
}

#[cfg(not(windows))]
fn open_directory(path: &Path) -> Result<()> {
    let program = if cfg!(target_os = "macos") {
        "/usr/bin/open"
    } else {
        "xdg-open"
    };
    let status = std::process::Command::new(program)
        .arg(path.join(""))
        .status()?;
    anyhow::ensure!(status.success(), "The file manager returned {status}");
    Ok(())
}

#[component]
fn CreationStatus(update: crate::creation_progress::CreationUpdate) -> Element {
    use crate::creation_progress::{CreationStage, CreationUpdate};
    let (message, input) = match update {
        CreationUpdate::Preparing => ("Scanning archive sources…", None),
        CreationUpdate::Writing {
            bytes,
            total,
            stage,
        } => (
            match stage {
                CreationStage::Source => "Creating archive…",
                CreationStage::Volumes => "Writing archive volumes…",
            },
            total.filter(|total| *total > 0).map(|total| (bytes, total)),
        ),
        CreationUpdate::Finalizing => ("Saving archive…", None),
    };
    rsx! {
        p { role: "status", class: "running", "{message}" }
        if let Some((bytes, total)) = input {
            progress {
                class: "archive-progress", aria_label: "Archive input processed",
                max: "{total}", value: "{bytes}",
            }
            span { "{byte_size(bytes)} of {byte_size(total)} processed" }
        } else {
            progress { class: "archive-progress", aria_label: "{message}" }
        }
    }
}

#[component]
fn RunningStatus(mut workspace: Workspace, browse: BrowseState, message: &'static str) -> Element {
    let extraction = browse.extraction;
    let extracting = message == "Extracting archive…";
    let display = if extracting && (browse.extraction_bytes)() > 0 {
        format!(
            "Extracting archive… {} staged",
            byte_size((browse.extraction_bytes)())
        )
    } else {
        message.to_owned()
    };
    rsx! {
        p { role: "status", class: "running", "{display}" }
        if extracting && extraction.read().is_some() {
            button {
                onclick: move |_| {
                    if let Some(control) = extraction.read().as_ref() {
                        workspace.busy.set(Some(if control.cancel() {
                            "Cancelling extraction…"
                        } else {
                            "Finishing extraction…"
                        }));
                    }
                },
                "Cancel extraction"
            }
        }
    }
}

fn dropped_paths(event: &DragEvent) -> Vec<PathBuf> {
    event
        .data()
        .files()
        .into_iter()
        .map(|file| file.path())
        .filter(|path| path.is_absolute())
        .collect()
}

async fn background<T: Send + 'static>(
    job: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    let (sender, receiver) = oneshot::channel();
    std::thread::Builder::new()
        .name("seven-archive".into())
        .spawn(move || {
            let _ = sender.send(job());
        })
        .context("Start archive worker")?;
    receiver
        .await
        .context("Archive worker exited unexpectedly")?
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

fn byte_size(size: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = size as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{size} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dioxus::core::Mutation;

    #[test]
    fn shell_compression_queue_updates_create_sources() {
        let (sender, mut dom) = workspace_dom(None);
        dom.rebuild_in_place();
        dom.render_immediate_to_vec();

        for name in ["first.txt", "second.txt", "first.txt"] {
            sender
                .unbounded_send(ShellAction::Compress(PathBuf::from(name)))
                .unwrap();
        }
        let mut edits = dom.render_immediate_to_vec().edits;
        edits.extend(dom.render_immediate_to_vec().edits);
        for name in ["first.txt", "second.txt", "2 selected"] {
            assert!(
                edits.iter().any(
                    |edit| matches!(edit, Mutation::CreateTextNode { value, .. } | Mutation::SetText { value, .. } if value == name)
                ),
                "Missing source text {name}"
            );
        }
    }
}
