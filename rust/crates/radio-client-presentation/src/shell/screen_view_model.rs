use std::{
    fmt,
    rc::{Rc, Weak},
};

use radio_ui::{
    bindable,
    model::{Bindable, Data, Observable, ToValue},
    value::Value,
};

use super::{PaletteCommand, ShellViewModel};
use crate::{abstractions::Answer, shortcuts::KeyChord};

/// Ce que tout ecran de la coquille montre dans le rail : a mettre dans un champ `base`, expose par `..base`.
#[derive(Debug)]
pub struct ScreenViewModel {
    /// Cle stable de navigation, aussi celle de la palette.
    pub key: &'static str,
    pub title: String,
    pub icon_key: String,
    pub is_active: Observable<bool>,
    /// Badge ecrit sur l'entree du rail (« ● », « REC ») ; vide : aucun.
    pub badge: Observable<String>,
    /// Ton du badge (warning, onair, cue).
    pub badge_tone: Observable<String>,
}

bindable!(ScreenViewModel {
    key,
    title,
    icon_key,
    is_active,
    badge,
    badge_tone
});

impl ScreenViewModel {
    pub fn new(key: &'static str, title: &str, icon_key: &str) -> Self {
        Self {
            key,
            title: title.to_owned(),
            icon_key: icon_key.to_owned(),
            is_active: Observable::default(),
            badge: Observable::default(),
            badge_tone: Observable::new("warning".to_owned()),
        }
    }
}

/// Un ecran de la coquille. Sa vue est trouvee par convention de nom : `XxxScreenViewModel` donne `XxxScreenView`.
pub trait Screen: Bindable {
    fn base(&self) -> &ScreenViewModel;

    /// Espace, ON, les carts et les actions sur la ligne de playlist agissent sur cet ecran. Faux s'il donne un autre sens a ces touches. FADE, STOP, les
    /// modes et la navigation restent valables partout.
    fn antenna_keys_active(&self) -> bool {
        true
    }

    /// Les touches des carts jouent depuis cet ecran.
    fn cart_keys_active(&self) -> bool {
        self.antenna_keys_active()
    }

    /// L'ecran devient visible, premiere visite comprise.
    fn on_activated(&self) {}

    /// Un autre ecran prend sa place.
    fn on_deactivated(&self) {}

    /// Touches propres a l'ecran, recues avant les raccourcis de l'antenne. Vrai : la touche est prise. `in_text_input` : le focus est dans un champ de
    /// saisie, qui garde ce qui lui revient.
    fn handle_key(&self, _chord: &KeyChord, _in_text_input: bool) -> bool {
        false
    }

    /// Un editeur ne se detache pas dans sa fenetre et s'efface quand on le quitte.
    fn is_editor(&self) -> bool {
        false
    }

    /// La coquille est construite, avec tous ses ecrans : c'est ici qu'un ecran s'abonne aux demandes de l'antenne (`shell.main().…_requested`) et aux
    /// autres ecrans (`shell.screen::<S>(cle)`). A ne retenir que par `Weak`.
    fn attached(&self, _shell: &Rc<ShellViewModel>) {}

    /// Actions rangees avec la navigation, en haut de la palette.
    fn navigation_palette(&self) -> Vec<PaletteCommand> {
        Vec::new()
    }

    /// Actions de l'ecran dans la palette. Relues quand les raccourcis du poste changent.
    fn palette(&self) -> Vec<PaletteCommand> {
        Vec::new()
    }

    /// Ouvre une partie de l'ecran : une page des Parametres (« connexion »), les touches d'un ecran dans l'Aide (sa cle).
    fn show_part(&self, _part: &str) {}

    /// Applique une saisie en cours avant de demander s'il y a des modifications. Rend la raison d'un refus.
    fn apply_pending_input(&self) -> Option<String> {
        None
    }

    /// Quelque chose serait perdu ou interrompu a la fermeture.
    fn needs_close_confirmation(&self) -> bool {
        false
    }

    /// Demande quoi faire de ce qui serait perdu. Faux : on reste, la coquille montre cet ecran.
    fn confirm_close(&self) -> Answer<bool> {
        Box::pin(std::future::ready(true))
    }
}

/// Un ecran tenu par la coquille.
#[derive(Clone)]
pub struct ScreenRef {
    screen: Rc<dyn Screen>,
    data: Data,
}

impl ScreenRef {
    pub fn new<S: Screen>(screen: Rc<S>) -> Self {
        Self {
            data: Data::new(screen.clone()),
            screen,
        }
    }

    pub fn downcast<S: Screen>(&self) -> Option<Rc<S>> {
        self.data.downcast()
    }

    /// Le meme objet que celui d'une liaison ?
    pub fn is(&self, value: &Value) -> bool {
        value.as_data() == Some(&self.data)
    }
}

impl std::ops::Deref for ScreenRef {
    type Target = dyn Screen;

    fn deref(&self) -> &Self::Target {
        &*self.screen
    }
}

impl PartialEq for ScreenRef {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.screen, &other.screen)
    }
}

impl fmt::Debug for ScreenRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ScreenRef({})", self.base().key)
    }
}

impl ToValue for ScreenRef {
    fn to_value(&self) -> Value {
        Value::Data(self.data.clone())
    }
}

/// Ecran annonce mais pas encore construit : ce qui viendra, et ou le trouver en attendant.
#[derive(Debug)]
pub struct ComingSoonScreenViewModel {
    base: ScreenViewModel,
    this: Weak<Self>,
    pub summary: String,
    pub meanwhile: String,
}

bindable!(ComingSoonScreenViewModel: ScreenViewModel { summary, meanwhile, ..base });

impl ComingSoonScreenViewModel {
    pub fn new(key: &'static str, title: &str, icon_key: &str, summary: &str, meanwhile: &str) -> Rc<Self> {
        Rc::new_cyclic(|this| Self {
            base: ScreenViewModel::new(key, title, icon_key),
            this: this.clone(),
            summary: summary.to_owned(),
            meanwhile: meanwhile.to_owned(),
        })
    }
}

impl Screen for ComingSoonScreenViewModel {
    fn base(&self) -> &ScreenViewModel {
        &self.base
    }

    fn is_editor(&self) -> bool {
        matches!(self.base.key, "cue" | "mix" | "voicetrack")
    }

    /// Une demande d'ouverture d'editeur mene au moins a cet ecran.
    fn attached(&self, shell: &Rc<ShellViewModel>) {
        let (main, key) = (shell.main(), self.base.key);
        let shell = Rc::downgrade(shell);
        let show = move || {
            if let Some(shell) = shell.upgrade() {
                shell.navigate(key);
            }
        };
        match key {
            "cue" => {
                let of_line = show.clone();
                main.cue_editor_requested.on(&self.this, move |_, _| show());
                main.line_cue_editor_requested.on(&self.this, move |_, _| of_line());
            }
            "mix" => main.mix_editor_requested.on(&self.this, move |_, _| show()),
            "voicetrack" => {
                let over = show.clone();
                main.voice_track_requested.on(&self.this, move |_, _| show());
                main.voice_over_requested.on(&self.this, move |_, _| over());
            }
            _ => {}
        }
    }
}
