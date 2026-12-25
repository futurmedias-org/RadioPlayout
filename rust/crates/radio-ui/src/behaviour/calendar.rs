//! Calendrier et champ de date : portage de `Calendar`, `CalendarItem` et `CalendarDatePicker`, pour le choix d'un seul jour.

use std::{collections::HashMap, rc::Rc};

use chrono::{Datelike, Days, NaiveDate};

use super::date::{self, SHORT_MONTHS, SHORTEST_DAYS, first_of_month, months_between, to_value};
use crate::{
    input::{Event, EventKind, FocusMethod, Key, Modifiers, PointerButton},
    loader,
    reactive::Role,
    registry::{properties as p, types as t},
    tree::{ElementId, Source, Tree},
    value::Value,
};

/// Ce que montre un calendrier (`CalendarMode`).
const MONTH: i32 = 0;
const YEAR: i32 = 1;
const DECADE: i32 = 2;

/// Colonnes et semaines d'un mois, colonnes d'une annee.
const DAYS_PER_WEEK: usize = 7;
const DAYS_SHOWN: usize = 42;
const MONTHS_PER_ROW: i32 = 4;

#[derive(Default)]
pub(crate) struct Calendars {
    calendars: HashMap<ElementId, Calendar>,
    pickers: HashMap<ElementId, Picker>,
}

#[derive(Default, Clone)]
struct Calendar {
    /// Jour choisi, et dernier jour ou se trouvait le clavier.
    selected: Option<NaiveDate>,
    last: Option<NaiveDate>,
    /// Date affichee, telle que la propriete la donne.
    display: Option<NaiveDate>,
    /// Mois et annee du choix en cours dans les vues d'une annee et d'une decennie.
    month: NaiveDate,
    year: NaiveDate,
    mode: i32,
    first_day: i32,
    highlights_today: bool,
    has_focus: bool,
    /// Le jour choisi vient d'un clic : le champ de date ne change pas de mois pour lui.
    keeps_display: bool,
    /// Titres, jours et mois construits dans le gabarit.
    titles: Vec<ElementId>,
    days: Vec<(ElementId, NaiveDate)>,
    months: Vec<(ElementId, NaiveDate)>,
    focused_day: Option<ElementId>,
    focused_month: Option<ElementId>,
}

#[derive(Default, Clone)]
struct Picker {
    is_started: bool,
    selected: Option<NaiveDate>,
    /// Propriete `Text`, que ce qui est tape vide, et texte du champ au dernier passage.
    text: Rc<str>,
    field: Rc<str>,
    is_open: bool,
    /// Jour choisi a l'ouverture, qu'Echap rend.
    on_open: Option<NaiveDate>,
}

fn decade(date: NaiveDate) -> i32 {
    date.year() - date.year() % 10
}

fn start_of_year(year: i32) -> Option<NaiveDate> {
    NaiveDate::from_ymd_opt(year, 1, 1).filter(|_| (1..=9999).contains(&year))
}

impl Tree {
    /// Jour courant : celui du poste, ou celui que l'application donne (`DateTime.Today`).
    fn today(&self) -> NaiveDate {
        self.ui().today()
    }

    pub(super) fn add_calendar(&mut self, id: ElementId) {
        let today = self.today();
        if self.is_a(id, t::CALENDAR) {
            let calendar = Calendar {
                month: today,
                year: today,
                highlights_today: true,
                ..Calendar::default()
            };
            self.behaviours.calendars.calendars.insert(id, calendar);
            self.set_current(id, p::CALENDAR_DISPLAY_DATE, to_value(Some(today)));
        } else {
            self.behaviours.calendars.pickers.insert(id, Picker::default());
            // Lundi, le premier jour de la semaine francaise.
            self.set_current(id, p::DATE_FIRST_DAY, Value::Enum(1));
            self.set_current(id, p::DATE_DISPLAY_DATE, to_value(Some(today)));
        }
        self.follow_later(id);
    }

    pub(super) fn forget_calendar(&mut self, id: ElementId) {
        self.behaviours.calendars.calendars.remove(&id);
        self.behaviours.calendars.pickers.remove(&id);
    }

    fn calendar(&mut self, id: ElementId) -> &mut Calendar {
        self.behaviours.calendars.calendars.entry(id).or_default()
    }

    fn picker(&mut self, id: ElementId) -> &mut Picker {
        self.behaviours.calendars.pickers.entry(id).or_default()
    }

