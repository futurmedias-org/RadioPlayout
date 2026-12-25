use std::{
    fmt,
    rc::{Rc, Weak},
};

use radio_ui::{
    bindable,
    instruments::CueMarker,
    model::{Command, Observable},
};

use super::{CueEditorViewModel, errors, markers::can_be_none, removed_text};
use crate::{shortcuts::shortcut_catalog, view_models::cue_time};

/// Une ligne de la liste des marqueurs : libelle, valeur a saisir, origine, erreur et boutons.
pub struct MarkerRowViewModel {
    owner: Weak<CueEditorViewModel>,
    pub marker: CueMarker,
    /// Nom a l'ecran (bouton, table, drapeau).
    pub label: &'static str,
    /// Le meme avec son article, pour une phrase.
    pub noun: &'static str,
    pub hint: &'static str,
    pub color_key: &'static str,
    /// Touche qui pose ce marqueur au curseur.
    pub key: &'static str,
    /// Champ de saisie : Entrée ou la perte du focus valide, Échap remet la valeur.
    pub edit_text: Observable<String>,

    pub select_command: Command,
    pub nudge_command: Command,
    pub set_here_command: Command,
    pub reset_command: Command,
    pub remove_command: Command,
    pub test_command: Command,
    pub go_to_command: Command,
}

bindable!(MarkerRowViewModel {
    marker, label, noun, hint, color_key, key, fn value_ms, fn has_value, fn value_text, fn is_manual, fn is_selected, fn is_none,
    fn origin_text, fn reset_label, fn reset_menu_label, fn can_reset, fn reset_hint, fn can_be_none, fn can_remove, fn remove_name, fn remove_hint,
    fn error_text, fn has_error, fn set_here_hint, edit_text, select_command, nudge_command, set_here_command, reset_command, remove_command, test_command,
    go_to_command,
});

impl fmt::Debug for MarkerRowViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MarkerRowViewModel({} {})", self.label, self.value_text())
    }
}

impl MarkerRowViewModel {
    pub(super) fn new(owner: Weak<CueEditorViewModel>, marker: CueMarker) -> Rc<Self> {
        // Vocabulaire du glossaire : jamais CUE-IN, SEGUE ni HOOK a l'ecran.
        let (label, noun, hint, color_key, key) = match marker {
            CueMarker::CueIn => ("Début", "le début", "premier instant audible", "Brush.Ready", "I"),
            CueMarker::IntroEnd => (
                "Intro",
                "la fin d'intro",
                "fin d'intro : on peut parler jusque-là",
                "Brush.Mode.Auto",
                "N",
            ),
            CueMarker::Intro2 => ("Intro 2", "Intro 2", "deuxième point de parole", "Brush.Mode.Auto", "N"),
            CueMarker::Intro3 => ("Intro 3", "Intro 3", "troisième point de parole", "Brush.Mode.Auto", "N"),
            CueMarker::HookIn => (
                "Extrait",
                "le début d'extrait",
                "début du passage teaser (extraits à venir)",
                "Brush.Type.Ad",
                "H",
            ),
            CueMarker::HookOut => ("Fin d'extrait", "la fin d'extrait", "fin du passage teaser", "Brush.Type.Ad", "J"),
            CueMarker::LoopIn => ("Boucle", "le début de boucle", "début de boucle (tapis)", "Brush.Type.Bed", "L"),
            CueMarker::LoopOut => (
                "Fin de boucle",
                "la fin de boucle",
                "retour au début de boucle",
                "Brush.Type.Bed",
                "L",
            ),
            CueMarker::OutroStart => (
                "Outro",
                "le début d'outro",
                "début de la partie finale : parole possible jusqu'à la fin",
                "Brush.Type.Voicetrack",
                "R",
            ),
            CueMarker::Segue => ("Enchaînement", "l'enchaînement", "le suivant démarre ici", "Brush.Alert", "S"),
            CueMarker::Anchor => ("Ancre", "l'ancre", "tombe pile sur l'heure fixe", "Brush.Focus", "A"),
            CueMarker::CueOut => ("Fin", "la fin", "dernier instant utile", "Brush.OnAir", "O"),
        };
        Rc::new_cyclic(|this: &Weak<Self>| {
            // Tout geste sur la ligne la choisit d'abord.
            let act = |run: fn(&Self, &CueEditorViewModel)| {
                Command::new(this, move |row: &Self| {
                    if let Some(owner) = row.owner.upgrade() {
                        owner.select_marker(row.marker);
                        run(row, &owner);
                    }
                })
            };
            Self {
                owner,
                marker,
                label,
                noun,
                hint,
                color_key,
                key,
                edit_text: Observable::default(),
                select_command: act(|_, _| {}),
                nudge_command: Command::with(this, |row: &Self, delta_ms: i32| {
                    if let Some(owner) = row.owner.upgrade() {
                        owner.select_marker(row.marker);
                        let from = row.value_ms().unwrap_or_else(|| owner.playhead_ms.get());
                        owner.move_marker(row.marker, from.saturating_add(delta_ms), false);
                    }
                }),
                set_here_command: act(|row, owner| owner.move_marker(row.marker, owner.playhead_ms.get(), false)),
                reset_command: act(|row, owner| owner.reset_marker(row.marker)),
                remove_command: act(|row, owner| owner.remove_marker(row.marker)),
                test_command: act(|row, owner| owner.test_marker(row.marker)),
                go_to_command: act(|row, owner| {
                    if let Some(ms) = row.value_ms() {
                        owner.seek(ms);
                    }
                }),
            }
        })
    }

