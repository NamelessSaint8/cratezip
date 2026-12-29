mod reveal;
mod selection;

use super::dialogs::{DialogKind, DialogRequest, DialogService};
use super::*;
use dioxus::core::{
    AttributeValue, DynamicNode, ElementId, NoOpMutations, TemplateAttribute, TemplateNode, VNode,
};
use dioxus::html::{
    PlatformEventData, SerializedDataTransfer, SerializedDragData, SerializedFileData,
    SerializedFormData, SerializedHtmlEventConverter, SerializedMouseData, set_event_converter,
};
use std::{
    any::Any,
    fs,
    time::{Duration, Instant},
};

struct DialogAnswer {
    kind: DialogKind,
    title: &'static str,
    paths: Option<Vec<PathBuf>>,
    release: Option<oneshot::Receiver<()>>,
}

struct Ui {
    dom: VirtualDom,
    sender: mpsc::UnboundedSender<ShellAction>,
    answers: Rc<RefCell<VecDeque<DialogAnswer>>>,
    requests: Rc<RefCell<Vec<DialogRequest>>>,
}

impl Ui {
    fn new() -> Self {
        Self::with_initial_action(None)
    }

    fn with_initial_action(initial_action: Option<ShellAction>) -> Self {
        Self::with_folder_grants(initial_action, false)
    }

    fn with_folder_grants(initial_action: Option<ShellAction>, folder_grants: bool) -> Self {
        set_event_converter(Box::new(SerializedHtmlEventConverter));
        let (sender, mut dom) = workspace_dom(initial_action, folder_grants);
        let answers: Rc<RefCell<VecDeque<DialogAnswer>>> = Rc::new(RefCell::new(VecDeque::new()));
        let script = answers.clone();
        let requests = Rc::new(RefCell::new(Vec::new()));
        let recorded = requests.clone();
        let service = DialogService(Rc::new(move |request: DialogRequest| {
            let answer = script
                .borrow_mut()
                .pop_front()
                .expect("Unexpected file dialog");
            assert_eq!((request.kind, request.title), (answer.kind, answer.title));
            recorded.borrow_mut().push(request);
            Box::pin(async move {
                if let Some(release) = answer.release {
                    release.await.unwrap();
                }
                answer.paths
            })
        }));
        dom.insert_any_root_context(Box::new(service));
        dom.rebuild(&mut NoOpMutations);
        dom.render_immediate_to_vec();
        Self {
            dom,
            sender,
            answers,
            requests,
        }
    }

    fn answer(&self, kind: DialogKind, title: &'static str, paths: Option<Vec<PathBuf>>) {
        self.answers.borrow_mut().push_back(DialogAnswer {
            kind,
            title,
            paths,
            release: None,
        });
    }

    fn hold_answer(
        &self,
        kind: DialogKind,
        title: &'static str,
        paths: Option<Vec<PathBuf>>,
    ) -> oneshot::Sender<()> {
        let (sender, receiver) = oneshot::channel();
        self.answers.borrow_mut().push_back(DialogAnswer {
            kind,
            title,
            paths,
            release: Some(receiver),
        });
        sender
    }

    fn shell(&self, command: &str, path: PathBuf) {
        self.sender
            .unbounded_send(ShellAction::from_command(command, path).unwrap())
            .unwrap();
    }

    fn click(&mut self, label: &str) {
        self.event("click", label, Box::<SerializedMouseData>::default());
    }

    fn click_with(&mut self, label: &str, modifiers: Modifiers) {
        use dioxus::html::geometry::Coordinates;
        let coordinates = Coordinates::new(
            (0., 0.).into(),
            (0., 0.).into(),
            (0., 0.).into(),
            (0., 0.).into(),
        );
        let data = SerializedMouseData::new(None, Default::default(), coordinates, modifiers);
        self.event("click", label, Box::new(data));
    }

    fn form(&mut self, event: &str, label: &str, value: &str) {
        self.event(
            event,
            label,
            Box::new(SerializedFormData::new(value.to_owned(), Vec::new())),
        );
    }

    fn drop_files(&mut self, label: &str, paths: &[PathBuf]) {
        let files = paths
            .iter()
            .map(|path| SerializedFileData {
                path: path.clone(),
                ..SerializedFileData::empty()
            })
            .collect();
        let data = SerializedDragData {
            mouse: Default::default(),
            data_transfer: SerializedDataTransfer {
                items: Vec::new(),
                files,
                effect_allowed: "copy".into(),
                drop_effect: "copy".into(),
            },
        };
        self.event("dragover", label, Box::new(data.clone()));
        self.event("drop", label, Box::new(data));
    }

    fn event(&mut self, event: &str, label: &str, data: Box<dyn Any>) {
        dispatch(&mut self.dom, event, label, data);
    }

    fn text(&self) -> String {
        vnode_text(&self.dom, self.dom.base_scope().root_node())
    }