    /// Champ de date dont le gabarit contient ce calendrier.
    fn picker_of(&self, calendar: ElementId) -> Option<ElementId> {
        self.element(calendar)
            .templated_parent
            .filter(|id| self.is_a(*id, t::CALENDAR_DATE_PICKER))
    }

    fn calendar_of(&self, item: ElementId) -> Option<ElementId> {
        self.element(item).templated_parent.filter(|id| self.is_a(*id, t::CALENDAR))
    }

    fn calendar_item(&self, calendar: ElementId) -> Option<ElementId> {
        self.template_part(calendar, "PART_CalendarItem")
    }

    /// Un gabarit vient d'etre construit : `CalendarItem.PopulateGrids` y met les jours et les mois.
    pub(crate) fn calendar_template_changed(&mut self, id: ElementId) {
        if self.is_a(id, t::CALENDAR_DATE_PICKER) {
            self.picker(id).is_started = false;
            self.invalidate(id, Role::Watch);
            return;
        }
        let Some(calendar) = self.calendar_of(id) else { return };
        for name in ["PART_HeaderButton", "PART_PreviousButton", "PART_NextButton"] {
            if let Some(button) = self.template_part(id, name) {
                self.set_value(button, p::FOCUSABLE, Source::Value(Value::Bool(false)));
            }
        }
        let place = |tree: &mut Self, view: ElementId, child: ElementId, row: usize, column: usize| {
            tree.set_value(child, p::GRID_ROW, Source::Value(Value::Int(row as i64)));
            tree.set_value(child, p::GRID_COLUMN, Source::Value(Value::Int(column as i64)));
            tree.add_child(view, child);
        };
        let today = self.today();
        let (mut titles, mut days, mut months) = (Vec::new(), Vec::new(), Vec::new());
        if let Some(view) = self.template_part(id, "PART_MonthView") {
            if let Value::Template(template) = self.value(id, p::DAY_TITLE_TEMPLATE) {
                for column in 0..DAYS_PER_WEEK {
                    match loader::build_template(self, &template, None) {
                        Ok(Some(title)) => {
                            place(self, view, title, 0, column);
                            titles.push(title);
                        }
                        Ok(None) => {}
                        Err(error) => self.ui().clone().report_error(error),
                    }
                }
            }
            for index in 0..DAYS_SHOWN {
                let day = self.create(t::CALENDAR_DAY_BUTTON);
                place(self, view, day, index / DAYS_PER_WEEK + 1, index % DAYS_PER_WEEK);
                days.push((day, today));
            }
        }
        if let Some(view) = self.template_part(id, "PART_YearView") {
            for index in 0..12 {
                let month = self.create(t::CALENDAR_BUTTON);
                place(self, view, month, index / 4, index % 4);
                months.push((month, today));
            }
        }
        let state = self.calendar(calendar);
        (state.titles, state.days, state.months) = (titles, days, months);
        (state.focused_day, state.focused_month) = (None, None);
        let month = first_of_month(state.display.unwrap_or(today));
        (state.month, state.year) = (month, month);
        self.update_calendar(calendar);
    }

    /// Accorde un calendrier ou un champ de date a ses proprietes. Rend vrai si quelque chose a change.
    pub(super) fn follow_calendar(&mut self, id: ElementId) -> bool {
        if self.is_fresh(id, Role::Watch) {
            return false;
        }
        if self.is_a(id, t::CALENDAR) {
            self.follow_days(id)
        } else {
            self.follow_picker(id)
        }
    }

    fn follow_days(&mut self, id: ElementId) -> bool {
        let (selected, display, mode, first_day, highlights_today) = self.run(id, Role::Watch, |tree| {
            (
                date::from_value(&tree.value(id, p::CALENDAR_SELECTED_DATE)),
                date::from_value(&tree.value(id, p::CALENDAR_DISPLAY_DATE)),
                tree.enumeration(id, p::CALENDAR_DISPLAY_MODE),
                tree.enumeration(id, p::CALENDAR_FIRST_DAY),
                tree.bool(id, p::CALENDAR_HIGHLIGHTS_TODAY),
            )
        });
        let state = self.calendar(id);
        let mut changed = state.first_day != first_day || state.highlights_today != highlights_today;
        state.first_day = first_day;
        state.highlights_today = highlights_today;
        if state.selected != selected {
            state.selected = selected;
            state.last = selected;
            changed = true;
        }
        if display.is_some() && state.display != display {
            changed = true;
            self.display_changed(id, display);
        }
        let old = self.calendar(id).mode;
        if old != mode {
            changed = true;
            self.mode_changed(id, old, mode);
        }
        if changed {
            self.update_calendar(id);
        }
        changed
    }

