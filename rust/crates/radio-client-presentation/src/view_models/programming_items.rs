//! Valeurs du contrat que les vues de la programmation montrent telles quelles.

use std::{ops::Deref, rc::Rc};

use radio_contracts::{ClockDto, MediaItemDto, MusicTemplateDto};
use radio_ui::bindable;

/// Une horloge dans une liste de choix. Relue du serveur, c'est une autre : comme le contrat C#, qui compare ses creneaux par reference.
#[derive(Debug)]
pub struct ClockItem(ClockDto);

bindable!(ClockItem: ClockDto { fn id, fn code, fn name, fn color });

impl ClockItem {
    pub fn new(clock: ClockDto) -> Rc<Self> {
        Rc::new(Self(clock))
    }

    pub fn id(&self) -> i32 {
        self.0.id
    }

    pub fn code(&self) -> &str {
        &self.0.code
    }

    pub fn name(&self) -> &str {
        &self.0.name
    }

    pub fn color(&self) -> Option<&str> {
        self.0.color.as_deref()
    }
}

impl Deref for ClockItem {
    type Target = ClockDto;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// Une sequence musicale dans une liste ; relue du serveur, c'est une autre.
#[derive(Debug)]
pub struct SequenceItem(MusicTemplateDto);

bindable!(SequenceItem: MusicTemplateDto { fn id, fn code, fn name, fn notes });

impl SequenceItem {
    pub fn new(sequence: MusicTemplateDto) -> Rc<Self> {
        Rc::new(Self(sequence))
    }

    pub fn id(&self) -> i32 {
        self.0.id
    }

    pub fn code(&self) -> &str {
        &self.0.code
    }

    pub fn name(&self) -> &str {
        &self.0.name
    }

    pub fn notes(&self) -> Option<&str> {
        self.0.notes.as_deref()
    }
}

impl Deref for SequenceItem {
    type Target = MusicTemplateDto;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// Un element trouve dans la mediatheque.
#[derive(Debug)]
pub struct MediaItemRow(MediaItemDto);

bindable!(MediaItemRow: MediaItemDto { fn id, fn title, fn artist });

impl MediaItemRow {
    pub fn new(item: MediaItemDto) -> Rc<Self> {
        Rc::new(Self(item))
    }

    pub fn id(&self) -> i64 {
        self.0.id
    }

    pub fn title(&self) -> &str {
        &self.0.title
    }

    pub fn artist(&self) -> &str {
        &self.0.artist
    }
}

impl Deref for MediaItemRow {
    type Target = MediaItemDto;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// Choix de sequence musicale dans les listes (sans numero : « aucune »).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SequenceChoice {
    pub id: Option<i32>,
    pub code: String,
    pub name: String,
    pub is_deleted: bool,
}

bindable!(record SequenceChoice { id, code, name, is_deleted, fn label });

impl SequenceChoice {
    pub const DELETED_CODE: &str = "séquence supprimée";

    pub fn new(sequence: &MusicTemplateDto) -> Rc<Self> {
        Rc::new(Self {
            id: Some(sequence.id),
            code: sequence.code.clone(),
            name: sequence.name.clone(),
            is_deleted: false,
        })
    }

    pub fn none() -> Rc<Self> {
        Rc::new(Self {
            id: None,
            code: String::new(),
            name: "Aucune séquence".to_owned(),
            is_deleted: false,
        })
    }

    /// Sequence citee par un creneau en cours d'edition mais supprimee depuis : le creneau le dit, au lieu d'afficher un numero.
    pub fn deleted(id: i32) -> Rc<Self> {
        Rc::new(Self {
            id: Some(id),
            code: Self::DELETED_CODE.to_owned(),
            name: "choisissez-en une autre".to_owned(),
            is_deleted: true,
        })
    }

    pub fn label(&self) -> String {
        match self.id {
            None => self.name.clone(),
            Some(_) if self.is_deleted => format!("{} : {}", self.code, self.name),
            Some(_) => format!("{} · {}", self.code, self.name),
        }
    }
}
