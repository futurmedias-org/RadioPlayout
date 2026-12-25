//! Ajout d'une categorie : fenetre d'ajout d'un bloc, volet des categories, depots.

use std::rc::Rc;

use radio_contracts::CategoryDto;

use super::{SequenceBlockViewModel, SequenceEditorViewModel, SequenceSlotViewModel, rank};

impl SequenceEditorViewModel {
    /// « Ajouter une catégorie au bloc 2 ».
    pub fn add_title(&self) -> String {
        self.add_target.with(|target| match target {
            Some(block) => format!("Ajouter une catégorie au bloc {}", block.number),
            None => "Ajouter une catégorie".to_owned(),
        })
    }

    /// « En fin de bloc, en 5e position. », « Après HIT, en 3e position. ».
    pub fn add_where_text(&self) -> String {
        let index = self.add_index.get();
        self.add_target.with(|target| {
            let Some(block) = target else {
                return String::new();
            };
            block
                .slots
                .with(|slots| match index.checked_sub(1).and_then(|before| slots.get(before)) {
                    _ if index >= slots.len() => format!("En fin de bloc, en {} position.", rank(index + 1)),
                    None => "En tête du bloc.".to_owned(),
                    Some(before) => format!("Après {}, en {} position.", before.label, rank(index + 1)),
                })
        })
    }

    pub fn add_button_text(&self) -> String {
        self.add_target.with(|target| match target {
            Some(block) => format!("Ajouter au bloc {}", block.number),
            None => "Ajouter".to_owned(),
        })
    }

    /// Categorie choisie dans un bloc, posee par la vue : Inser et le volet ajoutent apres elle, Ctrl+↑/↓ et Suppr agissent sur elle.
    pub fn set_current_slot(&self, slot: Option<Rc<SequenceSlotViewModel>>) {
        self.current_slot.replace(slot);
    }

    /// Aucune si elle a quitte la sequence affichee.
    pub fn current_slot(&self) -> Option<Rc<SequenceSlotViewModel>> {
        let slot = self.current_slot.borrow().clone();
        slot.filter(|slot| self.place_of(slot).is_some())
    }

    /// Ouvre la fenetre d'ajout : la categorie choisie ira a la place `index` du bloc.
    pub fn open_add_at(&self, block: &Rc<SequenceBlockViewModel>, index: usize) {
        if self.blocks.index_of(block).is_none() || !self.is_editable() {
            return;
        }
        self.add_index.set(index.min(block.slots.len()));
        self.add_target.set(Some(block.clone()));
        self.add_picker.open();
    }

    pub(super) fn add_picked(&self, category: &CategoryDto) {
        let target = self.add_target.get();
        self.add_target.set(None);
        if let Some(slot) = target.and_then(|block| self.insert_category(&block, self.add_index.get(), category)) {
            self.slot_added.raise(&slot);
        }
    }

    /// Double-clic ou Entrée dans le volet : apres la categorie choisie dans un bloc, a defaut en fin du dernier bloc.
    pub(super) fn panel_picked(&self, category: &CategoryDto) {
        let after = self
            .current_slot()
            .and_then(|slot| self.place_of(&slot))
            .map(|(block, index)| (block, index + 1));
        let place = after.or_else(|| {
            let block = self.blocks.with(|blocks| blocks.last().cloned())?;
            let end = block.slots.len();
            Some((block, end))
        });
        let slot = match place {
            Some((block, index)) => self.insert_category(&block, index, category),
            None => self.add_block_with(category),
        };
        if let Some(slot) = slot {
            self.slot_added.raise(&slot);
        }
    }

    /// Pose la categorie a la place `index` du bloc. Aucune case : bloc inconnu, ou suppression en cours.
    pub fn insert_category(
        &self,
        block: &Rc<SequenceBlockViewModel>,
        index: usize,
        category: &CategoryDto,
    ) -> Option<Rc<SequenceSlotViewModel>> {
        if self.blocks.index_of(block).is_none() || !self.is_editable() {
            return None;
        }
        let index = index.min(block.slots.len());
        let known = self.categories.borrow().iter().find(|known| known.id == category.id).cloned();
        let slot = SequenceSlotViewModel::new(block, known.unwrap_or_else(|| category.clone()));
        block.slots.insert(index, slot.clone());
        self.touch();
        self.set_status(
            format!("{} ajouté au bloc {}, en {} position", slot.label, block.number, rank(index + 1)),
            false,
        );
        Some(slot)
    }

    /// Depot sur « Ajouter un bloc » : un bloc de plus, qui commence par cette categorie.
    pub fn add_block_with(&self, category: &CategoryDto) -> Option<Rc<SequenceSlotViewModel>> {
        if !self.is_editable() {
            return None;
        }
        let block = self.add_block();
        let slot = self.insert_category(&block, 0, category)?;
        self.set_status(format!("Bloc {} ajouté avec {}", block.number, slot.label), false);
        Some(slot)
    }
}