    /// `OnDisplayDateChanged` : le champ de date garde le mois affiche.
    fn display_changed(&mut self, id: ElementId, display: Option<NaiveDate>) {
        self.calendar(id).display = display;
        self.update_calendar(id);
        if let Some(picker) = self.picker_of(id) {
            self.set_current(picker, p::DATE_DISPLAY_DATE, to_value(display));
        }
    }

    fn show_date(&mut self, id: ElementId, date: NaiveDate) {
        self.set_current(id, p::CALENDAR_DISPLAY_DATE, to_value(Some(date)));
        if self.calendar(id).display != Some(date) {
            self.display_changed(id, Some(date));
        }
    }

    fn set_calendar_mode(&mut self, id: ElementId, mode: i32) {
        self.set_current(id, p::CALENDAR_DISPLAY_MODE, Value::Enum(mode));
        let old = self.calendar(id).mode;
        if old != mode {
            self.mode_changed(id, old, mode);
        }
    }

    fn displayed_month(&mut self, id: ElementId) -> NaiveDate {
        let today = self.today();
        first_of_month(self.calendar(id).display.unwrap_or(today))
    }

    fn mode_changed(&mut self, id: ElementId, old: i32, new: i32) {
        self.calendar(id).mode = new;
        match old {
            MONTH => {
                let month = self.displayed_month(id);
                let state = self.calendar(id);
                (state.month, state.year) = (month, month);
            }
            YEAR => {
                let month = self.calendar(id).month;
                self.show_date(id, month);
                self.calendar(id).year = month;
            }
            _ => {
                let year = self.calendar(id).year;
                self.show_date(id, year);
                self.calendar(id).month = first_of_month(year);
            }
        }
        if new == MONTH {
            let display = self.calendar(id).display;
            let state = self.calendar(id);
            if let Some(display) = display
                && state.last.is_none_or(|last| months_between(last, display) != 0)
            {
                state.last = Some(display);
            }
        }
        self.update_calendar(id);
    }

    /// `UpdateMonths` : refait le titre et les boutons de ce que le calendrier montre.
    fn update_calendar(&mut self, id: ElementId) {
        let Some(item) = self.calendar_item(id) else { return };
        if self.calendar(id).days.is_empty() {
            return;
        }
        let mode = self.calendar(id).mode;
        for (name, is_shown) in [("PART_MonthView", mode == MONTH), ("PART_YearView", mode != MONTH)] {
            if let Some(view) = self.template_part(item, name) {
                self.set_current(view, p::IS_VISIBLE, Value::Bool(is_shown));
            }
        }
        let month = self.displayed_month(id);
        let state = self.calendar(id);
        let title = match mode {
            MONTH => date::month_title(month),
            YEAR => state.month.year().to_string(),
            _ => format!("{}-{}", decade(state.year), decade(state.year) + 9),
        };
        if let Some(header) = self.template_part(item, "PART_HeaderButton") {
            self.set_current(header, p::CONTENT, Value::text(&title));
            self.set_current(header, p::IS_ENABLED, Value::Bool(mode != DECADE));
        }
        if mode == MONTH {
            self.update_days(id, month);
        } else {
            self.update_calendar_buttons(id, month);
        }
    }

    fn update_days(&mut self, id: ElementId, month: NaiveDate) {
        let today = self.today();
        let state = self.calendar(id).clone();
        for (column, title) in state.titles.iter().enumerate() {
            let name = SHORTEST_DAYS[(column + state.first_day as usize) % DAYS_PER_WEEK];
            self.set_value(*title, p::DATA_CONTEXT, Source::Value(Value::text(name)));
        }
        let before = (month.weekday().num_days_from_sunday() + 7 - state.first_day as u32) % 7;
        // Un mois qui commence le premier jour de la semaine montre quand meme la semaine d'avant.
        let before = if before == 0 { 7 } else { before };
        let start = month.checked_sub_days(Days::new(before.into())).unwrap_or(month);
        let mut focused = state.focused_day;
        for (index, (button, _)) in state.days.iter().enumerate() {
            let day = start.checked_add_days(Days::new(index as u64)).unwrap_or(start);
            self.calendar(id).days[index].1 = day;
            self.set_current(*button, p::CONTENT, Value::text(&day.day().to_string()));
            self.set_class(*button, ":inactive", months_between(month, day) != 0);
            self.set_class(*button, ":today", state.highlights_today && day == today);
            self.set_class(*button, ":selected", state.selected == Some(day));
            if state.last == Some(day) {
                if let Some(old) = focused {
                    self.set_class(old, ":dayfocused", false);
                }
                focused = Some(*button);
                self.set_class(*button, ":dayfocused", state.has_focus);
            } else {
                self.set_class(*button, ":dayfocused", false);
            }
        }
        self.calendar(id).focused_day = focused;
    }

