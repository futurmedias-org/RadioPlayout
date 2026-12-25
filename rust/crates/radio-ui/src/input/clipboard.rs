//! Le presse-papiers. L'application donne celui du systeme ; sans lui, chaque arbre a le sien, ce que font aussi les essais.

use std::{cell::RefCell, rc::Rc};

use crate::tree::Tree;

/// Presse-papiers de texte.
pub trait Clipboard {
    fn text(&self) -> Option<String>;
    fn set_text(&self, text: &str);
}

/// Presse-papiers en memoire.
#[derive(Debug, Default)]
pub struct MemoryClipboard(RefCell<Option<String>>);

impl Clipboard for MemoryClipboard {
    fn text(&self) -> Option<String> {
        self.0.borrow().clone()
    }

    fn set_text(&self, text: &str) {
        *self.0.borrow_mut() = Some(text.to_owned());
    }
}

impl Tree {
    pub fn set_clipboard(&mut self, clipboard: Rc<dyn Clipboard>) {
        self.input.clipboard = clipboard;
    }

    pub fn clipboard(&self) -> Rc<dyn Clipboard> {
        self.input.clipboard.clone()
    }
}
