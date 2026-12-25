use std::{
    fmt,
    rc::{Rc, Weak},
};

use radio_ui::{
    bindable,
    model::{Command, Observable},
};

use crate::{
    services::DialogService,
    shell::{ScreenSite, ScreenViewModel, ShellViewModel, screen_keys::is},
    shortcuts::{KeyChord, KeyModifiers, KeyUse, ShortcutScope, shortcut_catalog},
};

/// L'ecran d'ou un editeur a ete ouvert : sa cle et son nom.
pub type Origin = Option<(&'static str, String)>;

/// Base des ecrans d'edition (cue, mix, voice track) : ouverts sur un element depuis un autre ecran, ils y reviennent a la fermeture ; l'antenne continue
/// derriere. Espace et les carts n'y agissent pas : Espace ecoute, les lettres posent. F1 affiche les touches de l'ecran.
pub struct EditorScreenViewModel {
    pub base: ScreenViewModel,
    pub dialogs: Rc<dyn DialogService>,
    shell: Weak<ShellViewModel>,
    /// Touches de l'ecran, dans l'ordre du catalogue.
    pub keys: Vec<Rc<KeyUse>>,
    pub show_keys: Observable<bool>,
    return_key: Observable<&'static str>,
    pub return_title: Observable<String>,
    pub toggle_keys_command: Command,
    pub go_back_command: Command,
}

bindable!(EditorScreenViewModel: IScreenKeyHandler {
    keys, show_keys, return_title, fn return_text, toggle_keys_command, go_back_command, ..base
});

impl fmt::Debug for EditorScreenViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "EditorScreenViewModel({})", self.base.key)
    }
}

impl EditorScreenViewModel {
    pub fn new(site: &ScreenSite, key: &'static str, title: &str, icon_key: &str, scope: ShortcutScope) -> Rc<Self> {
        Rc::new_cyclic(|this: &Weak<Self>| Self {
            base: ScreenViewModel::new(key, title, icon_key),
            dialogs: site.dialogs.clone(),
            shell: site.shell.clone(),
            keys: shortcut_catalog::keys_in(scope),
            show_keys: Observable::default(),
            return_key: Observable::new("antenne"),
            return_title: Observable::new("Antenne".to_owned()),
            toggle_keys_command: Command::new(this, |screen: &Self| screen.toggle_keys()),
            go_back_command: Command::new(this, Self::go_back),
        })
    }

    pub fn return_text(&self) -> String {
        self.return_title.with(|title| format!("Retour à {title}"))
    }

    pub fn return_key(&self) -> &'static str {
        self.return_key.get()
    }

    pub fn set_return(&self, origin: Origin) {
        if let Some((key, title)) = origin
            && key != self.base.key
        {
            self.return_key.set(key);
            self.return_title.set(title);
        }
    }

    /// Revient a l'ecran d'origine.
    pub fn go_back(&self) {
        if let Some(shell) = self.shell.upgrade() {
            shell.navigate(self.return_key.get());
        }
    }

    fn toggle_keys(&self) {
        self.show_keys.set(!self.show_keys.get());
    }

    /// F1, et Échap qui ferme d'abord l'aide. Vrai si la touche est prise.
    pub fn handle_common_key(&self, chord: &KeyChord) -> bool {
        let is_taken = is(chord, "F1", KeyModifiers::NONE) || (self.show_keys.get() && is(chord, "Escape", KeyModifiers::NONE));
        if is_taken {
            self.toggle_keys();
        }
        is_taken
    }

    /// Badge du rail tant que l'editeur a de quoi le dire.
    pub fn badge(&self, text: &str, tone: &str) {
        self.base.badge.set(text);
        self.base.badge_tone.set(tone);
    }
}
