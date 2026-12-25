use std::rc::{Rc, Weak};

use radio_automation::cartwall::{CartPage, CartState, CartwallLayout};
use radio_ui::{
    bindable,
    model::{Command, Observable, ObservableList},
};

use crate::view_models::CartwallViewModel;

/// Une cellule vue par l'interface. Le declenchement remonte au cartwall (edition ou lecture selon le mode).
#[derive(Debug)]
pub struct CartCellViewModel {
    wall: Weak<CartwallViewModel>,
    pub index: i32,
    /// Page de la cellule (identifiant de la disposition) : la touche, le declenchement et l'edition suivent le volet qui la montre.
    pub page_id: String,
    /// Raccourci historique de la case (F1–F12 puis Maj+F1–F12) ; le poste ecrit `key_label`.
    pub hotkey: String,
    /// Touche qui joue la case dans le poste, ecrite selon le systeme (« F3 », « Maj+F3 », « ⇧F3 ») ; vide quand aucune touche ne la joue.
    pub key_label: Observable<String>,
    pub label: Observable<String>,
    pub color_hex: Observable<String>,
    pub has_content: Observable<bool>,
    pub state: Observable<CartState>,
    pub remaining_text: Observable<String>,
    pub is_editing: Observable<bool>,
    /// Un son arrive sur la case (fiche et fichier demandes, enregistrement en cours) : le geste a bien ete pris.
    pub is_placing: Observable<bool>,
    pub trigger_command: Command,
    pub choose_command: Command,
    pub remove_command: Command,
}

bindable!(CartCellViewModel {
    index, page_id, hotkey, key_label, fn has_key, fn shows_key, label, color_hex, has_content, remaining_text, is_editing, fn is_empty,
    fn is_playing, fn is_ready, fn is_error, fn state_label, is_placing, fn place, fn shows_add_hint, fn choose_label, fn tip_text, trigger_command,
    choose_command, remove_command,
});

impl CartCellViewModel {
    pub fn new(index: i32, page_id: &str, wall: &Weak<CartwallViewModel>) -> Rc<Self> {
        Rc::new_cyclic(|this: &Weak<Self>| {
            // La case agit par son cartoucheur : (cartoucheur, case).
            let both = |this: &Weak<Self>| {
                let cell = this.upgrade()?;
                Some((cell.wall.upgrade()?, cell))
            };
            let trigger = this.clone();
            let choose = this.clone();
            Self {
                wall: wall.clone(),
                index,
                page_id: page_id.to_owned(),
                hotkey: CartwallLayout::hotkey_for(index).unwrap_or_default(),
                key_label: Observable::default(),
                label: Observable::default(),
                color_hex: Observable::new("#7A8A99".to_owned()),
                has_content: Observable::default(),
                state: Observable::default(),
                remaining_text: Observable::default(),
                is_editing: Observable::default(),
                is_placing: Observable::default(),
                trigger_command: Command::from_fn(move |_| {
                    if let Some((wall, cell)) = both(&trigger) {
                        wall.cell_pressed(&cell);
                    }
                }),
                choose_command: Command::from_fn(move |_| {
                    if let Some((wall, cell)) = both(&choose) {
                        wall.open_picker(&cell);
                    }
                }),
                remove_command: Command::future(this, |cell: Rc<Self>| async move {
                    if let Some(wall) = cell.wall.upgrade() {
                        wall.remove(&cell).await;
                    }
                }),
            }
        })
    }

    pub fn has_key(&self) -> bool {
        !self.key_label.with(String::is_empty)
    }

    /// La touche s'ecrit sur la case : une touche la joue et la case a un son.
    pub fn shows_key(&self) -> bool {
        self.has_key() && self.has_content.get()
    }

    pub fn is_empty(&self) -> bool {
        !self.has_content.get()
    }

    pub fn is_playing(&self) -> bool {
        self.state.get() == CartState::Playing
    }

    pub fn is_ready(&self) -> bool {
        self.state.get() == CartState::Ready
    }

    pub fn is_error(&self) -> bool {
        self.state.get() == CartState::Error
    }

    /// Etat ecrit de la case : ON AIR, MANQUANT (fichier introuvable), … pendant le chargement.
    pub fn state_label(&self) -> &'static str {
        match self.state.get() {
            CartState::Playing => "ON AIR",
            CartState::Error => "MANQUANT",
            CartState::Loading => "…",
            CartState::Empty | CartState::Ready => "",
        }
    }

    /// La case se nomme par sa touche quand elle en a une (« la case F3 »), sinon par son numero.
    pub fn place(&self) -> String {
        if self.has_key() {
            format!("la case {}", self.key_label.get())
        } else {
            format!("la case {}", self.index + 1)
        }
    }

    fn is_edited_directly(&self) -> bool {
        self.wall.upgrade().is_some_and(|wall| wall.direct_editing())
    }

    /// Case vide d'un cartoucheur qu'on peut preparer : un « + » dit qu'elle se remplit (rien pour un compte en lecture seule).
    pub fn shows_add_hint(&self) -> bool {
        self.is_empty()
            && !self.is_placing.get()
            && self.is_edited_directly()
            && self.wall.upgrade().is_some_and(|wall| wall.can_prepare.get())
    }

    pub fn choose_label(&self) -> &'static str {
        if self.has_content.get() {
            "Remplacer le son…"
        } else {
            "Choisir un son…"
        }
    }

    /// Infobulle : ce que fait le clic sur cette case.
    pub fn tip_text(&self) -> String {
        if self.has_content.get() {
            format!("{} · clic droit : remplacer ou retirer", self.label.get())
        } else if self.is_edited_directly() {
            "Case vide : cliquez pour choisir un son, ou glissez ici un élément de la médiathèque".to_owned()
        } else {
            String::new()
        }
    }
}

#[derive(Debug)]
pub struct CartPageViewModel {
    pub id: String,
    pub name: Observable<String>,
    pub columns: Observable<i32>,
    pub rows: Observable<i32>,
    pub cells: ObservableList<Rc<CartCellViewModel>>,
}

bindable!(CartPageViewModel { id, name, columns, rows, cells, fn is_empty });

impl CartPageViewModel {
    pub fn new(page: &CartPage, wall: &Weak<CartwallViewModel>) -> Rc<Self> {
        let cells = ObservableList::new();
        cells.extend((0..page.capacity()).map(|index| CartCellViewModel::new(index, &page.id, wall)));
        Rc::new(Self {
            id: page.id.clone(),
            name: Observable::new(page.name.clone()),
            columns: Observable::new(page.columns),
            rows: Observable::new(page.rows),
            cells,
        })
    }

    /// Aucune cellule remplie : la vue affiche un message plutot qu'une grille de cases vides.
    pub fn is_empty(&self) -> bool {
        self.cells.with(|cells| cells.iter().all(|cell| cell.is_empty()))
    }
}