    /// Mois d'une annee, ou annees d'une decennie et de ses bords.
    fn update_calendar_buttons(&mut self, id: ElementId, displayed: NaiveDate) {
        let state = self.calendar(id).clone();
        let is_year = state.mode == YEAR;
        for (index, (button, _)) in state.months.iter().enumerate() {
            let day = if is_year {
                state.month.with_day(1).and_then(|date| date.with_month(index as u32 + 1))
            } else {
                start_of_year(decade(state.year) + index as i32 - 1)
            };
            let Some(day) = day else {
                self.set_current(*button, p::IS_ENABLED, Value::Bool(false));
                self.set_current(*button, p::OPACITY, Value::Double(0.0));
                continue;
            };
            self.calendar(id).months[index].1 = day;
            let (text, is_current, is_selected, is_inactive) = if is_year {
                (
                    SHORT_MONTHS[index].to_owned(),
                    day == first_of_month(state.month),
                    day == displayed,
                    false,
                )
            } else {
                let year = day.year();
                let is_outside = decade(day) != decade(state.year);
                (year.to_string(), year == state.year.year(), year == displayed.year(), is_outside)
            };
            self.set_current(*button, p::CONTENT, Value::text(&text));
            self.set_current(*button, p::IS_ENABLED, Value::Bool(true));
            self.set_current(*button, p::OPACITY, Value::Double(1.0));
            self.set_class(*button, ":selected", is_selected);
            self.set_class(*button, ":inactive", is_inactive);
            self.set_class(*button, ":btnfocused", is_current && state.has_focus);
            if is_current {
                self.calendar(id).focused_month = Some(*button);
            }
        }
    }

    // --- Souris et clavier. ---

    /// Choisit un jour, et l'ecrit dans le champ de date.
    fn choose_day(&mut self, id: ElementId, day: NaiveDate) {
        let state = self.calendar(id);
        if state.selected != Some(day) {
            state.selected = Some(day);
            state.last = Some(day);
            self.set_current(id, p::CALENDAR_SELECTED_DATE, to_value(Some(day)));
        }
        self.update_calendar(id);
    }

    /// Un jour d'un autre mois montre ce mois (`OnDayClick`).
    fn day_clicked(&mut self, id: ElementId, day: NaiveDate) {
        let month = self.displayed_month(id);
        match months_between(month, day) {
            0 => {}
            months => self.turn_page(id, months > 0),
        }
    }

    /// Les fleches du calendrier : mois, annee ou decennie d'avant ou d'apres.
    fn turn_page(&mut self, id: ElementId, forward: bool) {
        let sign = if forward { 1 } else { -1 };
        match self.calendar(id).mode {
            MONTH => {
                let Some(month) = date::add_months(self.displayed_month(id), sign) else {
                    return;
                };
                let state = self.calendar(id);
                if state.last.is_none_or(|last| months_between(last, month) != 0) {
                    state.last = Some(month);
                }
                self.show_date(id, month);
                return;
            }
            YEAR => {
                if let Some(year) = start_of_year(self.calendar(id).month.year() + sign) {
                    self.calendar(id).month = year;
                }
            }
            _ => {
                let year = decade(self.calendar(id).year) + 10 * sign;
                if let Some(year) = start_of_year(year.max(1)) {
                    self.calendar(id).year = year;
                }
            }
        }
        self.update_calendar(id);
    }

    /// Boutons du titre et des fleches.
    pub(super) fn calendar_item_event(&mut self, item: ElementId, event: &mut Event) {
        let Some(id) = self.calendar_of(item).filter(|_| event.kind == EventKind::Click) else {
            return;
        };
        let is = |tree: &Self, name| tree.template_part(item, name) == Some(event.source);
        let (is_header, is_previous, is_next) = (
            is(self, "PART_HeaderButton"),
            is(self, "PART_PreviousButton"),
            is(self, "PART_NextButton"),
        );
        if !(is_header || is_previous || is_next) {
            return;
        }
        if !self.calendar(id).has_focus {
            self.focus(id, FocusMethod::Unspecified, Modifiers::NONE);
        }
        if !is_header {
            self.turn_page(id, is_next);
        } else if self.calendar(id).mode == MONTH {
            self.set_calendar_mode(id, YEAR);
        } else {
            let month = self.calendar(id).month;
            self.set_calendar_mode(id, DECADE);
            self.calendar(id).year = first_of_month(month);
            self.update_calendar(id);
        }
    }

