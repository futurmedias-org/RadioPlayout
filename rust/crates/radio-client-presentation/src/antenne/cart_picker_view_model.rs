use std::rc::{Rc, Weak};

use radio_contracts::ItemKind;
use radio_ui::{bindable, model::Command};

use crate::{
    antenne::MediaPickerViewModel,
    shell::Severity,
    view_models::{CartCellViewModel, CartwallViewModel, MediaSearcher},
};

/// Choisir le son d'une case du cartoucheur, sans quitter l'ecran : Entrée place, Échap ferme. Un refus reste ecrit dans le choix ; la case ne change qu'une
/// fois enregistree.
#[derive(Debug)]
pub struct CartPickerViewModel {
    wall: Weak<CartwallViewModel>,
    pub cell: Rc<CartCellViewModel>,
    pub media: Rc<MediaPickerViewModel>,
    pub confirm_command: Command,
    pub cancel_command: Command,
}

bindable!(CartPickerViewModel { cell, fn title, fn confirm_label, confirm_command, cancel_command, ..media });

impl CartPickerViewModel {
    /// Les natures qu'on met sur un cart, avant la musique ; le reste par la recherche dans « Tout ».
    const KINDS: [ItemKind; 5] = [ItemKind::Jingle, ItemKind::Ad, ItemKind::Bed, ItemKind::News, ItemKind::Music];

    pub fn new(wall: &Rc<CartwallViewModel>, cell: Rc<CartCellViewModel>, search: MediaSearcher) -> Rc<Self> {
        Rc::new_cyclic(|this| Self {
            wall: Rc::downgrade(wall),
            cell,
            media: MediaPickerViewModel::new(&Self::KINDS, search),
            confirm_command: Command::future(this, |picker: Rc<Self>| async move { picker.confirm().await }).when(this, Self::can_confirm),
            cancel_command: Command::new(this, |picker: &Self| {
                picker.media.cancel();
                picker.close();
            }),
        })
    }

    pub fn title(&self) -> String {
        if self.cell.has_content.get() {
            format!("Remplacer « {} » ({})", self.cell.label.get(), self.cell.place())
        } else {
            format!("Choisir un son pour {}", self.cell.place())
        }
    }

    pub fn confirm_label(&self) -> &'static str {
        if self.cell.has_content.get() {
            "Remplacer"
        } else {
            "Placer sur la case"
        }
    }

    fn close(&self) {
        if let Some(wall) = self.wall.upgrade() {
            wall.close_picker();
        }
    }

    fn can_confirm(&self) -> bool {
        self.media.selected.with(Option::is_some) && !self.media.is_placing.get()
    }

    /// Place la ligne choisie, referme et le dit ; un refus reste ecrit ici, le choix reste ouvert.
    pub async fn confirm(&self) {
        let Some((row, wall)) = self.media.selected.get().zip(self.wall.upgrade()) else {
            return;
        };
        let media = &self.media;
        media.is_placing.set(true);
        media.status.set("Le son arrive sur ce poste…");
        media.is_refused.set(false);
        let refusal = wall.place_media(&self.cell, row.id).await;
        media.is_placing.set(false);
        if let Some(refusal) = refusal {
            media.status.set(refusal);
            media.is_refused.set(true);
            return;
        }
        wall.tell(
            &format!("« {} » placé sur {}", self.cell.label.get(), self.cell.place()),
            Severity::Ok,
            None,
        );
        wall.close_picker();
    }
}
