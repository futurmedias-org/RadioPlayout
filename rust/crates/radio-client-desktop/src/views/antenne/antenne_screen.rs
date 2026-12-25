//! Ecran Antenne : ranger la playlist a la souris, y deposer des lignes de la mediatheque.

use std::rc::Rc;

use radio_client_presentation::{
    abstractions::start,
    antenne::AntenneScreenViewModel,
    view_models::{MainViewModel, PlaylistItemViewModel},
};
use radio_ui::{
    input::{DragEffects, Event, EventKind},
    registry::types as t,
    tree::{ElementId, Tree},
    ui::Ui,
    value::Value,
};

use super::dragged_media;
use crate::views::{
    MEDIA_ROWS, bound, data, model, on_values,
    shell::list_row_drag::{ListRowDrag, RowRules},
    update_layout,
};

pub(super) fn install(ui: &Ui) {
    ui.set_code("AntenneScreenView", |tree, view| {
        let Some(list) = tree.find_name(view, "PlaylistList") else { return };
        ListRowDrag::attach(tree, list, Lines { view });
        bound::<AntenneScreenViewModel>(tree, view, move |tree, view, screen, keep| {
            let air = screen.air.clone();
            on_values(
                tree,
                view,
                keep,
                move || air.line_to_show.get(),
                move |tree, view| show_on_air(tree, view, list),
            );
            // Une reprise arrivee pendant que l'ecran etait ailleurs.
            tree.post(move |tree| show_on_air(tree, view, list));
        });
        tree.on(list, EventKind::DragOver, move |tree, _, event| {
            let Some(air) = air(tree, view) else { return };
            if !event.drag.as_ref().is_some_and(|drag| drag.contains(MEDIA_ROWS)) {
                return;
            }
            let can_drop = air.drop_index_for_media(line_under(tree, event, &air)) >= 0;
            event.effects = if can_drop { DragEffects::COPY } else { DragEffects::NONE };
            event.handled = true;
        });
        tree.on(list, EventKind::Drop, move |tree, _, event| {
            let Some((air, media)) = air(tree, view).zip(dragged_media(event)) else {
                return;
            };
            event.handled = true;
            let index = line_under(tree, event, &air);
            start(async move { _ = air.drop_media_range(&media, index).await });
        });
    });
    // Un clic hors de la recherche la ferme sans rien ajouter.
    ui.set_handler("AntenneScreenView.OnAddScrimPressed", |tree, id, event| {
        if let Some(screen) = model::<AntenneScreenViewModel>(tree, id) {
            screen.close_add_picker();
        }
        event.handled = true;
    });
}

/// Amene le titre a l'antenne a l'ecran, avec les lignes qui le suivent. L'ecran absent, la demande attend son retour.
fn show_on_air(tree: &mut Tree, view: ElementId, list: ElementId) {
    const FOLLOWING: usize = 4;
    let Some(air) = air(tree, view).filter(|_| tree.is_effectively_visible(list)) else {
        return;
    };
    let Some(line) = air.line_to_show.get() else { return };
    air.line_to_show.set(None);
    let lines = air.playlist.to_vec();
    if let Some(index) = lines.iter().position(|other| *other == line) {
        // La liste prend d'abord sa place : elle ne defile pas avant.
        update_layout(tree);
        tree.scroll_to_item(list, (index + FOLLOWING).min(lines.len() - 1));
        tree.scroll_to_item(list, index);
    }
}

fn air(tree: &Tree, view: ElementId) -> Option<Rc<MainViewModel>> {
    Some(model::<AntenneScreenViewModel>(tree, view)?.air.clone())
}

/// Rang de la ligne sous la souris ; la fin de la playlist, si elle n'est sur aucune.
fn line_under(tree: &Tree, event: &Event, air: &MainViewModel) -> i32 {
    let lines = air.playlist.to_vec();
    let under = tree.closest(event.source, t::LIST_BOX_ITEM);
    let line = under.and_then(|under| model::<PlaylistItemViewModel>(tree, under));
    match line {
        Some(line) => lines.iter().position(|other| *other == line).map_or(-1, |index| index as i32),
        None => lines.len() as i32,
    }
}

/// Une ligne en attente se glisse a la souris ; Ctrl+↑ / ↓ et le menu de la ligne restent.
struct Lines {
    view: ElementId,
}

impl Lines {
    fn moved(&self, tree: &Tree, item: &Value) -> Option<(Rc<MainViewModel>, Rc<PlaylistItemViewModel>)> {
        air(tree, self.view).zip(data(item))
    }

    /// La ligne, et le rang ou elle tomberait.
    fn place(&self, tree: &Tree, item: &Value, target: &Value, after: bool) -> Option<(Rc<MainViewModel>, Rc<PlaylistItemViewModel>, i32)> {
        let (air, line) = self.moved(tree, item)?;
        let target = data::<PlaylistItemViewModel>(target)?;
        let index = air.playlist.to_vec().iter().position(|other| *other == target);
        Some((air, line, index.map_or(-1, |index| index as i32) + i32::from(after)))
    }
}

impl RowRules for Lines {
    fn can_drag(&self, tree: &Tree, item: &Value) -> bool {
        self.moved(tree, item).is_some_and(|(air, line)| air.can_move_item(&line))
    }

    fn can_drop(&self, tree: &Tree, item: &Value, target: &Value, after: bool) -> bool {
        self.place(tree, item, target, after)
            .is_some_and(|(air, line, index)| air.drop_index_for(&line, index) >= 0)
    }

    fn dropped(&self, tree: &mut Tree, item: &Value, target: &Value, after: bool) {
        let Some((air, line, index)) = self.place(tree, item, target, after) else {
            return;
        };
        let to = air.drop_index_for(&line, index);
        if to < 0 {
            return;
        }
        air.move_item(&line, to);
        // La liste deselectionne une ligne deplacee : elle reste choisie, y compris quand l'etat du serveur revient.
        air.selected_item.set(Some(line.clone()));
        tree.post(move |_| {
            if air.playlist.to_vec().contains(&line) {
                air.selected_item.set(Some(line));
            }
        });
    }

    fn drag_refusal(&self, tree: &Tree, item: &Value) -> Option<String> {
        let (air, line) = self.moved(tree, item)?;
        air.move_refusal(&line)
    }

    fn drop_refusal(&self, tree: &Tree, item: &Value, target: &Value, after: bool) -> Option<String> {
        let (air, line, index) = self.place(tree, item, target, after)?;
        air.drop_refusal(&line, index)
    }

    fn refused(&self, tree: &mut Tree, why: &str) {
        if let Some(air) = air(tree, self.view) {
            air.say_refusal(why);
        }
    }
}