    fn wait(&mut self, expected: &str) {
        let start = Instant::now();
        loop {
            self.dom.render_immediate_to_vec();
            if self.text().contains(expected) {
                return;
            }
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "Missing {expected:?}; rendered {}",
                self.text()
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn last_request(&self) -> DialogRequest {
        self.requests.borrow().last().unwrap().clone()
    }

    fn dialogs_complete(&self) {
        assert!(
            self.answers.borrow().is_empty(),
            "A scheduled dialog was never shown"
        );
    }
}

pub(super) fn dispatch(dom: &mut VirtualDom, event: &str, label: &str, data: Box<dyn Any>) {
    dom.render_immediate_to_vec();
    let root = dom.base_scope().root_node();
    let query = ControlQuery { dom, event, label };
    let id = query.find(root).unwrap_or_else(|| {
        panic!(
            "Missing {event} control {label:?}; rendered {}",
            vnode_text(dom, root)
        )
    });
    dom.runtime().handle_event(
        event,
        Event::new(Rc::new(PlatformEventData::new(data)) as Rc<dyn Any>, true),
        id,
    );
    dom.render_immediate_to_vec();
}

pub(super) fn vnode_text(dom: &VirtualDom, vnode: &VNode) -> String {
    vnode
        .template
        .roots
        .iter()
        .map(|node| node_text(dom, vnode, node))
        .collect::<Vec<_>>()
        .join(" ")
}

fn node_text(dom: &VirtualDom, vnode: &VNode, node: &TemplateNode) -> String {
    match node {
        TemplateNode::Text { text } => text.to_string(),
        TemplateNode::Element { children, .. } => children
            .iter()
            .map(|child| node_text(dom, vnode, child))
            .collect::<Vec<_>>()
            .join(" "),
        TemplateNode::Dynamic { id } => dynamic_text(dom, vnode, *id),
    }
}

fn dynamic_text(dom: &VirtualDom, vnode: &VNode, id: usize) -> String {
    match &vnode.dynamic_nodes[id] {
        DynamicNode::Text(text) => text.value.clone(),
        DynamicNode::Fragment(nodes) => nodes
            .iter()
            .map(|node| vnode_text(dom, node))
            .collect::<Vec<_>>()
            .join(" "),
        DynamicNode::Component(component) => component
            .mounted_scope(id, vnode, dom)
            .and_then(|scope| scope.try_root_node())
            .map_or_else(String::new, |node| vnode_text(dom, node)),
        DynamicNode::Placeholder(_) => String::new(),
    }
}

fn template_at<'a>(vnode: &'a VNode, path: &[u8]) -> Option<&'a TemplateNode> {
    let (&root, rest) = path.split_first()?;
    let mut node = vnode.template.roots.get(root as usize)?;
    for &index in rest {
        let TemplateNode::Element { children, .. } = node else {
            return None;
        };
        node = children.get(index as usize)?;
    }
    Some(node)
}

fn attribute_text(vnode: &VNode, node: &TemplateNode, name: &str) -> Option<String> {
    let TemplateNode::Element { attrs, .. } = node else {
        return None;
    };
    attrs.iter().find_map(|attr| match attr {
        TemplateAttribute::Static {
            name: key, value, ..
        } if *key == name => Some(value.to_string()),
        TemplateAttribute::Dynamic { id } => dynamic_attribute_text(vnode, *id, name),
        _ => None,
    })
}

fn dynamic_attribute_text(vnode: &VNode, id: usize, name: &str) -> Option<String> {
    vnode.dynamic_attrs[id]
        .iter()
        .find_map(|attribute| match &attribute.value {
            AttributeValue::Text(value) if attribute.name == name => Some(value.clone()),
            _ => None,
        })
}

struct ControlQuery<'a> {
    dom: &'a VirtualDom,
    event: &'a str,
    label: &'a str,
}

