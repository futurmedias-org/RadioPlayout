//! Ecran Aide : a l'arrivee et sur Ctrl+F, le clavier va a la recherche.

use radio_client_presentation::help::HelpScreenViewModel;
use radio_ui::{
    tree::{ElementId, Tree},
    ui::Ui,
};

use super::{bound, focus_field, on_event};

pub(super) fn install(ui: &Ui) {
    ui.set_code("HelpScreenView", |tree, view| {
        bound::<HelpScreenViewModel>(tree, view, |tree, view, screen, keep| {
            on_event(tree, view, keep, &screen.focus_search_requested, |tree, view, ()| {
                focus_search(tree, view)
            });
            tree.post(move |tree| focus_search(tree, view));
        });
    });
}

fn focus_search(tree: &mut Tree, view: ElementId) {
    if tree.is_effectively_visible(view) {
        focus_field(tree, view, "Search");
    }
}
