use crate::{ArchiveInfo, EntryKind, Format};
use anyhow::{Context, Result};
use dioxus::core::Task;
use dioxus::desktop::{Config, LogicalSize, WindowBuilder, launch::launch_virtual_dom};
use dioxus::html::HasFileData;
use dioxus::prelude::*;
use futures_channel::{mpsc, oneshot};
use futures_util::StreamExt;
use rfd::AsyncFileDialog;
use std::cell::RefCell;
use std::collections::{BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;

#[cfg(target_os = "macos")]
#[path = "mac_services.rs"]
mod mac_services;
#[path = "desktop_pq.rs"]
mod post_quantum;
use post_quantum::PostQuantum;

const PAGE_SIZE: usize = 150;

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

pub fn launch(initial_action: Option<ShellAction>) {
    let (sender, receiver) = mpsc::unbounded();
    if let Some(action) = initial_action {
        let _ = sender.unbounded_send(action);
    }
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
    let mut dom = VirtualDom::new(app);
    let inbox: ShellInbox = Rc::new(RefCell::new(Some(receiver)));
    dom.insert_any_root_context(Box::new(inbox));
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

struct Opened {
    path: PathBuf,
    info: ArchiveInfo,
    names_locked: bool,
    selected: BTreeSet<String>,
}

enum Notice {
    Success(String),
    Error(String),
}

fn app() -> Element {
    let mut view = use_signal(|| View::Browse);
    let mut opened = use_signal(|| None::<Opened>);
    let mut filter = use_signal(String::new);
    let mut apple_volume = use_signal(|| None::<usize>);
    let mut archive_password = use_signal(String::new);
    let mut page = use_signal(|| 0usize);
    let mut busy = use_signal(|| None::<&'static str>);
    let mut extraction = use_signal(|| None::<crate::ExtractionControl>);
    let extraction_bytes = use_signal(|| 0u64);
    let mut notice = use_signal(|| None::<Notice>);
    let mut sources = use_signal(Vec::<PathBuf>::new);
    let mut format = use_signal(|| Format::SevenZip);
    let mut protect_new = use_signal(|| false);
    let mut encrypt_names = use_signal(|| true);
    let mut new_password = use_signal(String::new);
    let mut confirm_password = use_signal(String::new);
    let mut volume_mib = use_signal(String::new);
    let mut shell_actions = use_signal(VecDeque::<ShellAction>::new);
    let inbox = use_context::<ShellInbox>();
    use_future(move || {
        let receiver = inbox.borrow_mut().take();
        async move {
            if let Some(mut receiver) = receiver {
                while let Some(action) = receiver.next().await {
                    shell_actions.write().push_back(action);
                }
            }
        }
    });
    use_effect(move || {
        if busy.read().is_some() || shell_actions.read().is_empty() {
            return;
        }
        let Some(action) = shell_actions.write().pop_front() else {
            return;
        };
        let action = match action {
            ShellAction::Compress(path) => {
                add_sources(&mut sources.write(), [path]);
                view.set(View::Create);
                notice.set(None);
                return;
            }
            action => action,
        };
        busy.set(Some("Reading archive…"));
        notice.set(None);
        spawn(async move {
            view.set(View::Browse);
            archive_password.set(String::new());
            match action {
                ShellAction::Open(path) => match open_archive(path).await {
                    Ok(archive) => {
                        opened.set(Some(archive));
                        apple_volume.set(None);
                        filter.set(String::new());
                        page.set(0);
                    }
                    Err(error) => notice.set(Some(Notice::Error(format!("{error:#}")))),
                },
                action @ (ShellAction::ExtractHere(_) | ShellAction::ExtractTo(_)) => {
                    let (path, choose) = match action {
                        ShellAction::ExtractHere(path) => (path, false),
                        ShellAction::ExtractTo(path) => (path, true),
                        _ => unreachable!(),
                    };
                    match open_archive(path).await {
                        Ok(archive) if archive.info.password_protected => {
                            opened.set(Some(archive));
                            apple_volume.set(None);
                            filter.set(String::new());
                            page.set(0);
                            let button = if choose {
                                "Extract to…"
                            } else {
                                "Extract here"
                            };
                            notice.set(Some(Notice::Success(format!(
                                "Enter the archive password, then choose {button}."
                            ))));
                        }
                        Ok(archive) => {
                            let destination = if choose {
                                busy.set(Some("Choosing an extraction location…"));
                                let Some(destination) =
                                    pick_extraction_destination(&archive.path).await
                                else {
                                    busy.set(None);
                                    return;
                                };
                                Some(destination)
                            } else {
                                None
                            };
                            busy.set(Some("Extracting archive…"));
                            let (control, updates) = extraction_progress(extraction_bytes);
                            extraction.set(Some(control.clone()));
                            match background(move || {
                                crate::extract_selected_controlled(
                                    &archive.path,
                                    destination.as_deref(),
                                    Default::default(),
                                    &Default::default(),
                                    false,
                                    &control,
                                )
                            })
                            .await
                            {
                                Ok((output, count)) => {
                                    notice.set(Some(extracted_notice(&output, count)))
                                }
                                Err(error) => notice.set(Some(Notice::Error(format!("{error:#}")))),
                            }
                            updates.cancel();
                            extraction.set(None);
                        }
                        Err(error) => notice.set(Some(Notice::Error(format!("{error:#}")))),
                    }
                }
                ShellAction::Compress(_) => unreachable!(),
            }
            busy.set(None);
        });
    });
    let mut drop_archive = move |event: DragEvent, action: fn(PathBuf) -> ShellAction| {
        event.prevent_default();
        if busy.read().is_some() {
            return;
        }
        match crate::split::one_archive_selection(dropped_paths(&event)) {
            Ok(path) => shell_actions.write().push_back(action(path)),
            Err(error) => notice.set(Some(Notice::Error(error.to_string()))),
        }
    };
    let drop_sources = move |event: DragEvent| {
        event.prevent_default();
        if busy.read().is_some() {
            return;
        }
        let dropped = dropped_paths(&event);
        if dropped.is_empty() {
            notice.set(Some(Notice::Error(
                "Drop files or folders from your file manager.".into(),
            )));
            return;
        }
        add_sources(&mut sources.write(), dropped);
        notice.set(None);
        view.set(View::Create);
    };
    let working = busy().is_some();
    let current = opened.read();

    let open = move |_| async move {
        busy.set(Some("Choosing an archive…"));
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
                Ok(path) => shell_actions.write().push_back(ShellAction::Open(path)),
                Err(error) => notice.set(Some(Notice::Error(error.to_string()))),
            }
        }
        busy.set(None);
    };
    let open_sparse_bundle = move |_| async move {
        busy.set(Some("Choosing a sparse bundle…"));
        if let Some(folder) = AsyncFileDialog::new()
            .set_title("Choose an Apple .sparsebundle folder")
            .pick_folder()
            .await
        {
            shell_actions
                .write()
                .push_back(ShellAction::Open(folder.path().to_owned()));
        }
        busy.set(None);
    };
    let unlock_listing = move |_| async move {
        let Some(path) = opened.read().as_ref().map(|archive| archive.path.clone()) else {
            return;
        };
        let Some(password) = take_archive_password(&mut archive_password) else {
            notice.set(Some(Notice::Error(
                "Enter the archive password to list its contents.".into(),
            )));
            return;
        };
        busy.set(Some("Unlocking archive listing…"));
        notice.set(None);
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
                opened.set(Some(archive));
                apple_volume.set(None);
                page.set(0);
            }
            Err(error) => notice.set(Some(Notice::Error(format!("{error:#}")))),
        }
        busy.set(None);
    };
    let test = move |_| async move {
        let Some(path) = opened.read().as_ref().map(|archive| archive.path.clone()) else {
            return;
        };
        busy.set(Some("Testing archive integrity…"));
        notice.set(None);
        let password = take_archive_password(&mut archive_password);
        let selected = apple_volume();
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
            Ok(count) => notice.set(Some(Notice::Success(format!("Verified {count} entries")))),
            Err(error) => notice.set(Some(Notice::Error(format!("{error:#}")))),
        }
        busy.set(None);
    };
    let extract = move |choose_destination: bool| async move {
        let Some((path, selected_entries)) = opened
            .read()
            .as_ref()
            .map(|archive| (archive.path.clone(), archive.selected.clone()))
        else {
            return;
        };
        let mut selection = crate::Selection::default();
        for name in selected_entries {
            if let Err(error) = selection.add("--member", &name) {
                notice.set(Some(Notice::Error(error.to_string())));
                return;
            }
        }
        let destination = if choose_destination {
            busy.set(Some("Choosing an extraction location…"));
            let Some(folder) = pick_extraction_destination(&path).await else {
                busy.set(None);
                return;
            };
            Some(folder)
        } else {
            None
        };
        busy.set(Some("Extracting archive…"));
        notice.set(None);
        let password = take_archive_password(&mut archive_password);
        let selected = apple_volume();
        let (control, updates) = extraction_progress(extraction_bytes);
        extraction.set(Some(control.clone()));
        match background(move || {
            let options = crate::ArchiveReadOptions {
                password: password.as_deref(),
                apple_volume: selected,
                ..Default::default()
            };
            crate::extract_selected_controlled(
                &path,
                destination.as_deref(),
                options,
                &selection,
                false,
                &control,
            )
        })
        .await
        {
            Ok((output, count)) => notice.set(Some(extracted_notice(&output, count))),
            Err(error) => notice.set(Some(Notice::Error(format!("{error:#}")))),
        }
        updates.cancel();
        extraction.set(None);
        busy.set(None);
    };
    let add_files = move |_| async move {
        busy.set(Some("Choosing files…"));
        if let Some(files) = AsyncFileDialog::new()
            .set_title("Add files")
            .pick_files()
            .await
        {
            add_sources(
                &mut sources.write(),
                files.into_iter().map(|file| file.path().to_owned()),
            );
        }
        busy.set(None);
    };
    let add_folder = move |_| async move {
        busy.set(Some("Choosing a folder…"));
        if let Some(folder) = AsyncFileDialog::new()
            .set_title("Add folder")
            .pick_folder()
            .await
        {
            add_sources(&mut sources.write(), [folder.path().to_owned()]);
        }
        busy.set(None);
    };
    let create = move |_| async move {
        let items = sources.read().clone();
        let selected = format();
        let extension = selected.extension();
        let raw_size = volume_mib.read().trim().to_owned();
        let split_size =
            if raw_size.is_empty() || !matches!(selected, Format::SevenZip | Format::Zip) {
                None
            } else {
                match raw_size
                    .parse::<u64>()
                    .ok()
                    .and_then(|mib| mib.checked_mul(1024 * 1024))
                    .filter(|bytes| *bytes > 0)
                {
                    Some(bytes) => Some(bytes),
                    None => {
                        notice.set(Some(Notice::Error(
                            "Enter a positive whole number for the volume size.".into(),
                        )));
                        return;
                    }
                }
            };
        let protecting = protect_new() && matches!(selected, Format::Zip | Format::SevenZip);
        let hide_names = protecting && selected == Format::SevenZip && encrypt_names();
        if protecting
            && (new_password.read().is_empty() || *new_password.read() != *confirm_password.read())
        {
            notice.set(Some(Notice::Error(
                "Enter matching nonempty passwords.".into(),
            )));
            return;
        }
        busy.set(Some("Choosing where to save the archive…"));
        let mut dialog = AsyncFileDialog::new()
            .set_title("Save new archive")
            .set_file_name(format!("Archive.{extension}"));
        if let Some(parent) = items.first().and_then(|path| path.parent()) {
            dialog = dialog.set_directory(parent);
        }
        if let Some(file) = dialog.save_file().await {
            let mut path = file.path().to_owned();
            if Format::from_output_path(&path) != Some(selected) {
                path = path.with_added_extension(extension);
            }
            let label = if split_size.is_some() {
                path.with_added_extension("parts")
            } else {
                path.clone()
            };
            let label = label.display().to_string();
            busy.set(Some("Creating archive…"));
            notice.set(None);
            let password = if protecting {
                take_archive_password(&mut new_password)
            } else {
                None
            };
            confirm_password.set(String::new());
            match background(move || {
                let encryption =
                    password
                        .as_deref()
                        .map_or(crate::CreateEncryption::None, |password| {
                            crate::CreateEncryption::Password {
                                password,
                                hide_names,
                            }
                        });
                let (count, path) = if let Some(bytes) = split_size {
                    let name = path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .context("Use a Unicode file name for the split archive")?;
                    let folder = path.with_added_extension("parts");
                    let (count, _) =
                        crate::create_numbered(&items, &folder, name, bytes, encryption)?;
                    (count, folder.join(format!("{name}.001")))
                } else {
                    (
                        crate::create_with_encryption(&items, &path, encryption)?,
                        path,
                    )
                };
                let info = crate::inspect(&path)?;
                let names_locked = info.password_protected && info.entries.is_empty();
                Ok((
                    count,
                    Opened {
                        path,
                        info,
                        names_locked,
                        selected: BTreeSet::new(),
                    },
                ))
            })
            .await
            {
                Ok((count, archive)) => {
                    notice.set(Some(Notice::Success(format!(
                        "Archived {count} entries in {label}"
                    ))));
                    archive_password.set(String::new());
                    opened.set(Some(archive));
                    view.set(View::Browse);
                    filter.set(String::new());
                    page.set(0);
                    sources.set(Vec::new());
                }
                Err(error) => notice.set(Some(Notice::Error(format!("{error:#}")))),
            }
        }
        busy.set(None);
    };

    rsx! {
        div { class: "app",
            aside { class: "sidebar",
                div { class: "brand",
                    span { class: "brand-mark", aria_hidden: "true", dangerous_inner_html: include_str!("../assets/branding/CrateZip-mark.svg") }
                    span { "CrateZip" }
                }
                nav { aria_label: "Workspace",
                    button {
                        class: if view() == View::Browse { "nav-button active" } else { "nav-button" },
                        aria_current: if view() == View::Browse { "page" } else { "false" },
                        disabled: working,
                        onclick: move |_| view.set(View::Browse),
                        "Browse archive"
                    }
                    button {
                        class: if view() == View::Create { "nav-button active" } else { "nav-button" },
                        aria_current: if view() == View::Create { "page" } else { "false" },
                        disabled: working,
                        onclick: move |_| view.set(View::Create),
                        "Create archive"
                    }
                    button {
                        class: if view() == View::PostQuantum { "nav-button active" } else { "nav-button" },
                        aria_current: if view() == View::PostQuantum { "page" } else { "false" },
                        disabled: working,
                        onclick: move |_| {
                            view.set(View::PostQuantum);
                            notice.set(None);
                        },
                        "Post-quantum"
                    }
                }
                if let Some(archive) = current.as_ref() {
                    div { class: "sidebar-file", title: "{archive.path.display()}",
                        span { "Open archive" }
                        strong { "{file_name(&archive.path)}" }
                        if archive.info.packed_size == 0 && archive.info.format == crate::Format::SparseBundle {
                            span { "{archive.info.format}" }
                        } else {
                            span { "{archive.info.format} · {byte_size(archive.info.packed_size)}" }
                        }
                    }
                }
            }
            main {
                if view() != View::PostQuantum {
                    div { class: "drop-row", aria_label: "Drag and drop actions",
                        div { class: "drop-action", ondragover: move |event| event.prevent_default(),
                            ondrop: move |event| drop_archive(event, ShellAction::ExtractHere),
                            button { disabled: working, onclick: open, "Browse files…" }
                            if cfg!(any(windows, target_vendor = "apple", target_os = "linux", target_os = "android")) {
                                button { disabled: working, onclick: open_sparse_bundle, "Open sparse bundle…" }
                            }
                            span { "or drop an archive here to extract next to it" }
                        }
                        div { class: "drop-action", ondragover: move |event| event.prevent_default(),
                            ondrop: drop_sources,
                            button { disabled: working, onclick: move |_| view.set(View::Create), "Compress files…" }
                            span { "or drop files and folders here" }
                        }
                    }
                }
                if view() == View::Browse {
                    if let Some(archive) = current.as_ref() {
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
                                button { disabled: working, onclick: open, "Open" }
                                button { disabled: working, onclick: test, "Test" }
                                button { disabled: working, onclick: move |_| extract(true),
                                    if archive.selected.is_empty() { "Extract to…" } else { "Extract selected to…" }
                                }
                                button { class: "primary", disabled: working, onclick: move |_| extract(false),
                                    if archive.selected.is_empty() { "Extract here" } else { "Extract selected here" }
                                }
                            }
                        }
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
                            button { disabled: working, onclick: unlock_listing, "Show archive contents" }
                        }
                        {
                            let query = filter().trim().to_lowercase();
                            let selected_prefix = apple_volume().map(|n| format!("Volume {n}"));
                            let filtered: Vec<_> = archive.info.entries.iter().filter(|entry| {
                                let chosen = selected_prefix.as_ref().is_none_or(|prefix| {
                                    &entry.name == prefix || entry.name.strip_prefix(prefix).is_some_and(|tail| tail.starts_with('/'))
                                });
                                chosen && (query.is_empty() || entry.name.to_lowercase().contains(&query))
                            }).collect();
                            let total = filtered.len();
                            let pages = total.div_ceil(PAGE_SIZE).max(1);
                            let index = page().min(pages - 1);
                            rsx! {
                                section { class: "pane", aria_label: "Archive contents",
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
                                        if !query.is_empty() {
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
                                                    for entry in filtered.into_iter().skip(index * PAGE_SIZE).take(PAGE_SIZE) {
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
                    } else {
                        header { class: "toolbar",
                            div { class: "title-block",
                                h1 { "Browse archive" }
                                p { "Inspect, test, or extract an archive." }
                            }
                        }
                        section { class: "pane empty",
                            ondragover: move |event| event.prevent_default(),
                            ondrop: move |event| drop_archive(event, ShellAction::Open),
                            div { class: "archive-icon", aria_hidden: "true", span {} }
                            h2 { "Open an archive" }
                            p { "Drop or choose an archive. For split archives, use any part." }
                            button { class: "primary", disabled: working, onclick: open, "Choose archive…" }
                        }
                    }
                } else if view() == View::Create {
                    header { class: "toolbar",
                        div { class: "title-block",
                            h1 { "Create archive" }
                            p { "Pack files and folders into a new archive." }
                        }
                        div { class: "actions",
                            button { disabled: working, onclick: add_files, "Add files" }
                            button { disabled: working, onclick: add_folder, "Add folder" }
                        }
                    }
                    section { class: "pane", aria_label: "Archive sources",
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
                        div {
                            class: if sources.read().is_empty() { "drop-action source-drop source-drop-empty" } else { "drop-action source-drop" },
                            ondragover: move |event| event.prevent_default(),
                            ondrop: drop_sources,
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
                            button { class: "primary", disabled: working || sources.read().is_empty(), onclick: create, "Save archive…" }
                        }
                    }
                }
                PostQuantum { active: view() == View::PostQuantum, busy, notice }
                footer { class: "status",
                    if let Some(message) = busy() {
                        p { role: "status", class: "running",
                            if message == "Extracting archive…" && extraction_bytes() > 0 {
                                "Extracting archive… {byte_size(extraction_bytes())} staged"
                            } else {
                                "{message}"
                            }
                        }
                        if extraction.read().is_some() && message == "Extracting archive…" {
                            button {
                                onclick: move |_| {
                                    if let Some(control) = extraction.read().as_ref() {
                                        busy.set(Some(if control.cancel() {
                                            "Cancelling extraction…"
                                        } else {
                                            "Finishing extraction…"
                                        }));
                                    }
                                },
                                "Cancel extraction"
                            }
                        }
                    } else {
                        match notice.read().as_ref() {
                            Some(Notice::Error(message)) => rsx! { p { role: "alert", class: "error", "{message}" } },
                            Some(Notice::Success(message)) => rsx! { p { role: "status", class: "success", "{message}" } },
                            None => rsx! { p { role: "status", "Ready" } },
                        }
                    }
                }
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

fn add_sources(items: &mut Vec<PathBuf>, paths: impl IntoIterator<Item = PathBuf>) {
    for path in paths {
        if !items.contains(&path) {
            items.push(path);
        }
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
        let names_locked = info.password_protected && info.entries.is_empty();
        Ok(Opened {
            path,
            info,
            names_locked,
            selected: BTreeSet::new(),
        })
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

fn extracted_notice(path: &Path, count: crate::ExtractionReport) -> Notice {
    Notice::Success(format!("Extracted {count} to {}", path.display()))
}

fn take_archive_password(password: &mut Signal<String>) -> Option<Vec<u8>> {
    let value = std::mem::take(&mut *password.write());
    (!value.is_empty()).then(|| value.into_bytes())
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