    fn read<T: Default>(&self, read: impl FnOnce(&CueEditorViewModel) -> T) -> T {
        self.owner.upgrade().map(|owner| read(&owner)).unwrap_or_default()
    }

    pub fn value_ms(&self) -> Option<i32> {
        self.read(|owner| owner.marker_value(self.marker))
    }

    pub fn has_value(&self) -> bool {
        self.value_ms().is_some()
    }

    /// « 0:00.18 », ou « — ».
    pub fn value_text(&self) -> String {
        self.value_ms().map_or_else(|| "—".to_owned(), cue_time::format)
    }

    pub fn is_manual(&self) -> bool {
        self.read(|owner| owner.is_manual(self.marker))
    }

    pub fn is_selected(&self) -> bool {
        self.read(|owner| owner.selected_marker.get() == self.marker)
    }

    /// Supprime pour de bon.
    pub fn is_none(&self) -> bool {
        self.read(|owner| owner.is_none(self.marker))
    }

    fn has_auto(&self) -> bool {
        self.read(|owner| owner.auto_value(self.marker).is_some())
    }

    pub fn origin_text(&self) -> &'static str {
        if self.is_none() {
            "supprimé"
        } else if self.is_manual() {
            "manuel"
        } else if !self.has_value() {
            "non posé"
        } else if self.has_auto() {
            "auto"
        } else {
            ""
        }
    }

    /// Le geste rend une valeur automatique ; sinon il n'y a rien a remettre et il efface.
    fn goes_back_to_auto(&self) -> bool {
        self.has_auto() || self.is_none()
    }

    pub fn reset_label(&self) -> &'static str {
        if self.goes_back_to_auto() { "Auto" } else { "Effacer" }
    }

    /// Le meme geste, dans le menu contextuel.
    pub fn reset_menu_label(&self) -> &'static str {
        if self.goes_back_to_auto() { "Automatique" } else { "Effacer" }
    }

    /// Aussi quand le marqueur manque alors que l'analyse en propose un (ligne de playlist) : « Auto » le remet.
    pub fn can_reset(&self) -> bool {
        self.is_manual() || self.is_none() || self.has_value() != self.has_auto()
    }

    pub fn reset_hint(&self) -> String {
        let what = if self.goes_back_to_auto() {
            "Revenir à la valeur automatique"
        } else {
            "Effacer la valeur posée à la main"
        };
        format!("{what} ({})", shortcut_catalog::display("Shift+Delete"))
    }

    pub fn can_be_none(&self) -> bool {
        can_be_none(self.marker)
    }

    pub fn can_remove(&self) -> bool {
        self.read(|owner| owner.can_remove_marker(self.marker))
    }

    pub fn remove_name(&self) -> String {
        format!("Supprimer {}", self.noun)
    }

    /// Ce que fait « Supprimer », ou pourquoi il n'est pas offert.
    pub fn remove_hint(&self) -> String {
        if let Some(reason) = self.read(CueEditorViewModel::none_unavailable_reason) {
            return reason.to_owned();
        }
        if self.is_none() {
            let pronoun = if self.marker == CueMarker::Segue { "le" } else { "la" };
            format!("{} : « Auto » {pronoun} remet", removed_text(self.marker))
        } else if !self.has_value() {
            format!("{} : aucun marqueur à supprimer", self.label)
        } else {
            format!(
                "Supprimer {}, même si l'analyse en propose une valeur ({})",
                self.noun,
                shortcut_catalog::display("Delete")
            )
        }
    }

    /// Ce que cette ligne a d'incoherent.
    pub fn error_text(&self) -> String {
        self.read(|owner| {
            owner.errors.with(|errors| {
                let mine = errors.iter().filter(|error| errors::markers_of(error).contains(&self.marker));
                mine.map(|error| errors::say(error)).collect::<Vec<_>>().join(" ")
            })
        })
    }

    pub fn has_error(&self) -> bool {
        !self.error_text().is_empty()
    }

    pub fn set_here_hint(&self) -> String {
        format!("Poser {} au curseur ({})", self.noun, self.key)
    }

    /// Remet la valeur courante dans le champ.
    pub fn refresh(&self) {
        self.edit_text.set(self.value_ms().map(cue_time::format).unwrap_or_default());
    }

    /// Valide la saisie : vrai si le marqueur a change. Un texte vide l'efface ; un texte illisible est remis a la valeur courante.
    pub fn commit_edit(&self) -> bool {
        let Some(owner) = self.owner.upgrade() else { return false };
        let text = self.edit_text.with(|text| text.trim().to_owned());
        if text.is_empty() {
            let clears = self.has_value() && self.can_reset();
            if clears {
                owner.select_marker(self.marker);
                owner.reset_marker(self.marker);
            } else {
                self.refresh();
            }
            return clears;
        }
        let value = self.value_ms();
        // Un temps au centieme ne deplace pas un marqueur pose a la milliseconde.
        if value.is_some_and(|value| text == cue_time::format(value)) {
            self.refresh();
            return false;
        }
        let Some(ms) = cue_time::parse(&text) else {
            owner.status.set(format!(
                "{} : temps illisible « {text} » (attendu m:ss.cc, par exemple 2:35.12)",
                self.label
            ));
            self.refresh();
            return false;
        };
        if value == Some(ms) {
            self.refresh();
            return false;
        }
        owner.select_marker(self.marker);
        owner.move_marker(self.marker, ms, false);
        let placed = self.value_ms();
        if placed != Some(ms) {
            let at = cue_time::format(placed.unwrap_or(ms));
            owner.status.set(format!("{} ramené à {at} (entre ses voisins)", self.label));
        }
        true
    }

    pub fn cancel_edit(&self) {
        self.refresh();
    }
}
