//! Paramètres du poste : une station se glisse dans l'ordre des stations ; une autre section s'ouvre en haut.

use std::rc::Rc;

use radio_client_presentation::{
    settings::PosteSettingsScreenViewModel,
    shell::{AntennaSwitcherViewModel, StationChip},
};
use radio_ui::{
    tree::{ElementId, Tree},
    ui::Ui,
    value::{Point, Value},
};

use super::{
    bound, data, model, on_values,
    shell::list_row_drag::{ListRowDrag, RowRules},
};

pub(super) fn install(ui: &Ui) {
    ui.set_code("SettingsScreenView", |tree, view| {
        if let Some(list) = tree.find_name(view, "StationOrderList") {
            ListRowDrag::attach(tree, list, Stations { view });
        }
        bound::<PosteSettingsScreenViewModel>(tree, view, |tree, view, screen, keep| {
            let screen = Rc::downgrade(screen);
            let page = move || screen.upgrade().map(|screen| screen.selected_page.get());
            on_values(tree, view, keep, page, |tree, view| {
                if let Some(scroll) = tree.find_name(view, "PageScroll") {
                    tree.set_scroll_offset(scroll, Point::default());
                }
            });
        });
    });
}

/// Ordre des stations du compte ; les fleches et « Mettre en premier » restent. Garde tout de suite.
struct Stations {
    view: ElementId,
}

impl Stations {
    fn moved(&self, tree: &Tree, item: &Value, target: &Value) -> Option<(Rc<AntennaSwitcherViewModel>, Rc<StationChip>, Rc<StationChip>)> {
        let stations = model::<PosteSettingsScreenViewModel>(tree, self.view)?.stations.get()?;
        Some((stations, data(item)?, data(target)?))
    }
}

impl RowRules for Stations {
    fn can_drag(&self, _tree: &Tree, item: &Value) -> bool {
        data::<StationChip>(item).is_some()
    }

    fn can_drop(&self, tree: &Tree, item: &Value, target: &Value, after: bool) -> bool {
        self.moved(tree, item, target)
            .is_some_and(|(stations, station, target)| stations.would_move(&station, &target, after))
    }

    fn dropped(&self, tree: &mut Tree, item: &Value, target: &Value, after: bool) {
        if let Some((stations, station, target)) = self.moved(tree, item, target) {
            stations.move_beside(&station, &target, after);
        }
    }
}
