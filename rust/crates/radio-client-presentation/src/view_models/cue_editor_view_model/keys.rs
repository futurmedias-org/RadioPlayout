//! Les gestes de l'editeur, table unique pour l'aide et le clavier. Le sens des touches est celui du poste : ← → au pas de 100 ms, Maj ×10, Ctrl ÷10 ; une lettre
//! pose le marqueur, Maj + sa lettre l'ecoute ; jamais Ctrl+I, Ctrl+O ni Ctrl+E.

use std::rc::Rc;

use radio_ui::instruments::CueMarker;

use super::CueEditorViewModel;
use crate::{shell::screen_keys::press, shortcuts::shortcut_catalog};

const STEP: i32 = CueEditorViewModel::CURSOR_STEP_MS;
const BIG_STEP: i32 = CueEditorViewModel::CURSOR_BIG_STEP_MS;
const FINE_STEP: i32 = CueEditorViewModel::CURSOR_FINE_STEP_MS;

/// Geste, description, action.
type Key = (&'static str, &'static str, fn(&CueEditorViewModel));

const KEYS: &[Key] = &[
    ("Space", "Écouter / pause depuis le curseur (PFL)", CueEditorViewModel::toggle_play),
    ("Escape", "Fermer (la pré-écoute s'arrête)", CueEditorViewModel::close),
    ("Return", "Enregistrer et fermer", |vm| {
        if vm.refuse_errors() {
            press(&vm.save_and_close_command);
        }
    }),
    ("Ctrl+S", "Enregistrer", |vm| {
        if vm.refuse_errors() && !vm.save_command.execute(&radio_ui::value::Value::Null) && !vm.is_dirty.get() {
            vm.status.set("Rien à enregistrer");
        }
    }),
    ("Ctrl+Z", "Annuler la dernière modification", CueEditorViewModel::undo),
    ("Left", "Curseur −100 ms", |vm| vm.nudge_cursor(-STEP)),
    ("Right", "Curseur +100 ms", |vm| vm.nudge_cursor(STEP)),
    ("Shift+Left", "Curseur −1 s", |vm| vm.nudge_cursor(-BIG_STEP)),
    ("Shift+Right", "Curseur +1 s", |vm| vm.nudge_cursor(BIG_STEP)),
    ("Ctrl+Left", "Curseur −10 ms", |vm| vm.nudge_cursor(-FINE_STEP)),
    ("Ctrl+Right", "Curseur +10 ms", |vm| vm.nudge_cursor(FINE_STEP)),
    ("Home", "Curseur sur le début", |vm| vm.seek(vm.cue_in_ms())),
    ("End", "Curseur sur la fin", |vm| vm.seek(vm.cue_out_ms())),
    ("Ctrl+Home", "Curseur au début du fichier", |vm| vm.seek(0)),
    ("Ctrl+End", "Curseur à la fin du fichier", |vm| vm.seek(vm.duration_ms.get())),
    ("Up", "Marqueur précédent", |vm| vm.select_adjacent_marker(-1)),
    ("Down", "Marqueur suivant", |vm| vm.select_adjacent_marker(1)),
    ("I", "Début au curseur", |vm| vm.set_marker_at_cursor(CueMarker::CueIn)),
    ("O", "Fin au curseur", |vm| vm.set_marker_at_cursor(CueMarker::CueOut)),
    ("S", "Enchaînement au curseur", |vm| vm.set_marker_at_cursor(CueMarker::Segue)),
    (
        "N",
        "Fin d'intro au curseur (puis Intro 2, Intro 3)",
        CueEditorViewModel::next_intro_at_cursor,
    ),
    ("R", "Début d'outro au curseur", |vm| {
        vm.set_marker_at_cursor(CueMarker::OutroStart)
    }),
    ("H", "Début d'extrait au curseur", |vm| vm.set_marker_at_cursor(CueMarker::HookIn)),
    ("J", "Fin d'extrait au curseur", |vm| vm.set_marker_at_cursor(CueMarker::HookOut)),
    ("L", "Début puis fin de boucle au curseur", CueEditorViewModel::loop_at_cursor),
    ("A", "Ancre au curseur", |vm| vm.set_marker_at_cursor(CueMarker::Anchor)),
    ("F", "Fin du fondu de sortie au curseur", CueEditorViewModel::fade_out_to_cursor),
    (
        "Delete",
        "Supprimer le marqueur choisi (intro, outro, enchaînement : même si l'analyse en propose un ; les autres : retour à l'automatique)",
        |vm| vm.remove_marker(vm.selected_marker.get()),
    ),
    ("Back", "supprimer le marqueur choisi", |vm| {
        vm.remove_marker(vm.selected_marker.get())
    }),
    ("Shift+Delete", "Marqueur choisi : revenir à l'automatique", |vm| {
        vm.reset_marker(vm.selected_marker.get())
    }),
    ("Shift+Back", "revenir à l'automatique", |vm| {
        vm.reset_marker(vm.selected_marker.get())
    }),
    ("P", "Écouter autour du marqueur choisi", |vm| {
        vm.test_marker(vm.selected_marker.get())
    }),
    (
        "Shift+P",
        "Écouter exactement depuis le marqueur choisi",
        CueEditorViewModel::play_from_selected,
    ),
    (
        "Shift+N",
        "Écouter l'intro (du début à la fin d'intro)",
        CueEditorViewModel::play_intro,
    ),
    (
        "Shift+S",
        "Écouter l'enchaînement (3 s avant, jusqu'à la fin)",
        CueEditorViewModel::play_segue,
    ),
    ("Shift+O", "Écouter la fin (les 5 dernières secondes)", CueEditorViewModel::play_end),
    ("1", "Choisir Début", |vm| vm.select_marker(CueMarker::CueIn)),
    ("2", "Choisir Intro", |vm| vm.select_marker(CueMarker::IntroEnd)),
    ("3", "Choisir Outro", |vm| vm.select_marker(CueMarker::OutroStart)),
    ("4", "Choisir Enchaînement", |vm| vm.select_marker(CueMarker::Segue)),
    ("5", "Choisir Fin", |vm| vm.select_marker(CueMarker::CueOut)),
    ("+", "Zoom avant autour du curseur", |vm| vm.zoom(2.0, vm.playhead_ms.get())),
    ("-", "Zoom arrière", |vm| vm.zoom(0.5, vm.playhead_ms.get())),
    ("0", "Ajuster : tout le fichier", CueEditorViewModel::zoom_all),
    ("Z", "Zoom sur le marqueur choisi (20 s)", CueEditorViewModel::zoom_selected),
];

