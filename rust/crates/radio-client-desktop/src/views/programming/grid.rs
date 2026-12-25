//! Grille : clic = la case seule, Ctrl+clic = une de plus ou de moins, Maj+clic ou glisser = le rectangle depuis l'ancre ; au pinceau, chaque case
//! touchee recoit l'horloge. Le clavier passe par l'ecran.

use std::{cell::RefCell, rc::Rc};

use radio_client_presentation::{programming::GridPageViewModel, view_models::GridCellViewModel};
use radio_ui::{
    input::{EventKind, FocusMethod, Modifiers, Phase, PointerButton},
    model::ToValue,
    tree::{ElementId, Tree},
    ui::Ui,
};

use crate::views::model;

pub(super) fn install(ui: &Ui) {
    ui.set_code("GridPage", |tree, view| {
        let Some(host) = tree.find_name(view, "GridHost") else { return };
        // Derniere case touchee par le glisser en cours.
        let last: Rc<RefCell<Option<Rc<GridCellViewModel>>>> = Rc::default();
        let pressed = last.clone();
        tree.add_handler(host, EventKind::PointerPressed, Phase::Tunnel, false, move |tree, host, event| {
            let Some((page, cell)) = model::<GridPageViewModel>(tree, view).zip(cell_of(tree, event.source)) else {
                return;
            };
            let grid = &page.grid;
            tree.focus(host, FocusMethod::Pointer, Modifiers::NONE);
            if event.is_down(PointerButton::Right) {
                grid.open_context(&cell);
                return;
            }
            if !event.is_down(PointerButton::Left) {
                return;
            }
            let adds = is_command(event.modifiers);
            if grid.is_paint_mode.get() {
                grid.paint_command.execute(&cell.to_value());
            } else if event.modifiers.contains(Modifiers::SHIFT) {
                grid.select_range(&cell, adds);
            } else if adds {
                grid.toggle_cell_command.execute(&cell.to_value());
            } else {
                grid.select_only_command.execute(&cell.to_value());
            }
            pressed.replace(Some(cell));
            event.handled = true;
        });
        let moved = last.clone();
        tree.add_handler(host, EventKind::PointerMoved, Phase::Tunnel, false, move |tree, host, event| {
            let Some(before) = moved.borrow().clone().filter(|_| event.is_down(PointerButton::Left)) else {
                return;
            };
            let under = tree
                .hit_test(tree.window_of(host), event.position)
                .filter(|id| tree.contains(host, *id));
            let cell = under.and_then(|id| cell_of(tree, id)).filter(|cell| !Rc::ptr_eq(cell, &before));
            let Some((page, cell)) = model::<GridPageViewModel>(tree, view).zip(cell) else {
                return;
            };
            moved.replace(Some(cell.clone()));
            if page.grid.is_paint_mode.get() {
                page.grid.paint_command.execute(&cell.to_value());
            } else {
                page.grid.select_range(&cell, is_command(event.modifiers));
            }
        });
        tree.add_handler(host, EventKind::PointerReleased, Phase::Tunnel, true, move |_, _, _| {
            _ = last.take()
        });
    });
}

/// Donne le clavier a la grille.
pub(super) fn focus_grid(tree: &mut Tree, page: ElementId) {
    if let Some(host) = tree.find_name(page, "GridHost").filter(|host| tree.is_effectively_visible(*host)) {
        tree.focus(host, FocusMethod::Tab, Modifiers::NONE);
    }
}

fn cell_of(tree: &Tree, id: ElementId) -> Option<Rc<GridCellViewModel>> {
    std::iter::once(id).chain(tree.visual_ancestors(id)).find_map(|id| model(tree, id))
}

/// Ctrl, ou ⌘ sur un Mac.
fn is_command(modifiers: Modifiers) -> bool {
    modifiers.contains(Modifiers::CONTROL) || (cfg!(target_os = "macos") && modifiers.contains(Modifiers::META))
}
