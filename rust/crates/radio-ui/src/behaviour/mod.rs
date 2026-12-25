//! Ce que chaque controle fait des evenements qu'il recoit : portage des classes de `Avalonia.Controls`. Les evenements et leur trajet sont dans `input`.

mod button;
mod calendar;
mod date;
mod flyout;
mod list;
mod menu;
mod navigation;
mod number;
mod popup;
mod range;
mod scroll;
mod text;
mod title_bar;
mod words;

pub(crate) use date::from_value as date_of;
pub use title_bar::{WindowRequest, attach_title_bar};
pub(crate) use {calendar::date_pattern, number::number_text, text::method};

use std::collections::HashMap;

use crate::{
    data_grid::DataGrids,
    input::{Event, EventKind, Key, Phase, PointerButton},
    instruments::{self, Instruments},
    registry::types as t,
    tree::{ElementId, Tree},
    views::media_columns::MediaColumns,
};

/// Etat des controles qui n'est pas une propriete.
#[derive(Default)]
pub(crate) struct Behaviours {
    pub popups: popup::Popups,
    pub buttons: button::Buttons,
    pub flyouts: flyout::Flyouts,
    pub lists: list::Lists,
    pub ranges: range::Ranges,
    pub editors: text::Editors,
    pub numbers: number::Numbers,
    pub calendars: calendar::Calendars,
    pub grids: DataGrids,
    /// Vues qui n'ont pas encore ete mesurees et dont le code attend ce moment.
    pub unready: Vec<ElementId>,
    pub media_columns: HashMap<ElementId, MediaColumns>,
    pub instruments: Instruments,
    /// Ce que l'interface demande a la fenetre du systeme.
    pub window_requests: Vec<WindowRequest>,
}

impl Tree {
    /// Un element vient d'etre cree : ce que son type suit de lui-meme.
    pub(crate) fn created(&mut self, id: ElementId) {
        if self.is_a(id, t::POPUP) {
            self.behaviours.popups.add(id);
        } else if self.is_a(id, t::RADIO_BUTTON) {
            self.behaviours.buttons.add_radio(id);
        } else if self.is_a(id, t::LIST_BOX) || self.is_a(id, t::COMBO_BOX) {
            self.behaviours.lists.add(id);
        } else if self.is_a(id, t::TEXT_BOX) {
            self.add_editor(id);
        } else if self.is_a(id, t::NUMERIC_UP_DOWN) {
            self.add_number(id);
        } else if self.is_a(id, t::CALENDAR) || self.is_a(id, t::CALENDAR_DATE_PICKER) {
            self.add_calendar(id);
        } else if self.is_a(id, t::DATA_GRID) {
            self.behaviours.grids.add(id);
            self.follow_later(id);
        } else {
            instruments::created(self, id);
        }
    }

    /// Un element quitte l'arbre, avec ce qui s'etait ouvert pour lui.
    pub(crate) fn forget_behaviour(&mut self, id: ElementId) {
        self.behaviours.lists.forget(id);
        self.forget_flyouts(id);
        instruments::forget(self, id);
        self.forget_editor(id);
        self.forget_number(id);
        self.forget_calendar(id);
        self.behaviours.grids.forget(id);
        self.behaviours.media_columns.remove(&id);
        self.behaviours.unready.retain(|view| *view != id);
    }

    /// Accorde les controles a leurs proprietes, qu'un ViewModel a pu changer. Rend vrai s'il reste a refaire la mise en page.
    pub(crate) fn follow_state(&mut self) -> bool {
        let scrolled = self.follow_scrolling();
        let popups = self.follow_popups();
        let radios = self.follow_radios();
        let lists = self.follow_lists();
        let editors = self.follow_editors();
        scrolled || popups || radios || lists || editors
    }

