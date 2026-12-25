use std::{cell::RefCell, fmt, rc::Rc};

use radio_ui::{bindable, model::Command, value::Value};

use crate::{
    shell::{Screen, ScreenViewModel},
    shortcuts::KeyChord,
    view_models::CartwallViewModel,
};

/// Ecran Cartoucheur : les pages de carts en pleine taille, deux volets, SOLO / MIX, et ce qui les remplit. Toute la logique est dans [`CartwallViewModel`], qui
/// vit sans cet ecran : F1–F9, F11 et Maj+F1–F12 jouent aussi depuis l'Antenne.
pub struct CartwallScreenViewModel {
    base: ScreenViewModel,
    pub cartwall: Rc<CartwallViewModel>,
    /// Ouvre la mediatheque, d'ou un glisser revient par le rail ; pose par la coquille.
    open_library: RefCell<Option<Rc<dyn Fn()>>>,
}

bindable!(CartwallScreenViewModel: ScreenViewModel, IScreenKeyHandler { cartwall, ..base });

impl fmt::Debug for CartwallScreenViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CartwallScreenViewModel")
            .field("cartwall", &self.cartwall)
            .finish_non_exhaustive()
    }
}

impl CartwallScreenViewModel {
    pub fn new(cartwall: Rc<CartwallViewModel>) -> Rc<Self> {
        Rc::new(Self {
            base: ScreenViewModel::new("cartoucheur", "Cartoucheur", "Icon.layout-grid"),
            cartwall,
            open_library: RefCell::default(),
        })
    }

    pub fn set_open_library(&self, open: impl Fn() + 'static) {
        self.open_library.replace(Some(Rc::new(open)));
    }

    pub fn browse_library(&self) {
        self.cartwall.close_picker();
        let open = self.open_library.borrow().clone();
        if let Some(open) = open {
            open();
        }
    }
}

pub(super) fn press(command: &Command) {
    command.execute(&Value::Null);
}

impl Screen for CartwallScreenViewModel {
    fn base(&self) -> &ScreenViewModel {
        &self.base
    }

    /// Pas de playlist ici : Espace ne lance jamais PLAY NEXT, Suppr ne retire aucune ligne.
    fn antenna_keys_active(&self) -> bool {
        false
    }

    fn cart_keys_active(&self) -> bool {
        true
    }

    fn on_deactivated(&self) {
        self.cartwall.close_picker();
    }

    /// Choix d'un son ouvert : la frappe reste a la recherche, ↑ ↓ choisissent, Entrée place, Échap ferme ; Espace ne fait rien sous le choix. Les touches de
    /// fonction passent.
    fn handle_key(&self, chord: &KeyChord, in_text_input: bool) -> bool {
        let Some(picker) = self.cartwall.picker.get() else {
            return false;
        };
        match chord.key.as_str() {
            "Escape" => press(&picker.cancel_command),
            "Down" => picker.media.move_selection(1),
            "Up" => picker.media.move_selection(-1),
            "Return" | "Enter" => press(&picker.confirm_command),
            "Space" => return !in_text_input,
            _ => return false,
        }
        true
    }
}
