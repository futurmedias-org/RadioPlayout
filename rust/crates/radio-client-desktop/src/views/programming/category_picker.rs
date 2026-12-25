//! Selecteur de categorie en arbre, au clavier et au double clic. Partage par SÉQUENCES, HORLOGES et l'ajout du LOG.

use std::{cell::Cell, rc::Rc};

use radio_client_presentation::view_models::{CategoryTreePickerViewModel, CategoryTreeRow};
use radio_ui::{
    input::{Event, EventKind, FocusMethod, Key, Modifiers, Phase},
    model::ToValue,
    registry::types as t,
    tree::{ElementId, Tree},
    ui::Ui,
};

use crate::views::{bound, container_of, line, model, on_values, show_item};

pub(super) fn install(ui: &Ui) {
    ui.set_code("CategoryTreePicker", |tree, view| {
        let Some(list) = tree.find_name(view, "List") else { return };
        tree.add_handler(view, EventKind::KeyDown, Phase::Tunnel, false, move |tree, view, event| {
            key_down(tree, view, list, event)
        });
        tree.on(list, EventKind::DoubleTapped, move |tree, _, event| {
            // Le chevron deplie, il ne prend pas.
            if tree
                .closest(event.source, t::BUTTON)
                .is_some_and(|button| tree.contains(list, button))
            {
                return;
            }
            let Some((picker, row)) = picker_of(tree, view).zip(line::<CategoryTreeRow>(tree, event.source)) else {
                return;
            };
            if row.is_pickable.get() {
                picker.pick(&row);
            } else {
                picker.set_expanded(&row, !row.is_expanded.get());
            }
            event.handled = true;
        });
        bound::<CategoryTreePickerViewModel>(tree, view, move |tree, view, picker, keep| {
            let shown = Rc::downgrade(picker);
            let selected = move || shown.upgrade().and_then(|picker| picker.selected.get());
            on_values(tree, view, keep, selected, move |tree, view| {
                if let Some(row) = picker_of(tree, view).and_then(|picker| picker.selected.get()) {
                    show_item(tree, list, &row.to_value());
                }
            });
            // Ce qui avait le clavier a l'ouverture (bouton « Choisir… », case d'un bloc) le retrouve a la fermeture.
            let origin: Cell<Option<ElementId>> = Cell::default();
            let is_open = Rc::downgrade(picker);
            let is_open = move || is_open.upgrade().is_some_and(|picker| picker.is_open.get());
            on_values(tree, view, keep, is_open, move |tree, view| {
                if picker_of(tree, view).is_some_and(|picker| picker.is_open.get()) {
                    origin.set(tree.focused());
                    tree.post(move |tree| focus_search(tree, view));
                } else if let Some(origin) = origin.take() {
                    give_back(tree, view, origin);
                }
            });
        });
    });
}

fn picker_of(tree: &Tree, view: ElementId) -> Option<Rc<CategoryTreePickerViewModel>> {
    model(tree, view)
}

/// Le clavier parti ailleurs entre-temps y reste.
fn give_back(tree: &mut Tree, view: ElementId, origin: ElementId) {
    if tree.focused().is_some_and(|focused| !tree.contains(view, focused)) {
        return;
    }
    tree.post(move |tree| {
        if tree.get(origin).is_some() && tree.is_effectively_visible(origin) {
            tree.focus(origin, FocusMethod::Tab, Modifiers::NONE);
        }
    });
}

/// Donne le clavier a la recherche, texte choisi.
fn focus_search(tree: &mut Tree, view: ElementId) {
    let search = tree
        .find_name(view, "SearchBox")
        .filter(|search| tree.is_effectively_visible(*search));
    if let Some(search) = search {
        tree.focus(search, FocusMethod::Tab, Modifiers::NONE);
        tree.select_all(search);
    }
}

/// Donne le clavier a la ligne active de l'arbre, a defaut a la liste.
fn focus_active_row(tree: &mut Tree, picker: &CategoryTreePickerViewModel, list: ElementId) {
    let row = picker.selected.get().map(|row| row.to_value());
    if let Some(row) = &row {
        show_item(tree, list, row);
    }
    let target = row.and_then(|row| container_of(tree, list, &row)).unwrap_or(list);
    tree.focus(target, FocusMethod::Directional, Modifiers::NONE);
}

fn key_down(tree: &mut Tree, view: ElementId, list: ElementId, event: &mut Event) {
    let Some(picker) = picker_of(tree, view).filter(|_| event.modifiers.is_empty()) else {
        return;
    };
    let in_search = tree
        .find_name(view, "SearchBox")
        .is_some_and(|search| tree.closest(event.source, t::TEXT_BOX) == Some(search));
    let in_list = tree.closest(event.source, t::LIST_BOX) == Some(list);
    match event.key {
        Key::Down if in_search => {
            if picker.rows.is_empty() {
                return;
            }
            if picker.selected.get().is_none() {
                picker.move_selection(1);
            }
            focus_active_row(tree, &picker, list);
        }
        Key::Up if in_list => {
            let first = picker.rows.with(|rows| rows.first().cloned());
            let is_first = picker
                .selected
                .get()
                .zip(first)
                .is_some_and(|(row, first)| Rc::ptr_eq(&row, &first));
            if !is_first {
                return;
            }
            focus_search(tree, view);
        }
        Key::Right | Key::Left if in_list => {
            let has_moved = if event.key == Key::Right { picker.right() } else { picker.left() };
            if !has_moved {
                return;
            }
            focus_active_row(tree, &picker, list);
        }
        Key::Enter if in_search || in_list => {
            // La ligne qui a le clavier est la ligne active.
            if in_list && let Some(row) = line::<CategoryTreeRow>(tree, event.source) {
                picker.selected.set(Some(row));
            }
            picker.accept();
        }
        Key::Escape => {
            if picker.search.with(|search| !search.is_empty()) {
                picker.search.set("");
                focus_search(tree, view);
            } else if picker.is_open.get() {
                picker.close();
            } else {
                return;
            }
        }
        _ => return,
    }
    event.handled = true;
}
