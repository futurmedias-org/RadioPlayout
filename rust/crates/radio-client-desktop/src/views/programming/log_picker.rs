//! « Ajouter des éléments » du LOG : le clavier va a la recherche, un double clic insere, plusieurs lignes se glissent vers l'heure.

use radio_client_presentation::{antenne::CartPickRow, programming::LogAddPickerViewModel};
use radio_ui::{
    input::EventKind,
    model::ToValue,
    registry::properties as p,
    tree::{ElementId, Tree},
    ui::Ui,
};

use super::media_drag;
use crate::views::{bound, data, focus_field, line, model, on_event, show_item};

pub(super) fn install(ui: &Ui) {
    ui.set_code("LogAddPickerView", |tree, view| {
        let Some(list) = tree.find_name(view, "PickerResults") else {
            return;
        };
        tree.on(list, EventKind::DoubleTapped, move |tree, _, event| {
            let picker = model::<LogAddPickerViewModel>(tree, view);
            if let Some((picker, row)) = picker.zip(line::<CartPickRow>(tree, event.source)) {
                picker.pick_command.execute(&row.to_value());
                event.handled = true;
            }
        });
        tree.on(list, EventKind::SelectionChanged, move |tree, list, _| {
            if let Some(picker) = model::<LogAddPickerViewModel>(tree, view) {
                let rows: Vec<_> = tree.selected_items(list).iter().filter_map(data).collect();
                picker.set_selected_rows(&rows);
            }
        });
        tree.on_change(list, p::SELECTED_ITEM, |tree, list| {
            let selected = tree.value(list, p::SELECTED_ITEM);
            show_item(tree, list, &selected);
        });
        media_drag::attach(tree, list, move |tree, item| {
            let picker = model::<LogAddPickerViewModel>(tree, view).zip(data::<CartPickRow>(item));
            picker.map_or_else(Vec::new, |(picker, row)| {
                picker.rows_to_drag(&row).iter().map(|row| row.id).collect()
            })
        });
        bound::<LogAddPickerViewModel>(tree, view, |tree, view, picker, keep| {
            on_event(tree, view, keep, &picker.focus_search_requested, |tree, view, ()| {
                focus_search(tree, view)
            });
            focus_search(tree, view);
        });
    });
}

/// Le clavier va a la recherche : a l'ouverture, et sur Inser quand la fenetre est deja la.
pub(super) fn focus_search(tree: &mut Tree, view: ElementId) {
    tree.post(move |tree| {
        if model::<LogAddPickerViewModel>(tree, view).is_some() {
            focus_field(tree, view, "PickerSearch");
        }
    });
}
