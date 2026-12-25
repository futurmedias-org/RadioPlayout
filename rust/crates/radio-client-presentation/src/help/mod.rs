//! Ecran Aide : les touches de chaque ecran du poste, une recherche, et « À propos ».

mod help_screen_view_model;
mod licenses;
mod sections;

use std::rc::Rc;

pub use help_screen_view_model::{HelpScreenViewModel, licenses_folder_for};
pub use licenses::{ThirdPartyLicense, licenses};
use radio_ui::{bindable, model::Observable};
pub use sections::{antenne_description, cartwall_description, poste_meaning, programming_description};

/// Une ligne de l'aide : geste ecrit (« Ctrl+Maj+G »), action, precision ; ou un intertitre.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HelpKeyRow {
    pub gesture: String,
    pub action: String,
    pub note: String,
    pub header: Option<String>,
}

bindable!(record HelpKeyRow { gesture, action, note, header, fn is_header, fn is_key, fn has_note });

impl HelpKeyRow {
    fn key(gesture: impl Into<String>, action: impl Into<String>) -> Rc<Self> {
        Self::noted(gesture, action, "")
    }

    fn noted(gesture: impl Into<String>, action: impl Into<String>, note: impl Into<String>) -> Rc<Self> {
        Rc::new(Self {
            gesture: gesture.into(),
            action: action.into(),
            note: note.into(),
            header: None,
        })
    }

    fn header(header: &str) -> Rc<Self> {
        Rc::new(Self {
            header: Some(header.to_owned()),
            ..Self::default()
        })
    }

    pub fn is_header(&self) -> bool {
        self.header.is_some()
    }

    pub fn is_key(&self) -> bool {
        !self.is_header()
    }

    pub fn has_note(&self) -> bool {
        !self.note.is_empty()
    }
}

/// Une section de l'aide : un ecran du poste et ses touches, ou « À propos ».
#[derive(Debug)]
pub struct HelpSection {
    pub key: &'static str,
    pub title: &'static str,
    pub subtitle: String,
    pub icon_key: &'static str,
    pub rows: Vec<Rc<HelpKeyRow>>,
    /// Ce que fait l'ecran, en quelques paragraphes, avant ses touches.
    pub description: Vec<String>,
    pub is_selected: Observable<bool>,
}

bindable!(HelpSection {
    key,
    title,
    subtitle,
    icon_key,
    rows,
    fn is_about,
    description,
    fn has_description,
    fn count_text,
    is_selected
});

impl HelpSection {
    fn new(key: &'static str, title: &'static str, subtitle: impl Into<String>, icon_key: &'static str, rows: Vec<Rc<HelpKeyRow>>) -> Self {
        Self {
            key,
            title,
            subtitle: subtitle.into(),
            icon_key,
            rows,
            description: Vec::new(),
            is_selected: Observable::default(),
        }
    }

    fn described(self, description: Vec<String>) -> Self {
        Self { description, ..self }
    }

    pub fn is_about(&self) -> bool {
        self.key == "apropos"
    }

    pub fn has_description(&self) -> bool {
        !self.description.is_empty()
    }

    /// Nombre de touches.
    pub fn count_text(&self) -> String {
        if self.is_about() {
            String::new()
        } else {
            self.rows.iter().filter(|row| row.is_key()).count().to_string()
        }
    }
}

/// Resultats d'une recherche dans une section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelpResultGroup {
    pub title: &'static str,
    pub rows: Vec<Rc<HelpKeyRow>>,
}

bindable!(record HelpResultGroup { title, rows });
