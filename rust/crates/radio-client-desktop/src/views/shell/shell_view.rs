//! La coquille : barre de titre, palette, rail.

use std::{
    cell::RefCell,
    time::{Duration, Instant},
};

use radio_client_presentation::shell::{NavigationItem, PaletteCommand, ShellViewModel};
use radio_ui::{
    attach_title_bar,
    input::{DragEffects, EventKind, FocusMethod},
    registry::{properties as p, types as t},
    tree::{ElementId, Tree},
    ui::Ui,
};

use super::station_strip::{StationStripDrag, StripFit};
use crate::views::{MEDIA_ROWS, focus_later, model, show_item};

/// Survol d'une entree du rail pendant un glisser de lignes : l'ecran s'ouvre apres ce delai.
const SPRING_DELAY: Duration = Duration::from_millis(600);

pub(super) fn install(ui: &Ui) {
    ui.set_code("ShellView", opened);
    // Apres la commande du bouton : fermer tout de suite detacherait la ligne de ses donnees.
    ui.set_handler("ShellView.OnOverflowStationClick", |tree, id, _| {
        let more = tree.find_name(id, "StationMore").or_else(|| owner_of(tree, id, "StationMore"));
        tree.post(move |tree| {
            if let Some(more) = more {
                tree.close_flyout(more);
            }
        });
    });
    ui.set_handler("ShellView.OnOnAirStripPressed", |tree, id, _| {
        if let Some(shell) = model::<ShellViewModel>(tree, id) {
            shell.navigate("antenne");
        }
    });
    // Rien a proposer sur les entrees qui ne se detachent pas.
    ui.set_handler("ShellView.OnRailMenuOpening", |tree, id, event| {
        event.handled |= model::<NavigationItem>(tree, id).is_some_and(|item| !item.can_detach());
    });
    ui.set_handler("ShellView.OnScrimPressed", |tree, id, _| {
        if let Some(shell) = model::<ShellViewModel>(tree, id) {
            shell.palette.close();
        }
    });
    ui.set_handler("ShellView.OnPaletteItemTapped", |tree, id, _| {
        let shell = tree
            .logical_ancestors(id)
            .chain(tree.visual_ancestors(id))
            .find_map(|id| model::<ShellViewModel>(tree, id));
        if let Some((shell, command)) = shell.zip(model::<PaletteCommand>(tree, id)) {
            shell.palette.execute(Some(command));
        }
    });
}

/// Element nomme de la vue qui a ouvert une fenetre surgie.
fn owner_of(tree: &Tree, id: ElementId, name: &str) -> Option<ElementId> {
    tree.logical_ancestors(id).find_map(|id| tree.find_name(id, name))
}

fn opened(tree: &mut Tree, view: ElementId) {
    if let Some(bar) = tree.find_name(view, "TitleBar") {
        attach_title_bar(tree, bar);
    }
    if let Some(strip) = tree.find_name(view, "StationChips") {
        StationStripDrag::attach(tree, view, strip);
    }
    if let Some(fit) = StripFit::new(tree, view) {
        tree.on_layout(view, move |tree, _| fit.fit(tree));
    }
    if let Some(palette) = tree.find_name(view, "PaletteLayer") {
        tree.on_change(palette, p::IS_VISIBLE, move |tree, palette| {
            if tree.bool(palette, p::IS_VISIBLE) {
                // Ouverte au clavier depuis une fenetre detachee : la palette est ici, le clavier y vient.
                tree.activate_window();
                focus_later(tree, view, "PaletteSearch", FocusMethod::Unspecified);
            }
        });
    }
    if let Some(list) = tree.find_name(view, "PaletteList") {
        tree.on_change(list, p::SELECTED_ITEM, |tree, list| {
            let selected = tree.value(list, p::SELECTED_ITEM);
            show_item(tree, list, &selected);
        });
    }
    let spring: RefCell<Option<(String, Instant)>> = RefCell::default();
    tree.on(view, EventKind::DragOver, move |tree, view, event| {
        let Some(shell) = model::<ShellViewModel>(tree, view) else { return };
        if !event.drag.as_ref().is_some_and(|drag| drag.contains(MEDIA_ROWS)) {
            return;
        }
        let button = tree.closest(event.source, t::BUTTON).map(|button| tree.value(button, p::TAG));
        let key = button
            .as_ref()
            .and_then(|tag| tag.as_text())
            .filter(|key| ["antenne", "cartoucheur"].contains(key));
        let Some(key) = key else {
            spring.take();
            return;
        };
        event.effects = DragEffects::NONE;
        let since = spring.borrow().as_ref().filter(|(over, _)| over == key).map(|(_, since)| *since);
        match since {
            None => _ = spring.replace(Some((key.to_owned(), Instant::now()))),
            Some(since) if since.elapsed() >= SPRING_DELAY => {
                shell.navigate(key);
                spring.take();
            }
            Some(_) => {}
        }
    });
}
