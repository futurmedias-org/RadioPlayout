use std::rc::Rc;

use radio_contracts::ItemKind;
use radio_ui::{bindable, model::Observable};

/// Filtre rapide par type (barre de pastilles au-dessus des resultats).
#[derive(Debug)]
pub struct KindChip {
    pub label: String,
    pub kind: Option<ItemKind>,
    pub is_selected: Observable<bool>,
}

bindable!(KindChip { label, is_selected });

impl KindChip {
    pub fn new(label: &str, kind: Option<ItemKind>) -> Rc<Self> {
        Rc::new(Self {
            label: label.to_owned(),
            kind,
            is_selected: Observable::default(),
        })
    }
}
