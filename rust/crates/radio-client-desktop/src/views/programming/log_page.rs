//! LOG : la ligne et l'heure choisies restent a l'ecran, une ligne ou un ecran pub se glisse dans son heure, Ctrl+clic et Maj+clic choisissent plusieurs
//! lignes.

use std::{cell::RefCell, rc::Rc};

use radio_client_presentation::{
    abstractions::start,
    programming::{LogPageViewModel, LogRow},
    view_models::{Entry, Hour, LogConflictViewModel, LogEditorViewModel, MediaRowViewModel},
};
use radio_ui::{
    input::{Event, EventKind, FocusMethod, Modifiers, Phase, PointerButton},
    model::{FromValue, ToValue},
    registry::{properties as p, types as t},
    tree::{ElementId, Source, Tree},
    ui::Ui,
    value::{GridDefinition, GridUnit, Value},
};

use super::{log_drop, log_picker, media_drag};
use crate::views::{
    bound, container_of, data, focus_field, focus_list, line, model, on_event, on_values,
    shell::list_row_drag::{ListRowDrag, RowRules},
    show_item, update_layout,
};

pub(super) fn install(ui: &Ui) {
    ui.set_code("LogPage", |tree, view| {
        let Some(days) = tree.find_name(view, "DayList") else { return };
        tree.on(days, EventKind::DoubleTapped, move |tree, days, event| {
            fold(tree, view, days, event)
        });
        tree.add_handler(days, EventKind::PointerPressed, Phase::Tunnel, true, move |tree, _, event| {
            // Clic droit : la ligne sous la souris devient la ligne choisie avant le menu.
            let page = page_of(tree, view).filter(|_| event.is_down(PointerButton::Right));
            if let Some((page, row)) = page.zip(row_at(tree, event.source)) {
                page.selected_row.set(Some(row));
            }
        });
        tree.add_handler(days, EventKind::PointerPressed, Phase::Tunnel, false, move |tree, days, event| {
            choose(tree, view, days, event)
        });
        ListRowDrag::attach(tree, days, Lines { view });
        log_drop::attach(tree, view, days);
        media_pane(tree, view);
        tree.on_layout(view, fit_side);
        // Heure deja amenee en haut de la liste.
        let shown: Rc<RefCell<Option<Hour>>> = Rc::default();
        bound::<LogPageViewModel>(tree, view, move |tree, view, page, keep| {
            shown.take();
            let on_rows = shown.clone();
            on_event(tree, view, keep, &page.rows_rebuilt, move |tree, view, ()| {
                reveal(tree, view, &on_rows)
            });
            let (log, on_choice) = (page.log.clone(), shown.clone());
            let choice = move || (log.selected_hour.get(), log.selected_entry.get());
            on_values(tree, view, keep, choice, move |tree, view| reveal(tree, view, &on_choice));
            on_event(tree, view, keep, &page.focus_media_search_requested, |tree, view, ()| {
                tree.post(move |tree| focus_field(tree, view, "MediaSearch"));
            });
            on_event(tree, view, keep, &page.focus_picker_search_requested, |tree, view, ()| {
                if let Some(picker) = tree.find_name(view, "AddPickerView") {
                    log_picker::focus_search(tree, picker);
                }
            });
            on_event(tree, view, keep, &page.focus_day_list_requested, |tree, view, ()| {
                focus_list(tree, view, "DayList")
            });
            // L'aide des conflits s'ouvre sur l'entree visee.
            let help = Rc::downgrade(page);
            let focused = move || help.upgrade().and_then(|page| page.focused_help.get());
            on_values(tree, view, keep, focused, |tree, view| {
                tree.post(move |tree| {
                    let help = page_of(tree, view).and_then(|page| page.focused_help.get());
                    let list = tree.find_name(view, "HelpList");
                    let entry = list.zip(help).and_then(|(list, help)| container_of(tree, list, &help.to_value()));
                    if let Some(entry) = entry {
                        tree.bring_into_view(entry, None);
                    }
                });
            });
            let shown = shown.clone();
            tree.post(move |tree| reveal(tree, view, &shown));
        });
    });
    ui.set_handler("LogPage.OnConflictPressed", |tree, id, event| {
        if tree.closest(event.source, t::BUTTON).is_some() {
            return;
        }
        let page = tree.visual_ancestors(id).find_map(|id| model::<LogPageViewModel>(tree, id));
        if let Some((page, conflict)) = page.zip(model::<LogConflictViewModel>(tree, id)) {
            page.go_to_conflict_command.execute(&conflict.to_value());
        }
    });
    ui.set_handler("LogPage.OnHelpScrimPressed", |tree, id, _| {
        if let Some(page) = model::<LogPageViewModel>(tree, id) {
            page.close_conflict_help_command.execute(&Value::Null);
        }
    });
}

pub(super) fn page_of(tree: &Tree, view: ElementId) -> Option<Rc<LogPageViewModel>> {
    model(tree, view)
}

