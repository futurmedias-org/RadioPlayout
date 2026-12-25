//! Choisir le son d'une case, ou l'element a ajouter a la playlist : le clavier va a la recherche, la ligne choisie reste a l'ecran.

use radio_client_presentation::antenne::{CartPickRow, CartPickerViewModel, CartwallScreenViewModel, PlaylistAddPickerViewModel};
use radio_ui::{
    input::{EventKind, FocusMethod},
    model::ToValue,
    registry::{properties as p, types as t},
    tree::{ElementId, Tree},
    ui::Ui,
    value::Value,
};

use crate::views::{focus_later, model, show_item};

pub(super) fn install(ui: &Ui) {
    ui.set_code("CartPickerView", |tree, view| {
        let Some(list) = searches(tree, view, "SearchBox", "List") else {
            return;
        };
        // Un double clic place le son.
        tree.on(list, EventKind::DoubleTapped, move |tree, _, event| {
            let Some(picker) = model::<CartPickerViewModel>(tree, view) else {
                return;
            };
            if tree.closest(event.source, t::LIST_BOX_ITEM).is_some() {
                if picker.confirm_command.can_execute(&Value::Null) {
                    picker.confirm_command.execute(&Value::Null);
                }
                event.handled = true;
            }
        });
        // « Médiathèque… » : l'ecran ferme le choix et ouvre la mediatheque.
        if let Some(library) = tree.find_name(view, "OpenLibraryButton") {
            tree.on(library, EventKind::Click, move |tree, _, _| {
                if let Some(screen) = tree
                    .visual_ancestors(view)
                    .find_map(|id| model::<CartwallScreenViewModel>(tree, id))
                {
                    screen.browse_library();
                }
            });
        }
    });
    ui.set_code("PlaylistAddPickerView", |tree, view| {
        let Some(list) = searches(tree, view, "AddSearchBox", "AddResults") else {
            return;
        };
        // Un clic sur une ligne l'insere.
        tree.on(list, EventKind::Tapped, move |tree, _, event| {
            let Some(picker) = model::<PlaylistAddPickerViewModel>(tree, view) else {
                return;
            };
            let line = tree.closest(event.source, t::LIST_BOX_ITEM);
            if let Some(row) = line.and_then(|line| model::<CartPickRow>(tree, line)) {
                picker.pick_command.execute(&row.to_value());
                event.handled = true;
            }
        });
    });
}

/// A l'ouverture, le clavier va au champ ; rend la liste.
fn searches(tree: &mut Tree, view: ElementId, field: &'static str, list: &str) -> Option<ElementId> {
    tree.on_change(view, p::DATA_CONTEXT, move |tree, view| {
        if !tree.value(view, p::DATA_CONTEXT).is_null() {
            focus_later(tree, view, field, FocusMethod::Unspecified);
        }
    });
    let list = tree.find_name(view, list)?;
    tree.on_change(list, p::SELECTED_ITEM, |tree, list| {
        let selected = tree.value(list, p::SELECTED_ITEM);
        show_item(tree, list, &selected);
    });
    Some(list)
}
