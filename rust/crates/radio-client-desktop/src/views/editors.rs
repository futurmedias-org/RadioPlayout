//! Editeurs de cue et de mix : l'onde ou la ligne de temps prend le clavier a l'ouverture, marqueurs et champs de temps du cue, segment du fondu. L'aide des
//! touches se referme d'un clic a cote.

use std::rc::Rc;

use radio_client_presentation::{
    editors::{CueEditorScreenViewModel, MixEditorScreenViewModel},
    view_models::MarkerRowViewModel,
};
use radio_ui::{
    input::{FocusMethod, Key},
    registry::{properties as p, types as t},
    tree::{ElementId, Tree},
    ui::Ui,
    value::Value,
};

use crate::views::{bound, descendants, focus_later, model, on_values};

pub(super) fn install(ui: &Ui) {
    ui.set_handler("EditorKeysPanel.OnScrimPressed", |tree, panel, _| {
        let close = tree.registry().find_property(tree.element(panel).type_id, "CloseCommand");
        if let Some(Value::Data(close)) = close.map(|close| tree.value(panel, close)) {
            close.execute(&Value::Null);
        }
    });
    cue(ui);
    ui.set_code("MixEditorScreenView", |tree, view| {
        bound::<MixEditorScreenViewModel>(tree, view, |tree, view, screen, keep| {
            let screen = screen.clone();
            on_values(
                tree,
                view,
                keep,
                move || screen.editor.get().as_ref().map(Rc::as_ptr),
                focus_timeline,
            );
            focus_timeline(tree, view);
        });
    });
}

fn focus_timeline(tree: &mut Tree, view: ElementId) {
    if model::<MixEditorScreenViewModel>(tree, view).is_some_and(|screen| screen.has_content()) {
        focus_later(tree, view, "Timeline", FocusMethod::Unspecified);
    }
}

fn cue(ui: &Ui) {
    ui.set_code("CueEditorScreenView", |tree, view| {
        bound::<CueEditorScreenViewModel>(tree, view, |tree, view, screen, keep| {
            let (opened, fading) = (screen.clone(), screen.clone());
            on_values(tree, view, keep, move || opened.editor.get().as_ref().map(Rc::as_ptr), open_cue);
            on_values(
                tree,
                view,
                keep,
                move || fading.editor.get().and_then(|editor| editor.fade_out_ms()),
                mark_fade,
            );
            open_cue(tree, view);
        });
    });
    // Un clic choisit le marqueur, un double clic y amene le curseur ; ses boutons gardent leur geste.
    ui.set_handler("CueEditorScreenView.OnMarkerTapped", |tree, id, event| {
        if tree.closest(event.source, t::BUTTON).is_some() {
            return;
        }
        if let Some(row) = model::<MarkerRowViewModel>(tree, id) {
            row.select_command.execute(&Value::Null);
        }
        focus_wave(tree, id);
    });
    ui.set_handler("CueEditorScreenView.OnMarkerDoubleTapped", |tree, id, event| {
        let row = model::<MarkerRowViewModel>(tree, id).filter(|_| tree.closest(event.source, t::BUTTON).is_none());
        if let Some(row) = row {
            row.go_to_command.execute(&Value::Null);
        }
    });
    ui.set_handler("CueEditorScreenView.OnTimeBoxGotFocus", |tree, field, _| {
        tree.select_all(field);
        if let Some(row) = model::<MarkerRowViewModel>(tree, field) {
            row.select_command.execute(&Value::Null);
        }
    });
    ui.set_handler("CueEditorScreenView.OnTimeBoxLostFocus", |tree, field, _| {
        if let Some(row) = model::<MarkerRowViewModel>(tree, field) {
            row.commit_edit();
        }
    });
    // Entrée valide, Échap remet la valeur.
    ui.set_handler("CueEditorScreenView.OnTimeBoxKeyDown", |tree, field, event| {
        let Some(row) = model::<MarkerRowViewModel>(tree, field) else {
            return;
        };
        match event.key {
            Key::Enter => _ = row.commit_edit(),
            Key::Escape => row.cancel_edit(),
            _ => return,
        }
        focus_wave(tree, field);
        event.handled = true;
    });
}

/// L'onde prend le clavier : les touches vont a l'editeur.
fn open_cue(tree: &mut Tree, view: ElementId) {
    if screen_of(tree, view).is_some_and(|screen| screen.has_content()) {
        focus_later(tree, view, "Wave", FocusMethod::Unspecified);
        tree.post(move |tree| mark_fade(tree, view));
    }
}

fn screen_of(tree: &Tree, view: ElementId) -> Option<Rc<CueEditorScreenViewModel>> {
    model(tree, view)
}

fn focus_wave(tree: &mut Tree, id: ElementId) {
    let wave = tree.closest(id, t::USER_CONTROL).and_then(|view| tree.find_name(view, "Wave"));
    if let Some(wave) = wave {
        tree.focus(wave, FocusMethod::Unspecified, radio_ui::input::Modifiers::NONE);
    }
}

/// Le segment du fondu de sortie qui correspond a la valeur est enfonce ; une valeur hors segments est ecrite a cote.
fn mark_fade(tree: &mut Tree, view: ElementId) {
    let fade = screen_of(tree, view)
        .and_then(|screen| screen.editor.get())
        .and_then(|editor| editor.fade_out_ms())
        .map_or(0, i64::from);
    let Some(choices) = tree.find_name(view, "FadeChoices") else {
        return;
    };
    let buttons: Vec<_> = descendants(tree, choices).filter(|id| tree.is_a(*id, t::BUTTON)).collect();
    for button in buttons {
        let is_selected = tree.value(button, p::TAG).as_int() == Some(fade);
        tree.set_class(button, "selected", is_selected);
    }
}
