use dioxus::prelude::try_consume_context;
use rfd::AsyncFileDialog;
use std::{
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    rc::Rc,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DialogKind {
    File,
    Files,
    Folder,
    Save,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DialogRequest {
    pub(super) kind: DialogKind,
    pub(super) title: &'static str,
    pub(super) directory: Option<PathBuf>,
    pub(super) name: Option<String>,
}

impl DialogRequest {
    pub(super) fn new(kind: DialogKind, title: &'static str) -> Self {
        Self {
            kind,
            title,
            directory: None,
            name: None,
        }
    }

    pub(super) fn directory(mut self, directory: Option<&Path>) -> Self {
        self.directory = directory.map(Path::to_owned);
        self
    }

    pub(super) fn name(mut self, name: Option<String>) -> Self {
        self.name = name;
        self
    }

    pub(super) async fn choose(self) -> Option<Vec<PathBuf>> {
        let dialogs = try_consume_context::<DialogService>().unwrap_or_default();
        (dialogs.0)(self).await
    }

    pub(super) async fn choose_one(self) -> Option<PathBuf> {
        self.choose().await?.into_iter().next()
    }

    pub(super) async fn choose_output(self, folder_grants: bool) -> Option<PathBuf> {
        let path = self.choose_one().await?;
        if !folder_grants {
            return Some(path);
        }
        // Atomic writers stage beside the output, so the save panel's file grant is too narrow.
        let directory = DialogRequest::new(DialogKind::Folder, "Choose the output folder")
            .directory(path.parent())
            .choose_one()
            .await?;
        Some(directory.join(path.file_name()?))
    }
}

type DialogFuture = Pin<Box<dyn Future<Output = Option<Vec<PathBuf>>>>>;

// Native file selection is a platform service. The workspace's selection and
// publication logic consumes paths, independent of the operating system picker.
#[derive(Clone)]
pub(super) struct DialogService(pub(super) Rc<dyn Fn(DialogRequest) -> DialogFuture>);

impl Default for DialogService {
    fn default() -> Self {
        Self(Rc::new(|request| Box::pin(native(request))))
    }
}

async fn native(request: DialogRequest) -> Option<Vec<PathBuf>> {
    let mut dialog = AsyncFileDialog::new().set_title(request.title);
    if let Some(directory) = request.directory {
        dialog = dialog.set_directory(directory);
    }
    if let Some(name) = request.name {
        dialog = dialog.set_file_name(name);
    }
    let files = match request.kind {
        DialogKind::File => vec![dialog.pick_file().await?],
        DialogKind::Files => dialog.pick_files().await?,
        DialogKind::Folder => vec![dialog.pick_folder().await?],
        DialogKind::Save => vec![dialog.save_file().await?],
    };
    Some(
        files
            .into_iter()
            .map(|file| file.path().to_owned())
            .collect(),
    )
}
