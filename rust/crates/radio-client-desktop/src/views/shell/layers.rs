//! Le dialogue et les bandeaux du poste, les memes dans toutes ses fenetres.

use radio_client_presentation::shell::{DetachedScreenViewModel, DialogHostViewModel, ToastViewModel};
use radio_ui::{
    attach_title_bar,
    input::FocusMethod,
    tree::{ElementId, Tree},
    ui::Ui,
};

use crate::views::{descendants, focus_later, follow, model};

pub(super) fn install(ui: &Ui) {
    // Chaque fenetre a son propre focus : le dialogue le prend dans toutes, et celle qui a le clavier recoit les touches.
    ui.set_code("DialogLayer", |tree, view| {
        follow(tree, view, "Current", |tree, view, _| focus_choice(tree, view))
    });

    // Au survol, le compte a rebours s'arrete, sur toutes les fenetres.
    for (name, is_held) in [("ToastLayer.OnToastEnter", true), ("ToastLayer.OnToastExit", false)] {
        ui.set_handler(name, move |tree, id, _| {
            if let Some(toast) = model::<ToastViewModel>(tree, id) {
                toast.is_held.set(is_held);
            }
        });
    }

    ui.set_code("DetachedScreenWindow", |tree, view| {
        if let Some(bar) = tree.find_name(view, "TitleBar") {
            attach_title_bar(tree, bar);
        }
    });
    ui.set_handler("DetachedScreenWindow.OnOnAirStripPressed", |tree, id, _| {
        if let Some(window) = model::<DetachedScreenViewModel>(tree, id) {
            window.shell.navigate("antenne");
        }
    });
}

/// Le choix sur quand l'action detruit quelque chose, le verbe sinon : Entrée ne clique jamais ce qui est sous le voile.
fn focus_choice(tree: &mut Tree, view: ElementId) {
    let Some(dialog) = model::<DialogHostViewModel>(tree, view).and_then(|host| host.current.get()) else {
        return;
    };
    let choice = if dialog.is_destructive() { "SafeButton" } else { "VerbButton" };
    focus_later(tree, view, choice, FocusMethod::Tab);
}

/// La fenetre vient d'avoir le clavier : un dialogue ouvert le reprend.
pub(super) fn window_activated(tree: &mut Tree) {
    let is_layer = |tree: &Tree, id: ElementId| &*tree.registry().type_info(tree.element(id).type_id).name == "DialogLayer";
    let layer = tree.root().and_then(|root| descendants(tree, root).find(|id| is_layer(tree, *id)));
    if let Some(layer) = layer {
        focus_choice(tree, layer);
    }
}
