use std::fmt;

use radio_ui::{
    bindable,
    model::{Command, Observable},
};

use super::ScreenRef;

/// Une entree du rail : ecran interne, ou lien externe (Administration dans le navigateur).
pub struct NavigationItem {
    pub key: &'static str,
    pub label: &'static str,
    pub icon_key: &'static str,
    /// Raccourci ecrit (« Ctrl+M ») ; vide sans raccourci. Suit les raccourcis du poste.
    pub gesture: Observable<String>,
    /// `None` : l'entree ouvre une page du navigateur.
    pub screen: Option<ScreenRef>,
    pub is_selected: Observable<bool>,
    pub is_enabled: Observable<bool>,
    /// Premiere entree d'un groupe : un filet la separe des precedentes.
    pub is_group_start: bool,
    /// Le raccourci, ou pourquoi l'entree est inactive.
    pub tool_tip: Observable<String>,
    /// L'ecran s'affiche dans sa propre fenetre ; le clic l'amene devant.
    pub is_detached: Observable<bool>,
    /// Naviguer, ou ouvrir le navigateur ; parametre : `key`.
    pub command: Command,
    /// Clic droit : detacher ou ramener ; parametre : `key`.
    pub detach_command: Command,
}

bindable!(NavigationItem {
    key, label, icon_key, gesture, screen, fn is_external, command, is_selected, is_enabled, is_group_start, tool_tip, is_detached, fn can_detach,
    fn detach_label, detach_command,
});

impl fmt::Debug for NavigationItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "NavigationItem({})", self.key)
    }
}

impl NavigationItem {
    pub fn is_external(&self) -> bool {
        self.screen.is_none()
    }

    /// Tout ecran du rail se detache, sauf les editeurs : ils s'ouvrent sur un element et reviennent d'ou ils viennent.
    pub fn can_detach(&self) -> bool {
        self.screen.as_ref().is_some_and(|screen| !screen.is_editor())
    }

    pub fn detach_label(&self) -> &'static str {
        if self.is_detached.get() {
            "Ramener dans la fenêtre principale"
        } else {
            "Détacher vers le second écran"
        }
    }
}