    /// Un jour, un mois ou une annee est enfonce puis lache.
    pub(super) fn calendar_button_event(&mut self, button: ElementId, event: &Event) {
        let is_pressed = event.kind == EventKind::PointerPressed && event.is_down(PointerButton::Left);
        let is_released = event.kind == EventKind::PointerReleased && event.button == Some(PointerButton::Left);
        if !(is_pressed || is_released) || self.get(button).is_none() {
            return;
        }
        let calendar = self.visual_ancestors(button).find(|id| self.is_a(*id, t::CALENDAR));
        let Some(id) = calendar else { return };
        let state = self.calendar(id);
        let find = |buttons: &[(ElementId, NaiveDate)]| buttons.iter().find(|(own, _)| *own == button).map(|(_, date)| *date);
        if let Some(day) = find(&state.days) {
            if is_pressed {
                if !state.has_focus {
                    self.focus(id, FocusMethod::Unspecified, Modifiers::NONE);
                }
                self.calendar(id).keeps_display = true;
                self.choose_day(id, day);
                return;
            }
            // Le champ de date reprend le focus et se referme.
            if let Some(picker) = self.picker_of(id) {
                self.focus(picker, FocusMethod::Unspecified, Modifiers::NONE);
                self.open_calendar(picker, false);
            }
            self.day_clicked(id, day);
        } else if let Some(month) = find(&state.months) {
            let is_year = state.mode == YEAR;
            if is_pressed {
                if is_year {
                    state.month = month;
                } else {
                    state.year = month;
                }
                let old = state.focused_month.replace(button);
                let has_focus = state.has_focus;
                if let Some(old) = old {
                    self.set_class(old, ":btnfocused", false);
                }
                self.set_class(button, ":btnfocused", has_focus);
            } else if is_year {
                self.show_date(id, month);
                self.set_calendar_mode(id, MONTH);
            } else {
                self.calendar(id).month = month;
                self.set_calendar_mode(id, YEAR);
            }
        }
    }

    pub(super) fn calendar_event(&mut self, id: ElementId, event: &mut Event) {
        match event.kind {
            EventKind::PointerReleased if event.button == Some(PointerButton::Left) => {
                if !self.calendar(id).has_focus {
                    self.focus(id, FocusMethod::Unspecified, Modifiers::NONE);
                }
                event.handled = self.picker_of(id).is_some();
            }
            EventKind::PointerWheelChanged => {
                if event.modifiers.contains(Modifiers::COMMAND) {
                    self.calendar_vertical_key(id, event.delta.y > 0.0, true);
                } else {
                    self.turn_page(id, event.delta.y <= 0.0);
                }
                event.handled = true;
            }
            EventKind::GotFocus => {
                self.calendar(id).has_focus = true;
                if self.calendar(id).mode != MONTH {
                    if let Some(button) = self.calendar(id).focused_month {
                        self.set_class(button, ":btnfocused", true);
                    }
                    return;
                }
                let month = self.displayed_month(id);
                let state = self.calendar(id);
                if state.last.is_none_or(|last| months_between(last, month) != 0) {
                    state.last = state.display;
                }
                let focused = state
                    .days
                    .iter()
                    .find(|(_, day)| Some(*day) == state.last)
                    .map(|(button, _)| *button);
                state.focused_day = focused;
                if let Some(button) = focused {
                    self.set_class(button, ":dayfocused", true);
                }
            }
            EventKind::LostFocus => {
                let state = self.calendar(id);
                state.has_focus = false;
                let (button, class) = if state.mode == MONTH {
                    (state.focused_day, ":dayfocused")
                } else {
                    (state.focused_month, ":btnfocused")
                };
                if let Some(button) = button.filter(|button| self.get(*button).is_some()) {
                    self.set_class(button, class, false);
                }
            }
            EventKind::KeyDown => {
                event.handled = self.calendar_key(id, event);
                let closes = matches!(event.key, Key::Enter | Key::Space | Key::Escape) && self.calendar(id).mode == MONTH;
                if !event.handled
                    && closes
                    && let Some(picker) = self.picker_of(id)
                {
                    self.focus(picker, FocusMethod::Unspecified, Modifiers::NONE);
                    self.open_calendar(picker, false);
                    if event.key == Key::Escape {
                        let before = self.picker(picker).on_open;
                        self.set_current(picker, p::DATE_SELECTED_DATE, to_value(before));
                    }
                }
            }
            _ => {}
        }
    }

