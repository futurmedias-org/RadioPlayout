use std::rc::{Rc, Weak};

use radio_ui::{
    bindable,
    model::{Command, Observable},
};

use crate::shortcuts::shortcut_catalog::{self as catalog, ShortcutDefinition};

/// Un raccourci remappable de l'antenne : geste capture a l'appui (format du fichier de reglages, « Ctrl+D1 »), affiche en francais (« Ctrl+1 »), defaut rappele
/// quand il differe, conflit ecrit (meme touche qu'une autre commande, ou touche qui veut dire autre chose ailleurs dans le poste).
#[derive(Debug)]
pub struct ShortcutRowViewModel {
    pub definition: &'static ShortcutDefinition,
    pub gesture: Observable<String>,
    /// Conflit bloquant (meme touche qu'une autre commande) ou avertissement (sens different ailleurs) ; vide sinon.
    pub conflict: Observable<String>,
    /// Le conflit bloque l'enregistrement (doublon, geste illisible).
    pub is_blocking: Observable<bool>,
    pub restore_default_command: Command,
}

bindable!(ShortcutRowViewModel {
    fn label, fn default_display, fn group, gesture, conflict, is_blocking, fn is_default, fn display, fn has_conflict, fn default_text,
    restore_default_command,
});

impl ShortcutRowViewModel {
    pub(super) fn new(definition: &'static ShortcutDefinition, gesture: String) -> Rc<Self> {
        Rc::new_cyclic(|this: &Weak<Self>| Self {
            definition,
            gesture: Observable::new(gesture),
            conflict: Observable::default(),
            is_blocking: Observable::default(),
            restore_default_command: Command::new(this, Self::restore_default),
        })
    }

    pub fn label(&self) -> &'static str {
        self.definition.label
    }

    pub fn default_display(&self) -> String {
        catalog::display(self.definition.default_gesture)
    }

    /// Groupe de la ligne, comme dans l'aide.
    pub fn group(&self) -> &'static str {
        match self.definition.key {
            "PlayNext" | "Fade" | "Stop" | "Microphone" => "Antenne",
            "ModeAuto" | "ModeAssist" | "ModeLive" => "Modes",
            "PlaySelectedNext" | "PlaySelectedNow" | "Pfl" | "Recycle" | "Remove" | "MoveUp" | "MoveDown" => "Ligne de la playlist",
            _ => "Fenêtres et outils",
        }
    }

    pub fn is_default(&self) -> bool {
        let default = self.definition.default_gesture;
        self.gesture
            .with(|gesture| catalog::same_gesture(gesture, default) || gesture.trim().eq_ignore_ascii_case(default))
    }

    pub fn display(&self) -> String {
        self.gesture.with(|gesture| catalog::display(gesture))
    }

    pub fn has_conflict(&self) -> bool {
        !self.conflict.with(String::is_empty)
    }

    /// « par défaut : Ctrl+1 » quand le geste a ete change ; vide sinon.
    pub fn default_text(&self) -> String {
        if self.is_default() {
            String::new()
        } else {
            format!("par défaut : {}", self.default_display())
        }
    }

    pub(super) fn restore_default(&self) {
        self.gesture.set(self.definition.default_gesture);
    }
}

/// Un groupe de raccourcis, le meme que dans l'aide.
#[derive(Debug)]
pub struct ShortcutGroupViewModel {
    pub title: &'static str,
    pub rows: Vec<Rc<ShortcutRowViewModel>>,
}

bindable!(ShortcutGroupViewModel { title, rows });

impl ShortcutGroupViewModel {
    /// Groupes dans l'ordre de leur premiere ligne.
    pub(super) fn of(rows: &[Rc<ShortcutRowViewModel>]) -> Vec<Rc<Self>> {
        let mut groups: Vec<Self> = Vec::new();
        for row in rows {
            match groups.iter_mut().find(|group| group.title == row.group()) {
                Some(group) => group.rows.push(row.clone()),
                None => groups.push(Self {
                    title: row.group(),
                    rows: vec![row.clone()],
                }),
            }
        }
        groups.into_iter().map(Rc::new).collect()
    }
}