/// Un raccourci de l'editeur, ecrit comme sur le bouton.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyHint {
    pub gesture: &'static str,
    pub description: String,
}

/// Tous les gestes, dans l'ordre de l'aide.
pub fn shortcuts() -> Vec<KeyHint> {
    let describe = |&(gesture, description, _): &Key| {
        let like = match gesture {
            "Back" => format!("Comme {} : ", shortcut_catalog::display("Delete")),
            "Shift+Back" => format!("Comme {} : ", shortcut_catalog::display("Shift+Delete")),
            _ => String::new(),
        };
        KeyHint {
            gesture,
            description: format!("{like}{description}"),
        }
    };
    KEYS.iter().map(describe).collect()
}

impl CueEditorViewModel {
    /// Traite un geste ecrit (« I », « Ctrl+S », « Shift+Left »). Faux si l'editeur ne le connait pas. Jamais appele pendant une saisie.
    pub fn handle_key(self: &Rc<Self>, gesture: &str) -> bool {
        let key = KEYS.iter().find(|(known, ..)| *known == gesture);
        if let Some((.., run)) = key {
            run(self);
        }
        key.is_some()
    }

    /// Rien ne s'enregistre avec des marqueurs incoherents : faux, et c'est dit.
    fn refuse_errors(&self) -> bool {
        let is_coherent = !self.has_errors();
        if !is_coherent && self.has_item() {
            self.status
                .set(format!("Corrigez les marqueurs avant d'enregistrer : {}", self.errors_text()));
        }
        is_coherent
    }
}