    /// `ProcessCalendarKey`. Rend vrai si le calendrier prend la touche.
    fn calendar_key(&mut self, id: ElementId, event: &Event) -> bool {
        let is_command = event.modifiers.contains(Modifiers::COMMAND);
        let is_shifted = event.modifiers.contains(Modifiers::SHIFT);
        let month = self.displayed_month(id);
        let state = self.calendar(id).clone();
        if state.mode == MONTH
            && state.last.is_some_and(|last| months_between(last, month) != 0)
            && state.focused_day.is_some_and(|day| !self.has_class(day, ":inactive"))
        {
            return true;
        }
        match event.key {
            Key::Up => self.calendar_vertical_key(id, false, is_command),
            Key::Down if state.mode == MONTH && is_command && !is_shifted => {}
            Key::Down => self.calendar_vertical_key(id, true, is_command),
            Key::Left | Key::Right => self.move_choice(id, if event.key == Key::Right { 1 } else { -1 }),
            Key::PageUp | Key::PageDown => {
                let forward = event.key == Key::PageDown;
                let sign = if forward { 1 } else { -1 };
                if !is_shifted {
                    self.turn_page(id, forward);
                } else {
                    let from = match state.mode {
                        MONTH => (state.last.unwrap_or_else(|| self.today()), sign),
                        YEAR => (state.month, 12 * sign),
                        _ => (state.year, 120 * sign),
                    };
                    if let Some(date) = date::add_months(from.0, from.1) {
                        self.choose(id, date);
                    }
                }
            }
            Key::Home | Key::End => {
                let is_end = event.key == Key::End;
                let date = match state.mode {
                    MONTH if is_end => date::add_months(month, 1).and_then(|next| next.pred_opt()),
                    MONTH => Some(month),
                    YEAR => NaiveDate::from_ymd_opt(state.month.year(), if is_end { 12 } else { 1 }, 1),
                    _ => start_of_year(decade(state.year) + if is_end { 9 } else { 0 }),
                };
                if let Some(date) = date {
                    self.choose(id, date);
                }
            }
            Key::Enter | Key::Space => match state.mode {
                YEAR => {
                    self.show_date(id, state.month);
                    self.set_calendar_mode(id, MONTH);
                }
                DECADE => {
                    self.calendar(id).month = first_of_month(state.year);
                    self.set_calendar_mode(id, YEAR);
                }
                _ => return false,
            },
            _ => return false,
        }
        true
    }

    /// Haut et Bas : une ligne ; avec Ctrl, une vue plus large ou plus precise.
    fn calendar_vertical_key(&mut self, id: ElementId, down: bool, is_command: bool) {
        let state = self.calendar(id).clone();
        match (state.mode, is_command) {
            (MONTH, true) if !down => self.set_calendar_mode(id, YEAR),
            (MONTH, _) => self.move_choice(id, if down { 7 } else { -7 }),
            (YEAR, true) if down => {
                self.show_date(id, state.month);
                self.set_calendar_mode(id, MONTH);
            }
            (YEAR, true) => {
                self.set_calendar_mode(id, DECADE);
            }
            (DECADE, true) if down => {
                self.calendar(id).month = first_of_month(state.year);
                self.set_calendar_mode(id, YEAR);
            }
            (DECADE, true) => {}
            _ => self.move_choice(id, if down { MONTHS_PER_ROW } else { -MONTHS_PER_ROW }),
        }
    }

    /// Deplace le choix de quelques jours, mois ou annees.
    fn move_choice(&mut self, id: ElementId, step: i32) {
        let today = self.today();
        let state = self.calendar(id);
        let date = match state.mode {
            MONTH => {
                let from = state.last.unwrap_or(today);
                let days = Days::new(step.unsigned_abs().into());
                if step < 0 {
                    from.checked_sub_days(days)
                } else {
                    from.checked_add_days(days)
                }
            }
            YEAR => date::add_months(state.month, step),
            _ => date::add_months(state.year, 12 * step),
        };
        if let Some(date) = date {
            self.choose(id, date);
        }
    }

    /// Choix au clavier : le jour, ou le mois ou l'annee ou se trouve le clavier.
    fn choose(&mut self, id: ElementId, date: NaiveDate) {
        match self.calendar(id).mode {
            MONTH => {
                self.calendar(id).last = Some(date);
                self.choose_day(id, date);
                self.day_clicked(id, date);
                return;
            }
            YEAR => self.calendar(id).month = first_of_month(date),
            _ => self.calendar(id).year = date,
        }
        self.update_calendar(id);
    }

