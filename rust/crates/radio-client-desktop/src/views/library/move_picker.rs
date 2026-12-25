//! « Déplacer vers… » : la ligne choisie reste a l'ecran, un double clic valide.

use radio_client_presentation::library::{MediaLibraryScreenViewModel, MoveTargetPickerViewModel};
use radio_ui::{
    input::EventKind,
    registry::{properties as p, types as t},
    ui::Ui,
    value::Value,
};

use crate::views::{model, show_item};

pub(super) fn install(ui: &Ui) {
    ui.set_code("MoveTargetPickerView", |tree, view| {
        // Le nom du dossier se saisit sur l'ecran, pas ici.
        if let Some(button) = tree.find_name(view, "NewFolderButton") {
            tree.on(button, EventKind::Click, move |tree, _, _| {
                let screen = tree
                    .visual_ancestors(view)
                    .find_map(|id| model::<MediaLibraryScreenViewModel>(tree, id));
                if let Some(screen) = screen {
                    screen.new_folder_command.execute(&Value::Null);
                }
            });
        }
        let Some(list) = tree.find_name(view, "List") else { return };
        tree.on_change(list, p::SELECTED_ITEM, |tree, list| {
            let selected = tree.value(list, p::SELECTED_ITEM);
            show_item(tree, list, &selected);
        });
        tree.on(list, EventKind::DoubleTapped, move |tree, _, event| {
            let Some(picker) = model::<MoveTargetPickerViewModel>(tree, view) else {
                return;
            };
            if tree.closest(event.source, t::LIST_BOX_ITEM).is_some() {
                picker.confirm_command.execute(&Value::Null);
                event.handled = true;
            }
        });
    });
}
