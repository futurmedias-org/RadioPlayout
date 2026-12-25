//! Ecran de connexion. A chaque etape du second facteur, il revient en haut, et le curseur va au champ quand il n'y a que lui a remplir.

use radio_client_presentation::{
    abstractions::start,
    view_models::{ConnectStep, ConnectViewModel},
};
use radio_ui::{
    input::{EventKind, FocusMethod, PointerButton},
    registry::properties as p,
    tree::{ElementId, Tree},
    ui::Ui,
    value::Point,
};

use crate::views::{focus_later, follow, model};

pub(super) fn install(ui: &Ui) {
    ui.set_code("ConnectView", |tree, view| {
        if let Some(bar) = tree.find_name(view, "TitleBar") {
            tree.on(bar, EventKind::PointerPressed, |tree, _, event| {
                if event.is_down(PointerButton::Left) {
                    tree.begin_window_move();
                }
            });
        }
        tree.on_change(view, p::DATA_CONTEXT, |tree, view| {
            let Some(connect) = model::<ConnectViewModel>(tree, view) else {
                return;
            };
            // Reconnexion : le compte est prerempli, seul le mot de passe reste a saisir.
            if connect.is_reconnect() {
                focus_later(tree, view, "PasswordBox", FocusMethod::Unspecified);
            }
            // La session gardee par « Rester connecté » reprend, une seule fois par ecran.
            start(connect.start());
        });
        follow(tree, view, "Step", |tree, view, _| {
            tree.post(move |tree| step_changed(tree, view));
        });
    });
}

fn step_changed(tree: &mut Tree, view: ElementId) {
    let Some(connect) = model::<ConnectViewModel>(tree, view) else {
        return;
    };
    if let Some(scroll) = tree.find_name(view, "FormScroll") {
        tree.set_scroll_offset(scroll, Point::default());
    }
    let is_reconnect = connect.is_reconnect();
    // Le volet de l'antenne ouverte ne prend pas le clavier de l'antenne pour un code redemande.
    let field = match connect.step.get() {
        ConnectStep::Code => "CodeBox",
        ConnectStep::SessionCode if !is_reconnect => "CodeBox",
        ConnectStep::Credentials if is_reconnect => "PasswordBox",
        _ => return,
    };
    focus_later(tree, view, field, FocusMethod::Unspecified);
}