impl ControlQuery<'_> {
    fn find(&self, vnode: &VNode) -> Option<ElementId> {
        self.local(vnode).or_else(|| {
            vnode
                .dynamic_nodes
                .iter()
                .enumerate()
                .find_map(|(index, node)| self.find_child(vnode, index, node))
        })
    }

    fn local(&self, vnode: &VNode) -> Option<ElementId> {
        let event_name = format!("on{}", self.event);
        let index = vnode
            .dynamic_attrs
            .iter()
            .enumerate()
            .find_map(|(index, attrs)| {
                let listens = attrs.iter().any(|attr| {
                    attr.name == event_name && matches!(attr.value, AttributeValue::Listener(_))
                });
                (listens && self.label_matches(vnode, vnode.template.attr_paths[index]))
                    .then_some(index)
            })?;
        vnode.mounted_dynamic_attribute(index, self.dom)
    }

    fn find_child(&self, vnode: &VNode, index: usize, node: &DynamicNode) -> Option<ElementId> {
        match node {
            DynamicNode::Fragment(nodes) => nodes.iter().find_map(|node| self.find(node)),
            DynamicNode::Component(component) => component
                .mounted_scope(index, vnode, self.dom)
                .and_then(|scope| scope.try_root_node())
                .and_then(|node| self.find(node)),
            _ => None,
        }
    }

    fn label_matches(&self, vnode: &VNode, path: &[u8]) -> bool {
        let Some(node) = template_at(vnode, path) else {
            return false;
        };
        if ["aria-label", "placeholder"]
            .iter()
            .any(|name| attribute_text(vnode, node, name).as_deref() == Some(self.label))
        {
            return true;
        }
        let content = node_text(self.dom, vnode, node);
        if matches!(self.event, "dragover" | "drop") {
            return content.contains(self.label);
        }
        if self.event == "click"
            && let TemplateNode::Element {
                tag: "tr",
                children,
                ..
            } = node
        {
            return children
                .iter()
                .any(|cell| attribute_text(vnode, cell, "title").as_deref() == Some(self.label));
        }
        content.trim() == self.label || self.wrapped_label(vnode, path)
    }

    fn wrapped_label(&self, vnode: &VNode, path: &[u8]) -> bool {
        let Some(TemplateNode::Element {
            tag: "label",
            children,
            ..
        }) = template_at(vnode, &path[..path.len() - 1])
        else {
            return false;
        };
        children
            .iter()
            .any(|child| matches!(child, TemplateNode::Text { text } if text.trim() == self.label))
    }
}

fn zip_fixture(root: &Path) -> PathBuf {
    let folder = root.join("source");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("alpha.txt"), b"alpha").unwrap();
    fs::write(folder.join("beta.txt"), b"beta").unwrap();
    let archive = root.join("fixture.zip");
    crate::create(&[folder], &archive).unwrap();
    archive
}

#[test]
fn browse_picker_filter_test_and_selected_extraction() {
    let temp = tempfile::tempdir().unwrap();
    let archive = zip_fixture(temp.path());
    let mut ui = Ui::new();
    ui.answer(
        DialogKind::Files,
        "Open an archive or select parts of one archive",
        None,
    );
    ui.click("Choose archive…");
    ui.wait("Open an archive");
    ui.answer(
        DialogKind::Files,
        "Open an archive or select parts of one archive",
        Some(vec![archive.clone()]),
    );
    ui.click("Choose archive…");
    ui.wait("source/alpha.txt");
    ui.click("Test");
    ui.wait("Verified 3 entries");
    ui.form("input", "Filter contents", "ALPHA");
    ui.wait("1 matches");
    assert!(!ui.text().contains("source/beta.txt"));
    for selected in [true, false, true, false, true] {
        ui.click("source/alpha.txt");
        assert_eq!(ui.text().contains("1 selected"), selected);
    }
    ui.answer(DialogKind::Save, "Extract to a new folder", None);
    ui.click("Extract selected to…");
    ui.wait("Verified 3 entries");
    assert!(!ui.text().contains("Show extracted files"));
    let output = temp.path().join("selected");
    ui.answer(
        DialogKind::Save,
        "Extract to a new folder",
        Some(vec![output.clone()]),
    );
    ui.click("Extract selected to…");
    ui.wait("Extracted");
    ui.wait("Show extracted files");
    let request = ui.last_request();
    assert_eq!(request.directory.as_deref(), Some(temp.path()));
    assert_eq!(request.name.as_deref(), Some("fixture"));
    assert_eq!(fs::read(output.join("source/alpha.txt")).unwrap(), b"alpha");
    assert!(!output.join("source/beta.txt").exists());
    fs::rename(&output, temp.path().join("moved")).unwrap();
    ui.click("Show extracted files");
    ui.wait("The extracted folder is unavailable");
    ui.click("Clear selection (1)");
    ui.form("input", "Filter contents", "not present");
    ui.wait("No entries match your filter.");
    ui.dialogs_complete();
}

