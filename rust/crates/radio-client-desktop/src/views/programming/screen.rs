//! L'ecran : l'onglet choisi prend le clavier tout de suite.

use std::rc::Rc;

use radio_client_presentation::programming::{ProgrammingScreenViewModel, ProgrammingTab};
use radio_ui::{
    input::{FocusMethod, Modifiers},
    tree::{ElementId, Tree},
    ui::Ui,
};

use super::grid::focus_grid;
use crate::views::{bound, focus_list, model, on_values};

pub(super) fn install(ui: &Ui) {
    ui.set_code("ProgrammingScreenView", |tree, view| {
        bound::<ProgrammingScreenViewModel>(tree, view, |tree, view, screen, keep| {
            screen.ensure_loaded();
            let shown = Rc::downgrade(screen);
            let tab = move || shown.upgrade().map(|screen| screen.selected_tab.get());
            on_values(tree, view, keep, tab, focus_page);
            tree.post(move |tree| focus_page(tree, view));
        });
    });
}

fn focus_page(tree: &mut Tree, view: ElementId) {
    let Some(screen) = model::<ProgrammingScreenViewModel>(tree, view).filter(|_| tree.is_effectively_visible(view)) else {
        return;
    };
    let (page, list) = match screen.selected_tab.get() {
        ProgrammingTab::Log => ("LogPageView", "DayList"),
        ProgrammingTab::Grid => ("GridPageView", ""),
        ProgrammingTab::Clocks => ("ClocksPageView", "SlotList"),
        ProgrammingTab::VoiceTracks => ("VoiceTrackPageView", "VoiceList"),
        _ => {
            tree.focus(view, FocusMethod::Unspecified, Modifiers::NONE);
            return;
        }
    };
    match tree.find_name(view, page) {
        Some(page) if list.is_empty() => focus_grid(tree, page),
        Some(page) => focus_list(tree, page, list),
        None => {}
    }
}
