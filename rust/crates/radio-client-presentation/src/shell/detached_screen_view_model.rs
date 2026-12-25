use std::rc::Rc;

use radio_ui::bindable;

use super::{ScreenRef, ShellViewModel};

/// Ce que montre une fenetre detachee : un ecran du rail et, autour, de quoi garder l'antenne sous les yeux.
#[derive(Debug)]
pub struct DetachedScreenViewModel {
    pub shell: Rc<ShellViewModel>,
    pub screen: ScreenRef,
}

bindable!(DetachedScreenViewModel { shell, screen, fn window_title, fn is_not_antenne });

impl DetachedScreenViewModel {
    pub fn new(shell: Rc<ShellViewModel>, screen: ScreenRef) -> Rc<Self> {
        Rc::new(Self { shell, screen })
    }

    pub fn window_title(&self) -> String {
        format!("{} · {}", self.screen.base().title, self.shell.main().station_name.get())
    }

    /// Le rappel « ON AIR » est inutile dans la fenetre de l'Antenne elle-meme.
    pub fn is_not_antenne(&self) -> bool {
        self.screen.base().key != "antenne"
    }
}
