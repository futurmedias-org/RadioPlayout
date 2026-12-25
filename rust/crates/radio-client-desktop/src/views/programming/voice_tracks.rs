//! Voice track : la voix choisie reste a l'ecran avec l'en-tete de son heure, un double clic l'enregistre.

use radio_client_presentation::programming::{VoiceTrackPageViewModel, VoiceTrackRow};
use radio_ui::{
    input::EventKind,
    model::ToValue,
    registry::properties as p,
    tree::{ElementId, Tree},
    ui::Ui,
};

use crate::views::{bound, model, on_event, update_layout};

pub(super) fn install(ui: &Ui) {
    ui.set_code("VoiceTrackPage", |tree, view| {
        let Some(list) = tree.find_name(view, "VoiceList") else { return };
        tree.on(list, EventKind::DoubleTapped, move |tree, _, _| {
            let page = model::<VoiceTrackPageViewModel>(tree, view);
            if let Some((page, item)) = page.and_then(|page| page.selected_item().map(|item| (page, item))) {
                page.record_command.execute(&item.to_value());
            }
        });
        bound::<VoiceTrackPageViewModel>(tree, view, move |tree, view, page, keep| {
            on_event(tree, view, keep, &page.rows_rebuilt, move |tree, view, ()| reveal(tree, view, list));
        });
    });
}

fn reveal(tree: &mut Tree, view: ElementId, list: ElementId) {
    let Some(page) = model::<VoiceTrackPageViewModel>(tree, view) else {
        return;
    };
    let selected = tree.value(list, p::SELECTED_ITEM);
    let rows = page.rows.to_vec();
    let Some(index) = rows.iter().position(|row| row.as_item().is_some() && row.to_value() == selected) else {
        return;
    };
    // La liste prend d'abord sa place : elle ne defile pas avant.
    update_layout(tree);
    if let Some(header) = rows[..index].iter().rposition(|row| matches!(row, VoiceTrackRow::Hour(_))) {
        tree.scroll_to_item(list, header);
    }
    tree.scroll_to_item(list, index);
}