pub(super) fn row_at(tree: &Tree, id: ElementId) -> Option<LogRow> {
    LogRow::from_value(&tree.value(tree.closest(id, t::LIST_BOX_ITEM)?, p::DATA_CONTEXT))
}

/// Un double clic sur un en-tete d'heure le plie ou le deplie.
fn fold(tree: &mut Tree, view: ElementId, days: ElementId, event: &mut Event) {
    let is_button = tree
        .closest(event.source, t::BUTTON)
        .is_some_and(|button| tree.contains(days, button));
    let Some(page) = page_of(tree, view).filter(|_| !is_button) else {
        return;
    };
    if let Some(row) = row_at(tree, event.source).filter(|row| row.as_hour().is_some()) {
        page.toggle_hour_command.execute(&row.to_value());
        event.handled = true;
    }
}

/// Ctrl+clic ajoute ou enleve une ligne, Maj+clic etend depuis l'ancre ; un clic simple revient a une seule ligne.
fn choose(tree: &mut Tree, view: ElementId, days: ElementId, event: &mut Event) {
    let Some(page) = page_of(tree, view).filter(|_| event.is_down(PointerButton::Left)) else {
        return;
    };
    let row = row_at(tree, event.source);
    let Some(entry) = row.as_ref().and_then(|row| row.as_line()).map(|line| &line.entry) else {
        return;
    };
    let toggles = event.modifiers.contains(Modifiers::CONTROL) || (cfg!(target_os = "macos") && event.modifiers.contains(Modifiers::META));
    if event.modifiers.contains(Modifiers::SHIFT) {
        page.log.extend_to(entry);
    } else if toggles {
        page.log.toggle_mark(entry);
    } else {
        page.log.plain_click(entry);
        return;
    }
    tree.focus(days, FocusMethod::Pointer, Modifiers::NONE);
    event.handled = true;
}

/// Volet Médiathèque et fenetre d'ajout : ce qui y est choisi, et si le clavier y est.
fn media_pane(tree: &mut Tree, view: ElementId) {
    type Mark = fn(&LogPageViewModel, bool);
    let zones: [(&str, Mark); 2] = [
        ("MediaPane", |page, is_inside| page.focus_in_media.set(is_inside)),
        ("AddPickerView", |page, is_inside| page.focus_in_picker.set(is_inside)),
    ];
    for (name, mark) in zones {
        let Some(zone) = tree.find_name(view, name) else { continue };
        for (kind, is_inside) in [(EventKind::GotFocus, true), (EventKind::LostFocus, false)] {
            tree.on(zone, kind, move |tree, _, _| {
                if let Some(page) = page_of(tree, view) {
                    mark(&page, is_inside);
                }
            });
        }
    }
    let Some(list) = tree.find_name(view, "MediaList") else { return };
    let media = move |tree: &Tree| page_of(tree, view)?.media.clone();
    tree.on(list, EventKind::SelectionChanged, move |tree, list, _| {
        if let Some(media) = media(tree) {
            let rows: Vec<_> = tree.selected_items(list).iter().filter_map(data).collect();
            media.set_selected_rows(&rows);
        }
    });
    // Un double clic ouvre la fiche ; Entrée insere.
    tree.on(list, EventKind::DoubleTapped, move |tree, _, event| {
        if let Some((media, row)) = media(tree).zip(line::<MediaRowViewModel>(tree, event.source)) {
            media.open_row_detail_command.execute(&row.to_value());
            event.handled = true;
        }
    });
    media_drag::attach(tree, list, move |tree, item| {
        let Some((media, pressed)) = media(tree).zip(data::<MediaRowViewModel>(item)) else {
            return Vec::new();
        };
        let selected = media.selected_rows();
        let is_one_of_many = selected.len() > 1 && selected.iter().any(|row| Rc::ptr_eq(row, &pressed));
        let rows = if is_one_of_many { selected } else { vec![pressed] };
        let playable = rows.iter().filter(|row| !row.is_missing() && !row.is_disabled());
        playable.map(|row| row.id()).collect()
    });
}

/// Le volet de droite s'elargit quand la fenetre d'ajout l'occupe.
fn fit_side(tree: &mut Tree, view: ElementId) {
    let Some(body) = tree.find_name(view, "Body") else { return };
    let is_wide = page_of(tree, view).is_some_and(|page| page.is_add_picker_open());
    let width = match (is_wide, tree.has_class(view, "compact")) {
        (true, true) => 340.0,
        (true, false) => 420.0,
        (false, true) => 280.0,
        (false, false) => 340.0,
    };
    let Value::GridDefinitions(columns) = tree.value(body, p::COLUMN_DEFINITIONS) else {
        return;
    };
    let is_known = columns
        .get(2)
        .is_none_or(|column| column.length.unit == GridUnit::Pixel && column.length.value == width);
    if is_known || tree.bounds(view).width <= 0.0 {
        return;
    }
    let mut columns: Vec<GridDefinition> = columns.to_vec();
    (columns[2].length.value, columns[2].length.unit) = (width, GridUnit::Pixel);
    tree.set_value(body, p::COLUMN_DEFINITIONS, Source::Value(Value::GridDefinitions(columns.into())));
}

