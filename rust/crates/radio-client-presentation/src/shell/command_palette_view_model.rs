use std::{cell::RefCell, fmt, rc::Rc, rc::Weak};

use radio_ui::{
    bindable,
    model::{Command, Observable, ObservableList, ToValue},
    value::Value,
};
use unicode_normalization::UnicodeNormalization;
use unicode_properties::{GeneralCategory, UnicodeGeneralCategory};

type Reason = Rc<dyn Fn() -> Option<String>>;

/// Une action de la palette : titre (verbe), section, raccourci ecrit, icone, commande.
pub struct PaletteCommand {
    pub title: String,
    pub section: String,
    /// Raccourci ecrit en francais (« Ctrl+Entrée ») ; vide sans raccourci.
    pub gesture: String,
    pub icon_key: String,
    pub command: Command,
    pub parameter: Value,
    /// Mots de recherche en plus du titre.
    pub keywords: String,
    locked: Option<Reason>,
    search_text: String,
}

bindable!(PaletteCommand { title, section, gesture, fn has_gesture, icon_key, command, parameter, keywords, fn locked_reason, fn is_locked, fn can_execute });

impl fmt::Debug for PaletteCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PaletteCommand({})", self.title)
    }
}

impl PaletteCommand {
    pub fn new(title: impl Into<String>, section: &str, icon_key: &str, command: Command) -> Self {
        Self {
            title: title.into(),
            section: section.to_owned(),
            gesture: String::new(),
            icon_key: icon_key.to_owned(),
            command,
            parameter: Value::Null,
            keywords: String::new(),
            locked: None,
            search_text: String::new(),
        }
    }

    #[must_use]
    pub fn gesture(mut self, gesture: impl Into<String>) -> Self {
        self.gesture = gesture.into();
        self
    }

    #[must_use]
    pub fn parameter(mut self, parameter: impl ToValue) -> Self {
        self.parameter = parameter.to_value();
        self
    }

    #[must_use]
    pub fn keywords(mut self, keywords: impl Into<String>) -> Self {
        self.keywords = keywords.into();
        self
    }

    /// Dit pourquoi l'action ne part pas en ce moment (verrou AUTO) : elle reste listee, la raison est ecrite.
    #[must_use]
    pub fn locked(mut self, reason: impl Fn() -> Option<String> + 'static) -> Self {
        self.locked = Some(Rc::new(reason));
        self
    }

    pub fn has_gesture(&self) -> bool {
        !self.gesture.is_empty()
    }

    pub fn locked_reason(&self) -> Option<String> {
        self.locked.as_ref().and_then(|reason| reason())
    }

    pub fn is_locked(&self) -> bool {
        self.locked_reason().is_some()
    }

    pub fn can_execute(&self) -> bool {
        self.command.can_execute(&self.parameter)
    }
}

/// Palette de commandes (Ctrl+K) : toutes les actions du poste, filtrees a la frappe sans accents ni casse ; chaque mot doit apparaitre.
pub struct CommandPaletteViewModel {
    all: RefCell<Vec<Rc<PaletteCommand>>>,
    pub results: ObservableList<Rc<PaletteCommand>>,
    pub is_open: Observable<bool>,
    pub query: Observable<String>,
    pub selected: Observable<Option<Rc<PaletteCommand>>>,
    pub open_command: Command,
    pub close_command: Command,
    pub toggle_command: Command,
    pub execute_selected_command: Command,
    pub execute_command: Command,
}

bindable!(CommandPaletteViewModel {
    results, is_open, query, selected, fn count_text, open_command, close_command, toggle_command, execute_selected_command, execute_command,
});

impl fmt::Debug for CommandPaletteViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CommandPaletteViewModel({} actions)", self.all.borrow().len())
    }
}