#[test]
fn sandboxed_output_uses_the_granted_directory() {
    let temp = tempfile::tempdir().unwrap();
    let archive = zip_fixture(temp.path());
    let granted = temp.path().join("granted");
    fs::create_dir(&granted).unwrap();
    fs::write(granted.join("fixture"), b"keep this file").unwrap();
    let mut ui = Ui::with_folder_grants(Some(ShellAction::Open(archive)), true);
    ui.wait("source/alpha.txt");
    assert!(!ui.text().contains("Extract here"));
    ui.answer(DialogKind::Folder, "Choose the extraction folder", None);
    ui.click("Extract to…");
    ui.wait("Ready");
    assert!(!granted.join("fixture 2").exists());

    ui.answer(
        DialogKind::Folder,
        "Choose the extraction folder",
        Some(vec![granted.join("fixture")]),
    );
    ui.click("Extract to…");
    ui.wait("Choose an existing extraction folder.");

    ui.answer(
        DialogKind::Folder,
        "Choose the extraction folder",
        Some(vec![granted.clone()]),
    );
    ui.click("Extract to…");
    ui.wait("Extracted 3");
    let extracted = granted.join("fixture 2/source/alpha.txt");
    assert_eq!(fs::read(&extracted).unwrap(), b"alpha");
    assert_eq!(
        fs::read(granted.join("fixture")).unwrap(),
        b"keep this file"
    );

    ui.click("Create archive");
    ui.answer(DialogKind::Files, "Add files", Some(vec![extracted]));
    ui.click("Add files");
    ui.wait("1 selected");
    ui.form("change", "Archive format", "zip");
    let named = temp.path().join("named.zip");
    ui.answer(
        DialogKind::Save,
        "Save new archive",
        Some(vec![named.clone()]),
    );
    ui.answer(
        DialogKind::Folder,
        "Choose the output folder",
        Some(vec![granted.clone()]),
    );
    ui.click("Save archive…");
    ui.wait("Archived 1 entries");
    assert_eq!(crate::test(&granted.join("named.zip")).unwrap(), 1);
    assert!(!named.exists());
    ui.dialogs_complete();
}

#[cfg(unix)]
#[test]
fn sandboxed_split_input_requests_the_containing_folder() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let bytes = fs::read(zip_fixture(temp.path())).unwrap();
    let parts = temp.path().join("split");
    fs::create_dir(&parts).unwrap();
    let first = parts.join("split.zip.001");
    let second = parts.join("split.zip.002");
    fs::write(first, &bytes[..bytes.len() / 2]).unwrap();
    fs::write(&second, &bytes[bytes.len() / 2..]).unwrap();
    fs::set_permissions(&parts, fs::Permissions::from_mode(0o300)).unwrap();

    let mut ui = Ui::with_folder_grants(None, true);
    let title = "Choose the folder containing the archive";
    ui.answer(DialogKind::Folder, title, None);
    ui.shell("open", second.clone());
    ui.wait("Permission denied");

    let release = ui.hold_answer(DialogKind::Folder, title, Some(vec![parts.clone()]));
    ui.shell("open", second);
    let start = Instant::now();
    while ui.requests.borrow().len() < 2 {
        ui.dom.render_immediate_to_vec();
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "Missing folder picker"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    fs::set_permissions(&parts, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(
        ui.last_request().directory.as_deref(),
        Some(parts.as_path())
    );
    release.send(()).unwrap();
    ui.wait("2 volumes");
    ui.wait("source/alpha.txt");
    ui.dialogs_complete();
}

#[test]
fn shell_opens_locked_archive_and_unlocks_after_password_validation() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("locked.txt");
    fs::write(&source, b"locked content").unwrap();
    let archive = temp.path().join("private.7z");
    crate::create_with_encryption(
        &[source],
        &archive,
        crate::CreateEncryption::Password {
            password: b"test-private-password",
            hide_names: true,
        },
    )
    .unwrap();
    let mut ui = Ui::new();
    ui.shell("extract-here", archive.clone());
    ui.wait("Enter the archive password, then choose Extract here.");
    ui.shell("extract-to", archive.clone());
    ui.wait("Enter the archive password, then choose Extract to…");
    ui.form("input", "Filter contents", "locked");
    ui.click("Show archive contents");
    ui.wait("Enter the archive password to list its contents.");
    ui.form("input", "Archive password", "incorrect-password");
    ui.click("Show archive contents");
    let error = crate::inspect_with_password(&archive, Some(b"incorrect-password"))
        .err()
        .unwrap();
    ui.wait(&format!("{error:#}"));
    assert!(!ui.text().contains("locked.txt"));
    ui.form("input", "Archive password", "test-private-password");
    ui.click("Show archive contents");
    ui.wait("locked.txt");
    ui.wait("1 matches");
    let error = crate::test(&archive).unwrap_err();
    ui.click("Test");
    ui.wait(&format!("{error:#}"));
    ui.form("input", "Archive password", "test-private-password");
    ui.click("Test");
    ui.wait("Verified 1 entries");
    ui.form("input", "Archive password", "test-private-password");
    ui.answer(DialogKind::Save, "Extract to a new folder", None);
    ui.click("Extract to…");
    ui.wait("Verified 1 entries");
    ui.click("Extract here");
    ui.wait("Extracted 1");
    assert_eq!(
        fs::read(temp.path().join("private/locked.txt")).unwrap(),
        b"locked content"
    );
}

