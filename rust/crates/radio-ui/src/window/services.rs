//! Presse-papiers et selecteurs de fichiers du systeme.

use std::{
    cell::RefCell,
    path::{Path, PathBuf},
};

use rfd::{AsyncFileDialog, FileHandle};

use crate::{
    files::{Answer, FilePicker, extensions},
    input::Clipboard,
};

/// Le presse-papiers du systeme. Il s'ouvre au premier usage ; un systeme sans presse-papiers se comporte comme un presse-papiers vide.
#[derive(Default)]
pub struct SystemClipboard(RefCell<Option<arboard::Clipboard>>);

impl SystemClipboard {
    fn with<T>(&self, run: impl FnOnce(&mut arboard::Clipboard) -> Result<T, arboard::Error>) -> Option<T> {
        let mut clipboard = self.0.borrow_mut();
        if clipboard.is_none() {
            *clipboard = arboard::Clipboard::new().ok();
        }
        run(clipboard.as_mut()?).ok()
    }
}

impl Clipboard for SystemClipboard {
    fn text(&self) -> Option<String> {
        self.with(arboard::Clipboard::get_text)
    }

    fn set_text(&self, text: &str) {
        self.with(|clipboard| clipboard.set_text(text));
    }
}

/// Les selecteurs de fichiers du systeme.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemFilePicker;

/// Un selecteur, avec le nom de filtre du client C#.
fn dialog(title: &str, patterns: &[&str], folder: Option<&Path>) -> AsyncFileDialog {
    let mut dialog = AsyncFileDialog::new().set_title(title);
    let extensions = extensions(patterns);
    if !extensions.is_empty() {
        dialog = dialog.add_filter("Fichiers", &extensions);
    }
    // Un dossier disparu ouvrirait une erreur : le systeme choisit alors le sien.
    match folder.filter(|folder| folder.is_dir()) {
        Some(folder) => dialog.set_directory(folder),
        None => dialog,
    }
}

fn path(file: &FileHandle) -> PathBuf {
    file.path().to_owned()
}

impl FilePicker for SystemFilePicker {
    fn pick_file(&self, title: &str, patterns: &[&str], folder: Option<&Path>) -> Answer<Option<PathBuf>> {
        let picked = dialog(title, patterns, folder).pick_file();
        Box::pin(async move { picked.await.as_ref().map(path) })
    }

    fn pick_files(&self, title: &str, patterns: &[&str], folder: Option<&Path>) -> Answer<Option<Vec<PathBuf>>> {
        let picked = dialog(title, patterns, folder).pick_files();
        Box::pin(async move { picked.await.map(|files| files.iter().map(path).collect()) })
    }

    fn save_file(&self, title: &str, suggested_name: &str, patterns: &[&str]) -> Answer<Option<PathBuf>> {
        let picked = dialog(title, patterns, None).set_file_name(suggested_name).save_file();
        Box::pin(async move { picked.await.as_ref().map(path) })
    }

    fn pick_folder(&self, title: &str, folder: Option<&Path>) -> Answer<Option<PathBuf>> {
        let picked = dialog(title, &[], folder).pick_folder();
        Box::pin(async move { picked.await.as_ref().map(path) })
    }
}