/// Une autre heure est choisie : son bloc vient en haut de la liste. Dans la meme heure, la ligne choisie reste a l'ecran. L'heure du rail aussi.
fn reveal(tree: &mut Tree, view: ElementId, shown: &RefCell<Option<Hour>>) {
    let (Some(page), Some(days)) = (page_of(tree, view), tree.find_name(view, "DayList")) else {
        return;
    };
    // La liste prend d'abord sa place : elle ne defile pas avant.
    update_layout(tree);
    let hour = page.log.selected_hour.get();
    let rows = page.rows.to_vec();
    let is_shown = *shown.borrow() == hour;
    let header = hour.as_ref().filter(|_| !is_shown).and_then(|hour| {
        rows.iter()
            .position(|row| row.as_hour().is_some_and(|header| Rc::ptr_eq(&header.hour, hour)))
    });
    let selected = page.selected_row.get().map(|row| row.to_value());
    if let Some(start) = header {
        shown.replace(hour.clone());
        let next = rows[start + 1..].iter().position(|row| row.as_hour().is_some());
        let end = next.map_or(rows.len() - 1, |next| start + 1 + next);
        // Descendre a la fin du bloc puis remonter a son en-tete : il se pose en haut.
        tree.scroll_to_item(days, end);
        update_layout(tree);
        tree.scroll_to_item(days, start);
        update_layout(tree);
    }
    if let Some(selected) = selected {
        show_item(tree, days, &selected);
    }
    if let Some((rail, hour)) = tree.find_name(view, "HourRail").zip(hour) {
        show_item(tree, rail, &hour.to_value());
    }
}

/// Une ligne se glisse dans son heure ; un ecran pub, par son en-tete ou l'une de ses lignes, part en entier et compte pour un seul bloc.
struct Lines {
    view: ElementId,
}

impl Lines {
    fn log(&self, tree: &Tree) -> Option<Rc<LogEditorViewModel>> {
        Some(page_of(tree, self.view)?.log.clone())
    }

    fn position(&self, tree: &Tree, item: &Value, target: &Value, after: bool) -> Option<i32> {
        let ((entry, header), (target, target_header)) = (unit(item)?, unit(target)?);
        self.log(tree)?
            .drop_position_for(Some(&entry), header, Some(&target), target_header, after)
    }
}

/// Ce qu'une rangee designe : une ligne, ou un ecran par son en-tete (vrai).
fn unit(row: &Value) -> Option<(Entry, bool)> {
    LogRow::from_value(row)?.unit().map(|(entry, header)| (entry.clone(), header))
}

impl RowRules for Lines {
    fn can_drag(&self, tree: &Tree, item: &Value) -> bool {
        self.log(tree)
            .zip(unit(item))
            .is_some_and(|(log, (entry, header))| log.can_drag_row(Some(&entry), header))
    }

    fn can_drop(&self, tree: &Tree, item: &Value, target: &Value, after: bool) -> bool {
        self.position(tree, item, target, after).is_some()
    }

    fn dropped(&self, tree: &mut Tree, item: &Value, target: &Value, after: bool) {
        let place = self.position(tree, item, target, after);
        if let Some(((log, (entry, header)), position)) = self.log(tree).zip(unit(item)).zip(place) {
            start(async move { log.drop_row(&entry, header, position).await });
        }
    }

    fn drag_refusal(&self, tree: &Tree, item: &Value) -> Option<String> {
        let (entry, header) = unit(item)?;
        self.log(tree)?.drag_refusal(Some(&entry), header)
    }

    fn drop_refusal(&self, tree: &Tree, item: &Value, target: &Value, _after: bool) -> Option<String> {
        let ((entry, header), (target, _)) = (unit(item)?, unit(target)?);
        self.log(tree)?.drop_refusal(Some(&entry), header, Some(&target))
    }

    fn refused(&self, tree: &mut Tree, why: &str) {
        if let Some(log) = self.log(tree) {
            log.show_refusal(why);
        }
    }

    /// Avant un ecran, son en-tete ; apres lui, sa derniere ligne ; ailleurs, la rangee visee.
    fn mark_at(&self, tree: &Tree, _item: &Value, target: &Value, after: bool) -> Option<(Value, bool)> {
        let (target, target_header) = unit(target)?;
        let (edge, is_after) = LogEditorViewModel::drop_edge(&target, target_header, after)?;
        let rows = page_of(tree, self.view)?.rows.to_vec();
        let head = rows
            .iter()
            .find(|row| !is_after && row.as_screen().is_some_and(|screen| Rc::ptr_eq(&screen.first, &edge)));
        if let Some(head) = head {
            return Some((head.to_value(), false));
        }
        let line = rows
            .iter()
            .find(|row| row.as_line().is_some_and(|line| Rc::ptr_eq(&line.entry, &edge)))?;
        Some((line.to_value(), is_after))
    }
}