#[test]
fn shell_dispatches_extraction_and_reports_missing_archive() {
    let temp = tempfile::tempdir().unwrap();
    let archive = zip_fixture(temp.path());
    assert!(ShellAction::from_command("unknown", archive.clone()).is_none());
    let initial = ShellAction::from_command("open", temp.path().join("missing.zip"));
    let mut ui = Ui::with_initial_action(initial);
    ui.wait("os error 2");
    ui.shell("extract-here", temp.path().join("missing.zip"));
    ui.wait("os error 2");
    ui.shell("extract-here", archive.clone());
    ui.wait("Extracted 3");
    assert_eq!(
        fs::read(temp.path().join("fixture/source/beta.txt")).unwrap(),
        b"beta"
    );
    let destination = temp.path().join("second");
    ui.answer(
        DialogKind::Save,
        "Extract to a new folder",
        Some(vec![destination.clone()]),
    );
    ui.shell("extract-to", archive);
    ui.wait("second");
    assert_eq!(
        fs::read(destination.join("source/alpha.txt")).unwrap(),
        b"alpha"
    );
    ui.dialogs_complete();
}

#[test]
fn browse_empty_archive_filter_and_reset() {
    let temp = tempfile::tempdir().unwrap();
    let archive = temp.path().join("empty.zip");
    crate::create_empty_archive(&archive, crate::CreateEncryption::None, Default::default())
        .unwrap();
    let mut ui = Ui::new();
    ui.shell("open", archive);
    ui.wait("This archive is empty.");
    ui.form("input", "Filter contents", "missing");
    ui.wait("No entries match your filter.");
    ui.form("input", "Filter contents", "");
    ui.wait("This archive is empty.");
    ui.shell("open", zip_fixture(temp.path()));
    ui.wait("source/alpha.txt");
    assert!(!ui.text().contains("This archive is empty."));
    ui.dialogs_complete();
}

#[test]
fn create_password_reset_discards_stale_confirmation() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source.txt");
    fs::write(&source, b"payload").unwrap();
    let mut ui = Ui::new();
    ui.shell("compress", source);
    ui.wait("1 selected");
    ui.form("change", "Password protect archive (AES-256)", "true");
    ui.form("input", "Password", "old-password");
    ui.form("input", "Confirm password", "old-password");
    ui.form("change", "Password protect archive (AES-256)", "false");
    ui.form("change", "Password protect archive (AES-256)", "true");
    ui.click("Save archive…");
    ui.wait("Enter matching nonempty passwords.");
    ui.form("input", "Password", "old-password");
    ui.form("input", "Confirm password", "old-password");
    ui.form("change", "Archive format", "zip");
    assert!(!ui.text().contains("Confirm password"));
    ui.form("change", "Password protect archive (AES-256)", "true");
    ui.click("Save archive…");
    ui.wait("Enter matching nonempty passwords.");
    ui.dialogs_complete();
}

#[test]
fn picker_accepts_sources_before_draining_queued_shell_actions() {
    let mut ui = Ui::new();
    ui.click("Create archive");
    let selected = PathBuf::from("selected-first.txt");
    let queued = PathBuf::from("queued-second.txt");
    let release = ui.hold_answer(DialogKind::Files, "Add files", Some(vec![selected]));
    ui.click("Add files");
    ui.wait("Choosing files…");
    ui.shell("compress", queued);
    ui.dom.render_immediate_to_vec();
    assert!(!ui.text().contains("queued-second.txt"));
    release.send(()).unwrap();
    ui.wait("2 selected");
    let text = ui.text();
    assert!(text.find("selected-first.txt").unwrap() < text.find("queued-second.txt").unwrap());
    ui.dialogs_complete();
}

#[test]
fn create_picker_cancel_and_save_updates_workspace() {
    let temp = tempfile::tempdir().unwrap();
    let first = temp.path().join("first.txt");
    fs::write(&first, b"first").unwrap();
    let folder = temp.path().join("folder");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("second.txt"), b"second").unwrap();
    let mut ui = Ui::new();
    ui.click("Create archive");
    ui.answer(
        DialogKind::Files,
        "Add files",
        Some(vec![first.clone(), first.clone()]),
    );
    ui.click("Add files");
    ui.wait("1 selected");
    ui.answer(DialogKind::Folder, "Add folder", Some(vec![folder.clone()]));
    ui.click("Add folder");
    ui.wait("2 selected");
    ui.click("Remove first.txt");
    ui.wait("1 selected");
    ui.form("change", "Archive format", "zip");
    ui.form("input", "Volume size (MiB, optional)", "0");
    ui.click("Save archive…");
    ui.wait("Enter a positive whole number for the volume size.");
    ui.form("input", "Volume size (MiB, optional)", "1");
    ui.form("change", "Password protect archive (AES-256)", "true");
    ui.wait("ZIP file names remain visible.");
    ui.form("input", "Password", "fixture-password");
    ui.click("Save archive…");
    ui.wait("Enter matching nonempty passwords.");
    ui.form("input", "Confirm password", "fixture-password");
    ui.answer(DialogKind::Save, "Save new archive", None);
    ui.click("Save archive…");
    ui.wait("1 selected");
    let selected = temp.path().join("created");
    ui.answer(DialogKind::Save, "Save new archive", Some(vec![selected]));
    ui.click("Save archive…");
    ui.wait("Archived 2 entries");
    let request = ui.last_request();
    assert_eq!(request.directory.as_deref(), Some(temp.path()));
    assert_eq!(request.name.as_deref(), Some("Archive.zip"));
    let volume = temp.path().join("created.zip.parts/created.zip.001");
    assert!(crate::inspect(&volume).unwrap().password_protected);
    assert_eq!(
        crate::test_with_password(&volume, Some(b"fixture-password")).unwrap(),
        2
    );
    ui.click("Create archive");
    ui.wait("0 selected");
    ui.dialogs_complete();
}