    /// Un evenement que personne n'a pris arrive a un element.
    pub(crate) fn react(&mut self, id: ElementId, event: &mut Event) {
        if self.is_pressable(id) {
            self.press_item(id, event);
        }
        if event.phase == Phase::Tunnel {
            self.preview(id, event);
            return;
        }
        let is = |tree: &Self, kind| tree.is_a(id, kind);
        if event.kind == EventKind::PointerPressed && self.is_overlay(id) {
            self.dismiss(id, event);
        } else if is(self, t::BUTTON) {
            self.button_event(id, event);
            self.date_button_event(id, event);
            if is(self, t::CALENDAR_DAY_BUTTON) || is(self, t::CALENDAR_BUTTON) {
                self.calendar_button_event(id, event);
            }
        } else if is(self, t::MENU_ITEM) {
            self.menu_item_event(id, event);
        } else if is(self, t::MENU_BASE) {
            self.menu_event(id, event);
        } else if is(self, t::LIST_BOX_ITEM) {
            self.list_item_event(id, event);
        } else if is(self, t::THUMB) {
            self.thumb_event(id, event);
        } else if is(self, t::TRACK) {
            self.track_event(id, event);
        } else if is(self, t::SCROLL_CONTENT_PRESENTER) {
            self.scroll_presenter_event(id, event);
        } else if is(self, t::SCROLL_VIEWER) {
            self.scroll_viewer_event(id, event);
        } else if is(self, t::SCROLL_BAR) {
            self.scroll_bar_event(id, event);
        } else if is(self, t::SLIDER) {
            self.slider_event(id, event);
        } else if is(self, t::COMBO_BOX) {
            self.combo_event(id, event);
        } else if is(self, t::LIST_BOX) {
            self.list_event(id, event);
        } else if is(self, t::TAB_CONTROL) {
            self.tab_control_event(id, event);
        } else if is(self, t::TEXT_BOX) {
            self.text_box_event(id, event);
            self.number_field_pressed(id, event);
        } else if is(self, t::BUTTON_SPINNER) {
            self.spinner_event(id, event);
        } else if is(self, t::NUMERIC_UP_DOWN) {
            self.number_event(id, event);
        } else if is(self, t::CALENDAR_ITEM) {
            self.calendar_item_event(id, event);
        } else if is(self, t::CALENDAR) {
            self.calendar_event(id, event);
        } else if is(self, t::CALENDAR_DATE_PICKER) {
            self.date_event(id, event);
        } else if is(self, t::DATA_GRID_CELL) {
            self.grid_cell_event(id, event);
        } else if is(self, t::DATA_GRID_COLUMN_HEADER) {
            self.grid_header_event(id, event);
        } else if is(self, t::DATA_GRID) {
            self.data_grid_event(id, event);
        } else if is(self, t::SELECTABLE_TEXT_BLOCK) {
            self.selectable_text_event(id, event);
        } else if self.element(id).name.as_deref() == Some("PART_MovingKnobs") {
            self.knobs_event(id, event);
        } else {
            instruments::event(self, id, event);
        }
        if self.get(id).is_none() || event.handled {
            return;
        }
        if is(self, t::ITEMS_CONTROL) {
            self.items_event(id, event);
        }
        match event.kind {
            EventKind::ContextRequested => self.open_context(id, event),
            EventKind::KeyUp if event.key == Key::Apps => self.close_context(id, event),
            // `FlyoutPresenter.OnKeyDown`.
            EventKind::KeyDown if event.key == Key::Escape && is(self, t::FLYOUT_PRESENTER) => {
                if let Some(popup) = self.element(id).logical_parent {
                    self.close_popup(popup);
                    event.handled = true;
                }
            }
            // Chaque fenetre a sa tabulation, une fenetre surgie aussi.
            EventKind::KeyDown if self.is_window(id) => {
                self.process_access_key(id, event);
                if !event.handled && self.root() == Some(id) {
                    self.press_default(id, event);
                }
                if !event.handled {
                    self.navigate(event);
                }
            }
            _ => {}
        }
        if !event.handled && self.get(id).is_some() {
            self.request_context(id, event);
        }
    }

    /// L'evenement descend vers l'element vise.
    fn preview(&mut self, id: ElementId, event: &mut Event) {
        if self.is_a(id, t::SLIDER) || self.is_a(id, t::BUTTON) {
            self.slider_preview(id, event);
        }
        if event.kind == EventKind::PointerPressed && id == event.source {
            self.focus_pressed(event);
        }
    }

    /// Controles qu'un clic n'importe ou dans leur contenu montre enfonces.
    fn is_pressable(&self, id: ElementId) -> bool {
        [t::LIST_BOX_ITEM, t::TAB_ITEM, t::MENU_ITEM, t::SLIDER]
            .iter()
            .any(|kind| self.is_a(id, *kind))
    }

    /// `PressedMixin` : des que le clic descend vers son but, que celui-ci le prenne ou non.
    fn press_item(&mut self, id: ElementId, event: &Event) {
        match event.kind {
            EventKind::PointerPressed if event.phase == Phase::Tunnel && event.is_down(PointerButton::Left) => {
                self.set_class(id, ":pressed", true);
            }
            EventKind::PointerReleased if event.phase == Phase::Tunnel => self.set_class(id, ":pressed", false),
            EventKind::PointerCaptureLost => self.set_class(id, ":pressed", false),
            _ => {}
        }
    }
}
