//! Fiche complete d'un titre : l'onglet choisi, le champ « + Ajouter une catégorie », et l'arbre a cocher qui garde le clavier quand il se reconstruit.

use std::{cell::Cell, rc::Rc};

use radio_client_presentation::{
    abstractions::Keep,
    library::MediaLibraryScreenViewModel,
    view_models::{MediaDetailSection, MediaDetailViewModel, media_detail_view_model::SecondaryCategoryCheck},
};
use radio_ui::{
    input::{EventKind, FocusMethod, Modifiers, Phase},
    model::FromValue,
    registry::{properties as p, types as t},
    tree::{ElementId, Tree},
    ui::Ui,
};

use crate::views::{bound, descendants, model, on_values};

/// Derniere case de l'arbre qui a eu le clavier.
#[derive(Default)]
struct LastCheck {
    had_focus: Cell<bool>,
    id: Cell<i32>,
    index: Cell<usize>,
}

pub(super) fn install(ui: &Ui) {
    ui.set_code("MediaSheetView", |tree, view| {
        let last = Rc::new(LastCheck::default());
        follow_field(tree, view);
        follow_checks(tree, view, &last);
        let of_sheet = Rc::new(Keep::default());
        bound::<MediaLibraryScreenViewModel>(tree, view, move |tree, view, screen, keep| {
            let shown = Rc::downgrade(screen);
            let sheet = move || shown.upgrade().and_then(|screen| screen.sheet.get());
            let (last, of_sheet) = (last.clone(), of_sheet.clone());
            show_sheet(tree, view, &of_sheet, &last);
            on_values(tree, view, keep, sheet, move |tree, view| show_sheet(tree, view, &of_sheet, &last));
        });
    });
}

fn sheet_of(tree: &Tree, view: ElementId) -> Option<Rc<MediaDetailViewModel>> {
    model::<MediaLibraryScreenViewModel>(tree, view)?.sheet.get()
}

/// La liste des propositions s'ouvre quand le champ a le clavier ; un clic sur une proposition ne la ferme pas avant d'etre recu.
fn follow_field(tree: &mut Tree, view: ElementId) {
    let (Some(field), Some(panel)) = (tree.find_name(view, "SecondaryAddBox"), tree.find_name(view, "SuggestionPanel")) else {
        return;
    };
    tree.on(field, EventKind::GotFocus, move |tree, _, _| {
        if let Some(sheet) = sheet_of(tree, view) {
            sheet.is_secondary_field_focused.set(true);
        }
    });
    tree.on(field, EventKind::LostFocus, move |tree, _, _| {
        tree.post(move |tree| {
            let is_used = tree.focused() == Some(field) || tree.is_pointer_over(panel);
            if let Some(sheet) = sheet_of(tree, view).filter(|_| !is_used) {
                sheet.is_secondary_field_focused.set(false);
            }
        });
    });
    tree.add_handler(panel, EventKind::Click, Phase::Bubble, true, move |tree, _, _| {
        tree.post(move |tree| _ = tree.focus(field, FocusMethod::Unspecified, Modifiers::NONE));
    });
}

fn follow_checks(tree: &mut Tree, view: ElementId, last: &Rc<LastCheck>) {
    let Some(list) = tree.find_name(view, "CategoryCheckList") else {
        return;
    };
    let last = last.clone();
    tree.add_handler(view, EventKind::GotFocus, Phase::Bubble, true, move |tree, view, event| {
        last.had_focus.set(tree.contains(list, event.source));
        if !last.had_focus.get() || !tree.is_a(event.source, t::TOGGLE_BUTTON) {
            return;
        }
        if let Some((check, sheet)) = model::<SecondaryCategoryCheck>(tree, event.source).zip(sheet_of(tree, view)) {
            last.id.set(check.id());
            last.index.set(place_of(&sheet, &check).unwrap_or_default());
        }
    });
}

fn place_of(sheet: &MediaDetailViewModel, check: &Rc<SecondaryCategoryCheck>) -> Option<usize> {
    sheet.category_checks.to_vec().iter().position(|other| Rc::ptr_eq(other, check))
}

/// Une autre fiche s'ouvre, ou celle-ci se ferme.
fn show_sheet(tree: &mut Tree, view: ElementId, keep: &Rc<Keep>, last: &Rc<LastCheck>) {
    keep.clear();
    last.had_focus.set(false);
    let Some(sheet) = sheet_of(tree, view) else { return };
    let is_focused = tree
        .find_name(view, "SecondaryAddBox")
        .is_some_and(|field| tree.focused() == Some(field));
    sheet.is_secondary_field_focused.set(is_focused);
    let shown = Rc::downgrade(&sheet);
    let section = move || shown.upgrade().map(|sheet| sheet.selected_section.get());
    on_values(tree, view, keep, section, mark_section);
    let shown = Rc::downgrade(&sheet);
    let checks = move || shown.upgrade().map(|sheet| sheet.category_checks.to_vec());
    let last = last.clone();
    on_values(tree, view, keep, checks, move |tree, view| {
        if last.had_focus.get() {
            restore_focus(tree, view, &last);
        }
    });
    tree.post(move |tree| {
        mark_section(tree, view);
        if sheet_of(tree, view).is_some_and(|sheet| sheet.can_edit())
            && let Some(title) = tree.find_name(view, "TitleBox")
        {
            tree.focus(title, FocusMethod::Unspecified, Modifiers::NONE);
        }
    });
}

/// L'arbre s'est reconstruit sous le clavier : il revient sur la case de la meme categorie, sinon sur la plus proche de l'ancienne place.
fn restore_focus(tree: &mut Tree, view: ElementId, last: &LastCheck) {
    let (Some(list), Some(sheet)) = (tree.find_name(view, "CategoryCheckList"), sheet_of(tree, view)) else {
        return;
    };
    if tree
        .focused()
        .is_some_and(|focused| Some(focused) != tree.root() && !tree.contains(list, focused))
    {
        return;
    }
    let boxes = descendants(tree, list)
        .filter(|id| tree.is_a(*id, t::TOGGLE_BUTTON) && tree.is_effectively_visible(*id))
        .filter_map(|id| Some((id, model::<SecondaryCategoryCheck>(tree, id)?)));
    let distance = |check: &Rc<SecondaryCategoryCheck>| match place_of(&sheet, check) {
        Some(_) if check.id() == last.id.get() => (0, 0),
        Some(place) => (1, place.abs_diff(last.index.get())),
        None => (2, 0),
    };
    let target = boxes.min_by_key(|(_, check)| distance(check)).map(|(id, _)| id);
    if let Some(target) = target.filter(|target| tree.focused() != Some(*target)) {
        tree.focus(target, FocusMethod::Tab, Modifiers::NONE);
    }
}

fn mark_section(tree: &mut Tree, view: ElementId) {
    let Some(sheet) = sheet_of(tree, view) else { return };
    let buttons: Vec<ElementId> = descendants(tree, view).filter(|id| tree.is_a(*id, t::BUTTON)).collect();
    for button in buttons {
        if let Some(section) = MediaDetailSection::from_value(&tree.value(button, p::TAG)) {
            tree.set_class(button, "selected", section == sheet.selected_section.get());
        }
    }
}