    // --- Champ de date. ---

    fn follow_picker(&mut self, id: ElementId) -> bool {
        let field = self.template_part(id, "PART_TextBox");
        let popup = self.template_part(id, "PART_Popup");
        let (selected, typed, is_open, is_shown) = self.run(id, Role::Watch, |tree| {
            tree.value(id, p::DATE_FORMAT);
            tree.value(id, p::CUSTOM_DATE_FORMAT);
            (
                date::from_value(&tree.value(id, p::DATE_SELECTED_DATE)),
                field.map(|field| tree.value(field, p::TEXT)),
                tree.bool(id, p::DATE_IS_OPEN),
                popup.is_some_and(|popup| tree.bool(popup, p::IS_OPEN)),
            )
        });
        self.note_typed(id, typed.as_ref().and_then(Value::as_text).unwrap_or_default());
        let mut changed = false;
        let state = self.picker(id).clone();
        // Les liaisons sont faites et le champ est construit.
        let starts = !state.is_started && field.is_some();
        if starts || state.selected != selected {
            changed = true;
            let state = self.picker(id);
            state.is_started = field.is_some();
            state.selected = selected;
            self.write_date(id, selected.map(|day| self.date_text(id, day)).unwrap_or_default());
            if let Some(day) = selected {
                let calendar = self.template_part(id, "PART_Calendar");
                let keeps = calendar.is_some_and(|calendar| std::mem::take(&mut self.calendar(calendar).keeps_display));
                let display = date::from_value(&self.value(id, p::DATE_DISPLAY_DATE));
                if !keeps && display.is_none_or(|display| months_between(display, day) != 0) {
                    self.set_current(id, p::DATE_DISPLAY_DATE, to_value(Some(day)));
                }
            }
        }
        if popup.is_some() && is_open && state.is_open && !is_shown {
            // Un clic ailleurs a ferme la fenetre surgie.
            changed = true;
            self.open_calendar(id, false);
        } else if popup.is_some() && is_open != state.is_open {
            changed = true;
            self.open_calendar(id, is_open);
        }
        changed
    }

    /// Ce qui est tape vide `Text`, pour que la prochaine date y soit toujours un changement.
    fn note_typed(&mut self, id: ElementId, typed: &str) {
        let state = self.picker(id);
        if *state.field != *typed {
            state.field = typed.into();
            if state.text != state.field {
                state.text = "".into();
            }
        }
    }

    /// Texte d'une date dans le format du champ.
    fn date_text(&self, id: ElementId, day: NaiveDate) -> String {
        let custom = self.value(id, p::CUSTOM_DATE_FORMAT);
        date::format(
            day,
            date_pattern(self.enumeration(id, p::DATE_FORMAT), custom.as_text().unwrap_or_default()),
        )
    }

    /// Change `Text`, et le champ avec lui.
    fn write_date(&mut self, id: ElementId, text: String) {
        let text: Rc<str> = text.into();
        if self.picker(id).text == text {
            return;
        }
        let state = self.picker(id);
        state.text = text.clone();
        state.field = text.clone();
        self.set_current(id, p::DATE_TEXT, Value::Text(text.clone()));
        if let Some(field) = self.template_part(id, "PART_TextBox") {
            self.set_current(field, p::TEXT, Value::Text(text));
        }
    }

    /// `SetSelectedDate` : lit la date tapee. Un texte illisible rend sa place a la date choisie, s'il y en a une.
    fn commit_date(&mut self, id: ElementId) {
        let Some(field) = self.template_part(id, "PART_TextBox") else {
            return;
        };
        let typed = self.value(field, p::TEXT);
        let typed = typed.as_text().unwrap_or_default();
        self.note_typed(id, typed);
        let selected = date::from_value(&self.value(id, p::DATE_SELECTED_DATE));
        if typed.is_empty() {
            self.set_current(id, p::DATE_SELECTED_DATE, Value::Null);
            return;
        }
        let shown = selected.map(|day| self.date_text(id, day));
        if shown.as_deref() == Some(typed) {
            return;
        }
        match date::parse(typed, self.today()) {
            Some(day) => {
                self.write_date(id, typed.to_owned());
                if selected == Some(day) {
                    // La date n'a pas change : le champ garde ce qui est tape.
                    return;
                }
                self.set_current(id, p::DATE_SELECTED_DATE, to_value(Some(day)));
            }
            None => {
                if let Some(shown) = shown {
                    self.write_date(id, shown);
                }
            }
        }
    }