impl CommandPaletteViewModel {
    pub fn new() -> Rc<Self> {
        Rc::new_cyclic(|this: &Weak<Self>| {
            let palette = Self {
                all: RefCell::default(),
                results: ObservableList::new(),
                is_open: Observable::default(),
                query: Observable::default(),
                selected: Observable::default(),
                open_command: Command::new(this, Self::open),
                close_command: Command::new(this, Self::close),
                toggle_command: Command::new(this, Self::toggle),
                execute_selected_command: Command::new(this, Self::execute_selected),
                execute_command: Command::with(this, |palette: &Self, command: Option<Rc<PaletteCommand>>| palette.execute(command)),
            };
            palette.query.changed(this, |palette, _| palette.filter());
            palette
        })
    }

    /// « 12 actions », ecrit sous le champ.
    pub fn count_text(&self) -> String {
        match self.results.len() {
            0 => "Aucune action ne correspond".to_owned(),
            1 => "1 action".to_owned(),
            n => format!("{n} actions"),
        }
    }

    /// Actions connues, dans l'ordre d'enregistrement.
    pub fn all(&self) -> Vec<Rc<PaletteCommand>> {
        self.all.borrow().clone()
    }

    pub fn register(&self, mut command: PaletteCommand) {
        command.search_text = fold(&format!(
            "{} {} {} {}",
            command.title, command.section, command.gesture, command.keywords
        ));
        self.all.borrow_mut().push(Rc::new(command));
    }

    /// Oublie toutes les actions : la coquille les reconstruit quand les raccourcis du poste changent.
    pub fn clear(&self) {
        drop(self.all.take());
    }

    pub fn open(&self) {
        self.query.set("");
        self.filter();
        self.is_open.set(true);
    }

    pub fn close(&self) {
        self.is_open.set(false);
    }

    pub fn toggle(&self) {
        if self.is_open.get() { self.close() } else { self.open() }
    }

    /// Deplace la selection en boucle (-1 : monte ; +1 : descend).
    pub fn move_selection(&self, delta: i32) {
        let count = self.results.len() as i32;
        if count == 0 {
            self.selected.set(None);
            return;
        }
        let at = self.selected.get().and_then(|s| self.results.index_of(&s)).map_or(-1, |i| i as i32);
        self.selected.set(self.results.get((at + delta).rem_euclid(count) as usize));
    }

    pub fn execute_selected(&self) {
        self.execute(self.selected.get());
    }

    /// Lance l'action. La palette se ferme d'abord : l'action agit sur l'ecran derriere.
    pub fn execute(&self, command: Option<Rc<PaletteCommand>>) {
        if let Some(command) = command {
            self.close();
            command.command.execute(&command.parameter);
        }
    }

    fn filter(&self) {
        let query = self.query.with(|query| fold(query));
        let words: Vec<_> = query.split(' ').filter(|word| !word.is_empty()).collect();
        let found: Vec<_> = self
            .all
            .borrow()
            .iter()
            .filter(|c| words.iter().all(|word| c.search_text.contains(word)))
            .cloned()
            .collect();
        self.results.replace_all(found);
        self.selected.set(self.results.get(0));
    }
}

/// Texte sans accents ni casse, pour la recherche. Les symboles des gestes macOS deviennent des mots (« ⇧⌘G » → « maj cmd g »).
pub fn fold(text: &str) -> String {
    let mut folded = String::with_capacity(text.len());
    for c in text.nfd() {
        match c {
            '⌘' => folded.push_str(" cmd "),
            '⌥' => folded.push_str(" option "),
            '⇧' => folded.push_str(" maj "),
            '⌃' => folded.push_str(" ctrl "),
            '↩' => folded.push_str(" entree "),
            '⎋' => folded.push_str(" echap "),
            '⌫' => folded.push_str(" retour "),
            '⌦' => folded.push_str(" suppr "),
            c if c.general_category() == GeneralCategory::NonspacingMark => {}
            c => folded.push(lower(c)),
        }
    }
    folded
}

/// Minuscule d'un seul caractere, comme `ToLowerInvariant`.
fn lower(c: char) -> char {
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(single), None) => single,
        _ => c,
    }
}