#[test]
fn create_with_existing_output_preserves_data_and_reports_error() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source.txt");
    fs::write(&source, b"new data").unwrap();
    let existing = temp.path().join("existing.zip");
    fs::write(&existing, b"keep data").unwrap();
    let mut ui = Ui::new();
    ui.shell("compress", source);
    ui.wait("1 selected");
    ui.form("change", "Archive format", "zip");
    ui.answer(
        DialogKind::Save,
        "Save new archive",
        Some(vec![existing.clone()]),
    );
    ui.click("Save archive…");
    ui.wait("Destination already exists");
    assert_eq!(fs::read(&existing).unwrap(), b"keep data");
    ui.wait("1 selected");
    let new = temp.path().join("new.zip");
    ui.answer(
        DialogKind::Save,
        "Save new archive",
        Some(vec![new.clone()]),
    );
    ui.click("Save archive…");
    ui.wait("Archived 1 entries");
    assert_eq!(crate::test(&new).unwrap(), 1);
    ui.dialogs_complete();
}

#[test]
fn encryption_workspace_generates_seals_and_restores() {
    let temp = tempfile::tempdir().unwrap();
    let archive = zip_fixture(temp.path());
    let identity = temp.path().join("identity.txt");
    let envelope = temp.path().join("fixture.zip.age");
    let restored = temp.path().join("restored.zip");
    let mut ui = Ui::new();
    ui.click("Post-quantum");
    ui.click("Generate identity");
    ui.answer(DialogKind::Save, "Save new private identity", None);
    ui.click("Generate and save…");
    ui.wait("Ready");
    assert!(!identity.exists());
    ui.answer(
        DialogKind::Save,
        "Save new private identity",
        Some(vec![identity.clone()]),
    );
    ui.click("Generate and save…");
    ui.wait("Saved private identity");
    ui.click("Use recipient to seal an archive");
    ui.answer(
        DialogKind::File,
        "Archive to seal",
        Some(vec![archive.clone()]),
    );
    ui.click("Choose Archive to seal");
    ui.answer(DialogKind::File, "Archive to seal", None);
    ui.click("Choose Archive to seal");
    ui.wait("fixture.zip");
    ui.answer(DialogKind::Save, "Save new sealed archive", None);
    ui.click("Seal and save…");
    ui.wait("Ready");
    assert!(!envelope.exists());
    ui.answer(
        DialogKind::Save,
        "Save new sealed archive",
        Some(vec![envelope.clone()]),
    );
    ui.click("Seal and save…");
    ui.wait("Sealed archive saved to");
    ui.click("Open sealed archive");
    ui.answer(DialogKind::File, "Sealed archive", Some(vec![envelope]));
    ui.click("Choose Sealed archive");
    ui.answer(
        DialogKind::File,
        "Private identity file",
        Some(vec![identity]),
    );
    ui.click("Choose Private identity file");
    ui.answer(DialogKind::Save, "Save new restored archive", None);
    ui.click("Restore and save…");
    ui.wait("Ready");
    assert!(!restored.exists());
    ui.answer(
        DialogKind::Save,
        "Save new restored archive",
        Some(vec![restored.clone()]),
    );
    ui.click("Restore and save…");
    ui.wait("Restored archive to");
    assert_eq!(fs::read(restored).unwrap(), fs::read(archive).unwrap());
    ui.dialogs_complete();
}

#[test]
fn drop_zones_reject_relative_paths_and_open_valid_archives() {
    let temp = tempfile::tempdir().unwrap();
    let archive = zip_fixture(temp.path());
    let mut ui = Ui::new();
    ui.drop_files(
        "Drop or choose an archive",
        &[PathBuf::from("relative.zip")],
    );
    ui.wait("Choose an archive or its numbered parts");
    let replacement = temp.path().join("replacement.zip");
    fs::copy(&archive, &replacement).unwrap();
    ui.drop_files("Drop or choose an archive", &[archive]);
    ui.wait("source/alpha.txt");
    ui.drop_files("Archive contents", &[replacement]);
    ui.wait("replacement.zip");
    #[cfg(target_os = "macos")]
    assert!(!ui.text().contains("Browse files…"));
    ui.click("Create archive");
    ui.drop_files(
        "Drop files or folders here to compress",
        &[PathBuf::from("relative.txt")],
    );
    ui.wait("Drop files or folders from your file manager.");
    ui.drop_files(
        "Drop files or folders here to compress",
        &[temp.path().join("source/alpha.txt")],
    );
    ui.wait("1 selected");
    ui.form("change", "Password protect archive (AES-256)", "true");
    ui.wait("Encrypt file names");
    ui.form("change", "Encrypt file names", "false");
    ui.form("change", "Password protect archive (AES-256)", "false");
    assert!(!ui.text().contains("Confirm password"));
    ui.form("change", "Archive format", "tar");
    assert!(!ui.text().contains("Password protect archive"));
}

