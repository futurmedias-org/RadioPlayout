//! Ecran Cartoucheur : le depot sur une case, la fermeture du choix d'un son.
//!
//! Un depot qu'on va refuser reste accepte par le systeme : un curseur « interdit » ne dirait pas pourquoi, le bandeau du depot le dit.

use std::{cell::Cell, rc::Rc};

use radio_client_presentation::{
    abstractions::start,
    antenne::CartwallScreenViewModel,
    view_models::{CartCellViewModel, CartwallPaneViewModel},
};
use radio_ui::{
    input::{DragEffects, Event, EventKind},
    registry::{properties as p, types as t},
    tree::{ElementId, Tree},
    ui::Ui,
};

use super::dragged_media;
use crate::views::{MEDIA_ROWS, MOVE_ROWS, descendants, model};

pub(super) fn install(ui: &Ui) {
    ui.set_code("CartwallPaneView", |tree, view| {
        let over: Rc<Cell<Option<ElementId>>> = Rc::default();
        // Le premier survol d'un volet arrive en `DragEnter` : l'ecran vient de s'ouvrir sous la souris, par le rail.
        for kind in [EventKind::DragEnter, EventKind::DragOver] {
            let over = over.clone();
            tree.on(view, kind, move |tree, view, event| {
                if !is_for_us(event) {
                    return;
                }
                let cell = cell_at(tree, view, event);
                mark(tree, &over, cell);
                event.effects = if cell.is_some() { DragEffects::COPY } else { DragEffects::NONE };
                event.handled = true;
            });
        }
        let left = over.clone();
        tree.on(view, EventKind::DragLeave, move |tree, _, _| mark(tree, &left, None));
        tree.on(view, EventKind::Drop, move |tree, view, event| {
            let button = cell_at(tree, view, event);
            mark(tree, &over, None);
            let cell = button.and_then(|button| model::<CartCellViewModel>(tree, button));
            let Some((cell, pane)) = cell.zip(model::<CartwallPaneViewModel>(tree, view)).filter(|_| is_for_us(event)) else {
                return;
            };
            event.handled = true;
            let Some(wall) = pane.owner() else { return };
            if let Some(media) = dragged_media(event) {
                start(async move { wall.drop_media(&cell, &media).await });
            } else if event.drag.as_ref().is_some_and(|drag| drag.contains(MOVE_ROWS)) {
                wall.refuse(
                    "Fichier manquant ou fiche hors diffusion : cet élément ne peut pas aller sur un cart.",
                    None,
                );
            } else {
                let detail = "Ajoutez d'abord ce fichier à la Médiathèque, puis glissez-le sur la case.";
                wall.refuse("Un cart joue un élément de la médiathèque.", Some(detail));
            }
        });
    });
    ui.set_handler("CartwallScreenView.OnScrimPressed", |tree, id, _| {
        if let Some(screen) = model::<CartwallScreenViewModel>(tree, id) {
            screen.cartwall.close_picker();
        }
    });
}

fn is_for_us(event: &Event) -> bool {
    let known = |drag: &Rc<radio_ui::input::DragData>| drag.contains(MEDIA_ROWS) || drag.contains(MOVE_ROWS) || !drag.files().is_empty();
    event.drag.as_ref().is_some_and(known)
}

/// La case sous la souris, marge comprise : un depot entre deux cases ne se perd pas.
fn cell_at(tree: &Tree, view: ElementId, event: &Event) -> Option<ElementId> {
    descendants(tree, view)
        .filter(|id| tree.is_a(*id, t::BUTTON) && tree.has_class(*id, "cart"))
        .find(|button| {
            let (at, size, margin) = (
                event.position_in(tree, *button),
                tree.bounds(*button).size(),
                tree.thickness(*button, p::MARGIN),
            );
            (-margin.left..=size.width + margin.right).contains(&at.x) && (-margin.top..=size.height + margin.bottom).contains(&at.y)
        })
}

fn mark(tree: &mut Tree, over: &Cell<Option<ElementId>>, cell: Option<ElementId>) {
    let before = over.replace(cell);
    if before == cell {
        return;
    }
    if let Some(before) = before.filter(|before| tree.get(*before).is_some()) {
        tree.set_class(before, "dropover", false);
    }
    if let Some(cell) = cell {
        tree.set_class(cell, "dropover", true);
    }
}
