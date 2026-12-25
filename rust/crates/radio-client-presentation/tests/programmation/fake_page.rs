//! Un onglet d'edition reduit a ce que l'ecran lui demande.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use radio_client_presentation::{
    abstractions::Answer,
    programming::{PageKey, PageSite, ProgrammingOptions, ProgrammingPage, ProgrammingTab, pages::Pages},
    services::{Domains, answered},
};
use radio_ui::{
    bindable,
    model::{Data, Observable},
};

#[derive(Default)]
pub struct FakePage {
    pub shown: Cell<u32>,
    pub reloads: RefCell<Vec<Vec<String>>>,
    pub discards: Cell<u32>,
    /// Ce qui n'est pas enregistre.
    pub unsaved: Observable<Option<String>>,
    pub keys: RefCell<Vec<String>>,
    /// Refus de la saisie en cours.
    pub pending: RefCell<Option<String>>,
    this: RefCell<std::rc::Weak<Self>>,
}

bindable!(FakePage { unsaved });

impl FakePage {
    fn new() -> Rc<Self> {
        let page = Rc::new(Self::default());
        page.this.replace(Rc::downgrade(&page));
        page
    }

    pub fn change(&self, what: &str) {
        self.unsaved.set(Some(what.to_owned()));
    }

    pub fn save(&self) {
        self.unsaved.set(None);
    }

    pub fn reload_count(&self) -> usize {
        self.reloads.borrow().len()
    }
}

impl ProgrammingPage for FakePage {
    fn data(&self) -> Data {
        Data::new(self.this.borrow().upgrade().unwrap())
    }

    fn shown(&self) {
        self.shown.set(self.shown.get() + 1);
    }

    fn is_loaded(&self) -> bool {
        self.shown.get() > 0
    }

    fn unsaved_part(&self) -> Option<String> {
        self.unsaved.get()
    }

    fn reload(&self, domains: &Domains) -> Answer<()> {
        self.reloads.borrow_mut().push(domains.iter().cloned().collect());
        answered(())
    }

    fn discard_edits(&self) {
        self.discards.set(self.discards.get() + 1);
        self.save();
    }

    fn handle_key(&self, key: &PageKey<'_>) -> bool {
        self.keys.borrow_mut().push(key.name.to_owned());
        key.name == "S"
    }

    fn apply_pending_input(&self) -> Option<String> {
        self.pending.borrow().clone()
    }
}

/// Grille, Horloges et Règles, dans un autre ordre que celui des onglets.
pub struct FakePages {
    pub grid: Rc<FakePage>,
    pub clocks: Rc<FakePage>,
    pub rules: Rc<FakePage>,
}

impl FakePages {
    pub fn new() -> Self {
        Self {
            grid: FakePage::new(),
            clocks: FakePage::new(),
            rules: FakePage::new(),
        }
    }

    pub fn options(&self) -> Rc<dyn Fn() -> ProgrammingOptions> {
        let [rules, grid, clocks] = [&self.rules, &self.grid, &self.clocks].map(Rc::clone);
        let build = move |_: &PageSite| -> Pages {
            vec![
                (ProgrammingTab::Rules, rules.clone()),
                (ProgrammingTab::Grid, grid.clone()),
                (ProgrammingTab::Clocks, clocks.clone()),
            ]
        };
        let build = Rc::new(build);
        Rc::new(move || ProgrammingOptions {
            pages: build.clone(),
            ..ProgrammingOptions::default()
        })
    }
}
