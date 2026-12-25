//! Ecrans detaches : un ecran du rail s'affiche dans sa propre fenetre, sur le second ecran. Il garde sa selection, sa pre-ecoute et ce qu'il chargeait.

use std::rc::Rc;

use radio_ui::value::Value;

use super::ShellViewModel;
use crate::shell::{NavigationItem, ScreenRef, Severity, ToastShow};

impl ShellViewModel {
    /// L'ecran courant peut se detacher ; pas les editeurs.
    pub fn can_detach_current(&self) -> bool {
        self.current_screen
            .get()
            .and_then(|screen| self.nav_of(&screen))
            .is_some_and(|item| item.can_detach())
    }

    /// Cet ecran existe, peut se detacher et ne l'est pas encore.
    pub fn can_detach(&self, key: &str) -> bool {
        self.item(key).is_some_and(|item| item.can_detach() && !item.is_detached.get())
    }

    /// Bouton de la barre de titre et palette.
    pub fn detach_current(&self) {
        let Some(screen) = self.current_screen.get() else { return };
        if self.can_detach_current() {
            self.detach(screen.base().key);
        } else {
            self.toasts
                .show("Les éditeurs restent dans la fenêtre principale", Severity::Info, None);
        }
    }

    /// Detache un ecran du rail. L'ecran courant reste visible sans etre desactive, et la fenetre principale montre autre chose ; un ecran jusque-la cache
    /// s'active.
    pub fn detach(&self, key: &str) -> bool {
        let Some(item) = self.item(key).filter(|_| self.can_detach(key)) else {
            return false;
        };
        let Some(screen) = item.screen.clone() else { return false };
        if self.current_screen.get().as_ref() == Some(&screen) {
            let Some(next) = self.next_for_main_window() else { return false };
            self.show_in_main_window(&next, false, true);
        } else {
            screen.base().is_active.set(true);
            screen.on_activated();
        }
        item.is_detached.set(true);
        self.detached_screens.push(screen);
        true
    }

    /// « Ramener » : l'ecran passe de sa fenetre a la fenetre principale, sans etre desactive.
    pub(super) fn bring_back(&self, screen: &Value) {
        if let Some(item) = self
            .items()
            .into_iter()
            .find(|item| item.screen.as_ref().is_some_and(|own| own.is(screen)))
        {
            self.bring_back_item(&item);
        }
    }

    pub fn bring_back_screen(&self, screen: &ScreenRef) {
        if let Some(item) = self.nav_of(screen) {
            self.bring_back_item(&item);
        }
    }

    fn bring_back_item(&self, item: &Rc<NavigationItem>) {
        if self.leave_window(item) {
            self.show_in_main_window(item, true, false);
        }
    }

    /// Faux si l'ecran n'etait pas detache.
    fn leave_window(&self, item: &NavigationItem) -> bool {
        let was_detached = item.is_detached.get();
        if was_detached {
            item.is_detached.set(false);
            self.detached_screens.retain(|other| Some(other) != item.screen.as_ref());
        }
        was_detached
    }

    /// La fenetre detachee a ete fermee : l'ecran redevient une entree du rail. La fenetre principale ne bouge pas : fermer le second ecran ne remplace jamais
    /// l'Antenne sous les yeux de l'exploitant.
    pub fn detached_window_closed(&self, screen: &ScreenRef) {
        if self.nav_of(screen).is_some_and(|item| self.leave_window(&item)) {
            screen.base().is_active.set(false);
            screen.on_deactivated();
        }
    }

    /// Clic droit sur le rail.
    pub fn toggle_detach(&self, key: &str) {
        let Some(item) = self.item(key) else { return };
        if item.is_detached.get() {
            self.bring_back_item(&item);
        } else {
            self.detach(key);
        }
    }

    fn nav_of(&self, screen: &ScreenRef) -> Option<Rc<NavigationItem>> {
        self.items().into_iter().find(|item| item.screen.as_ref() == Some(screen))
    }

    /// Ce que montre la fenetre principale quand son ecran part : l'Antenne, puis la Mediatheque, puis la premiere entree libre.
    fn next_for_main_window(&self) -> Option<Rc<NavigationItem>> {
        let current = self.current_screen.get();
        let is_free =
            |item: &Rc<NavigationItem>| item.can_detach() && !item.is_detached.get() && item.is_enabled.get() && item.screen != current;
        let preferred = ["antenne", "mediatheque"].into_iter().filter_map(|key| self.item(key));
        preferred.chain(self.items()).find(is_free)
    }

    /// Change l'ecran de la fenetre principale. `activate` : faux pour un ecran deja visible, qui revient de sa fenetre.
    pub(super) fn show_in_main_window(&self, item: &Rc<NavigationItem>, deactivate_current: bool, activate: bool) {
        if let Some(old) = self.current_screen.get().filter(|_| deactivate_current) {
            old.base().is_active.set(false);
            old.on_deactivated();
        }
        for other in self.items() {
            other.is_selected.set(other == *item);
        }
        self.current_screen.set(item.screen.clone());
        if let Some(screen) = item.screen.as_ref().filter(|_| activate) {
            screen.base().is_active.set(true);
            screen.on_activated();
        }
    }
}