    /// Ouvre ou ferme le calendrier d'un champ de date.
    fn open_calendar(&mut self, id: ElementId, is_open: bool) {
        self.set_current(id, p::DATE_IS_OPEN, Value::Bool(is_open));
        let Some(popup) = self.template_part(id, "PART_Popup").filter(|_| self.picker(id).is_open != is_open) else {
            return;
        };
        self.picker(id).is_open = is_open;
        if let Some(calendar) = self.template_part(id, "PART_Calendar") {
            self.set_calendar_mode(calendar, MONTH);
        }
        if is_open {
            let selected = date::from_value(&self.value(id, p::DATE_SELECTED_DATE));
            self.picker(id).on_open = selected;
            self.open_popup(popup);
        } else {
            self.close_popup(popup);
            self.set_class(id, ":pressed", false);
        }
        self.set_class(id, ":flyout-open", is_open);
    }

    fn toggle_calendar(&mut self, id: ElementId) {
        if self.bool(id, p::DATE_IS_OPEN) {
            self.focus(id, FocusMethod::Unspecified, Modifiers::NONE);
            self.open_calendar(id, false);
            return;
        }
        self.commit_date(id);
        self.open_calendar(id, true);
        self.settle();
        if let Some(calendar) = self.template_part(id, "PART_Calendar") {
            self.focus(calendar, FocusMethod::Unspecified, Modifiers::NONE);
        }
    }

    pub(super) fn date_event(&mut self, id: ElementId, event: &mut Event) {
        let field = self.template_part(id, "PART_TextBox");
        let is_field = field == Some(event.source) || field.is_some_and(|field| self.contains(field, event.source));
        match event.kind {
            EventKind::Click if self.template_part(id, "PART_Button") == Some(event.source) => self.toggle_calendar(id),
            EventKind::PointerPressed if event.is_down(PointerButton::Left) => {
                event.handled = true;
                self.set_class(id, ":pressed", true);
            }
            EventKind::PointerReleased if event.button == Some(PointerButton::Left) && self.is_pressed(id) => {
                event.handled = true;
                self.toggle_calendar(id);
                self.set_class(id, ":pressed", false);
            }
            EventKind::PointerCaptureLost => self.set_class(id, ":pressed", false),
            EventKind::PointerWheelChanged => {
                let Some(day) = date::from_value(&self.value(id, p::DATE_SELECTED_DATE)) else {
                    return;
                };
                let next = if event.delta.y > 0.0 { day.pred_opt() } else { day.succ_opt() };
                self.set_current(id, p::DATE_SELECTED_DATE, to_value(next.or(Some(day))));
                event.handled = true;
            }
            EventKind::GotFocus => {
                if is_field {
                    self.open_calendar(id, false);
                }
                if let Some(field) = field.filter(|_| event.method == FocusMethod::Tab) {
                    self.focus(field, FocusMethod::Unspecified, Modifiers::NONE);
                    self.select_all(field);
                }
            }
            EventKind::LostFocus => {
                self.set_class(id, ":pressed", false);
                self.commit_date(id);
            }
            EventKind::KeyDown if is_field => match event.key {
                Key::Enter => {
                    self.commit_date(id);
                    event.handled = true;
                }
                Key::Down if event.modifiers.contains(Modifiers::CONTROL) => {
                    self.toggle_calendar(id);
                    event.handled = true;
                }
                _ => {}
            },
            EventKind::KeyUp if event.key == Key::Down && event.modifiers.contains(Modifiers::ALT) && !self.bool(id, p::DATE_IS_OPEN) => {
                event.handled = true;
                self.toggle_calendar(id);
            }
            _ => {}
        }
    }

    /// Le bouton d'un champ de date montre le champ enfonce tant qu'il l'est.
    pub(super) fn date_button_event(&mut self, button: ElementId, event: &Event) {
        let owner = self
            .element(button)
            .templated_parent
            .filter(|id| self.is_a(*id, t::CALENDAR_DATE_PICKER));
        let Some(picker) = owner else { return };
        match event.kind {
            EventKind::PointerPressed => self.set_class(picker, ":pressed", true),
            EventKind::PointerReleased => self.set_class(picker, ":pressed", false),
            _ => {}
        }
    }
}

/// Format d'une date selon `SelectedDateFormat`.
pub(crate) fn date_pattern(format: i32, custom: &str) -> &str {
    match format {
        0 => "dddd d MMMM yyyy",
        2 => custom,
        _ => "dd/MM/yyyy",
    }
}