#[test]
fn dropping_a_different_multipart_archive_replaces_the_open_archive() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let make_set = |name: &str| {
        let source = root.join(format!("{name}.txt"));
        fs::write(&source, name.repeat(512)).unwrap();
        let archive = root.join(format!("{name}.zip"));
        let (_, volumes) = crate::create_numbered_beside(
            &[source],
            &archive,
            1024,
            crate::CreateEncryption::None,
            crate::ArchiveWriteOptions {
                level: Some(0),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(volumes >= 2);
        let parts = [1, 2].map(|part| root.join(format!("{name}.zip.{part:03}")));
        (parts, volumes)
    };
    let (first, first_volumes) = make_set("first");
    let (second, second_volumes) = make_set("second");
    let mut ui = Ui::new();

    ui.drop_files("Drop or choose an archive", &first[1..]);
    ui.wait("first.txt");
    ui.wait(&format!("{first_volumes} volumes"));
    ui.form("input", "Filter contents", "first");
    ui.form("change", "Select first.txt", "true");
    ui.wait("1 selected");

    ui.drop_files("first.txt", &[first[0].clone(), second[0].clone()]);
    ui.wait("Choose parts of one archive from the same folder");
    assert!(ui.text().contains("first.txt"));

    ui.drop_files("first.txt", &second);
    ui.wait("second.txt");
    ui.wait(&format!("{second_volumes} volumes"));
    assert!(!ui.text().contains("first.zip"));
    assert!(ui.text().contains("Extract all files"));
}

#[test]
fn browse_apfs_volume_selection_controls_real_extraction() {
    let temp = tempfile::tempdir().unwrap();
    let image = temp.path().join("multi.dmg");
    fs::write(
        &image,
        include_bytes!("../../tests/fixtures/dmg/apfs-multi.dmg"),
    )
    .unwrap();
    let mut ui = Ui::new();
    ui.shell("open", image);
    ui.wait("2 APFS volumes");
    assert!(ui.text().contains("Volume 1/nested/shared.txt"));
    assert!(ui.text().contains("Volume 2/nested/shared.txt"));
    ui.form("change", "APFS volume", "2");
    assert!(!ui.text().contains("Volume 1/nested/shared.txt"));
    assert!(ui.text().contains("Special"));
    let output = temp.path().join("chosen-volume");
    ui.answer(
        DialogKind::Save,
        "Extract to a new folder",
        Some(vec![output.clone()]),
    );
    ui.click("Extract to…");
    ui.wait("chosen-volume");
    assert_eq!(
        fs::read(output.join("Volume 2/nested/shared.txt")).unwrap(),
        b"second APFS volume\n"
    );
    assert!(!output.join("Volume 1").exists());
    ui.form("input", "Filter contents", "SHARED");
    ui.wait("1 matches");
    ui.form("change", "APFS volume", "0");
    ui.wait("2 matches");
    assert!(ui.text().contains("Volume 1/nested/shared.txt"));
    assert!(ui.text().contains("Volume 2/nested/shared.txt"));
    ui.form("input", "Filter contents", "");
    assert!(!ui.text().contains("2 matches"));
    ui.dialogs_complete();
}

#[test]
fn browse_reports_picker_conflicts_and_occupied_extraction_destination() {
    let temp = tempfile::tempdir().unwrap();
    let archive = zip_fixture(temp.path());
    let mut ui = Ui::new();
    ui.shell("open", archive.clone());
    ui.wait("source/alpha.txt");
    let paths = vec![archive.clone(), temp.path().join("source/alpha.txt")];
    let error = crate::split::one_archive_selection(paths.clone())
        .unwrap_err()
        .to_string();
    ui.answer(
        DialogKind::Files,
        "Open an archive or select parts of one archive",
        Some(paths),
    );
    ui.click("Open");
    ui.wait(&error);
    let occupied = temp.path().join("occupied");
    fs::create_dir(&occupied).unwrap();
    fs::write(occupied.join("keep.txt"), b"preserved").unwrap();
    ui.answer(
        DialogKind::Save,
        "Extract to a new folder",
        Some(vec![occupied.clone()]),
    );
    ui.click("Extract to…");
    ui.wait("Destination already exists");
    assert_eq!(fs::read(occupied.join("keep.txt")).unwrap(), b"preserved");
    ui.answer(DialogKind::Save, "Extract to a new folder", None);
    ui.shell("extract-to", archive);
    ui.wait("Ready");
    ui.dialogs_complete();
}

#[test]
fn sparse_bundle_picker_and_main_drop_actions_use_real_archive() {
    let temp = tempfile::tempdir().unwrap();
    let bytes = include_bytes!("../../tests/fixtures/apple_sparse/apfs-fixtures.zip");
    zip::ZipArchive::new(std::io::Cursor::new(bytes))
        .unwrap()
        .extract(temp.path())
        .unwrap();
    let mut ui = Ui::new();
    ui.answer(
        DialogKind::Folder,
        "Choose an Apple .sparsebundle folder",
        None,
    );
    ui.click("Open sparse bundle…");
    ui.wait("Ready");
    ui.answer(
        DialogKind::Folder,
        "Choose an Apple .sparsebundle folder",
        Some(vec![temp.path().join("apfs.sparsebundle")]),
    );
    ui.click("Open sparse bundle…");
    ui.wait("Apple sparse bundle");
    ui.wait("nested/data.txt");
    let archive = zip_fixture(temp.path());
    ui.drop_files("Drop to extract here", &[archive]);
    ui.wait("Extracted 3");
    assert_eq!(
        fs::read(temp.path().join("fixture/source/alpha.txt")).unwrap(),
        b"alpha"
    );
    ui.drop_files(
        "Drop files to compress",
        &[temp.path().join("source/beta.txt")],
    );
    ui.wait("1 selected");
    ui.form("change", "Archive format", "tar");
    let tar = temp.path().join("created.tar");
    ui.answer(
        DialogKind::Save,
        "Save new archive",
        Some(vec![tar.clone()]),
    );
    ui.click("Save archive…");
    ui.wait("Archived 1 entries");
    assert_eq!(crate::test(&tar).unwrap(), 1);
    ui.dialogs_complete();
}

#[test]
fn encryption_workspace_rejects_invalid_recipient_and_occupied_identity() {
    let temp = tempfile::tempdir().unwrap();
    let archive = zip_fixture(temp.path());
    let identity = temp.path().join("existing.txt");
    fs::write(&identity, b"preserve").unwrap();
    let mut ui = Ui::new();
    ui.click("Post-quantum");
    ui.click("Generate identity");
    ui.answer(
        DialogKind::Save,
        "Save new private identity",
        Some(vec![identity.clone()]),
    );
    ui.click("Generate and save…");
    ui.wait("Destination already exists");
    assert_eq!(fs::read(identity).unwrap(), b"preserve");
    ui.click("Seal archive");
    ui.answer(DialogKind::File, "Archive to seal", Some(vec![archive]));
    ui.click("Choose Archive to seal");
    ui.form("input", "age1pq1…", "   ");
    ui.click("Seal and save…");
    ui.wait("Ready");
    ui.dialogs_complete();
    ui.form("input", "age1pq1…", "invalid-recipient");
    let sealed = temp.path().join("rejected.age");
    ui.answer(
        DialogKind::Save,
        "Save new sealed archive",
        Some(vec![sealed.clone()]),
    );
    ui.click("Seal and save…");
    ui.wait("Expected a hybrid post-quantum age recipient");
    assert!(!sealed.exists());
    ui.dialogs_complete();
}

fn running_status_fixture(control: crate::ExtractionControl) -> Element {
    let workspace = Workspace {
        folder_grants: false,
        view: use_signal(|| View::Browse),
        busy: use_signal(|| Some("Extracting archive…")),
        notice: use_signal(|| None::<Notice>),
        shell_actions: use_signal(VecDeque::new),
    };
    let mut browse = BrowseState::new();
    use_hook(move || {
        browse.extraction.set(Some(control));
        browse.extraction_bytes.set(4096);
    });
    rsx! { Status { workspace, browse } }
}

#[test]
fn extraction_cancel_button_distinguishes_running_and_publishing() {
    set_event_converter(Box::new(SerializedHtmlEventConverter));
    for publishing in [false, true] {
        let control = crate::ExtractionControl::default();
        if publishing {
            control.begin_publication().unwrap();
        }
        let mut dom = VirtualDom::new_with_props(running_status_fixture, control.clone());
        dom.rebuild(&mut NoOpMutations);
        let initial = vnode_text(&dom, dom.base_scope().root_node());
        assert!(initial.contains("4.0 KiB staged"));
        dispatch(
            &mut dom,
            "click",
            "Cancel extraction",
            Box::<SerializedMouseData>::default(),
        );
        let expected = if publishing {
            "Finishing extraction…"
        } else {
            "Cancelling extraction…"
        };
        assert!(vnode_text(&dom, dom.base_scope().root_node()).contains(expected));
        assert_eq!(control.check_cancelled().is_ok(), publishing);
    }
}
