//! Lecture de la journee, choix de l'heure et de la ligne, passage d'un jour ou d'une heure a l'autre.

use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};

use chrono::{Days, LocalResult, NaiveDate, TimeDelta, TimeZone as _};
use futures_util::future::join_all;
use radio_client_core::Result;
use radio_contracts::{DateTime, DateTimeKind, LogHourDto, LogListDto, ScheduleConflictDto, TimeZone};

use super::{Entry, Hour, LogConflictViewModel, LogEditorViewModel, LogHourViewModel, LogListItem, ScreenConflicts, plural};
use crate::{abstractions::start, local_time::zone_to_utc, view_models::time_text};

/// Conflits des heures d'ecran d'une journee, par liste puis par heure ; `None` : liste non lue.
type DayScreenConflicts = HashMap<i32, Option<HashMap<DateTime, Vec<ScheduleConflictDto>>>>;

/// Ce qu'une lecture rapporte.
struct Day {
    hours: HashMap<DateTime, LogHourDto>,
    screens: DayScreenConflicts,
    main_loaded: HashSet<DateTime>,
    after: Option<LogHourDto>,
}

/// Instant d'une heure ronde de la station. Heure sautee (passage a l'heure d'ete) : la suivante ; heure double : la premiere des deux.
pub(crate) fn local_hour_utc(date: NaiveDate, hour: u32, zone: TimeZone) -> DateTime {
    let local = date.and_time(chrono::NaiveTime::MIN) + TimeDelta::hours(hour.into());
    match zone.from_local_datetime(&local) {
        LocalResult::Single(at) | LocalResult::Ambiguous(at, _) => DateTime::new(at.naive_utc(), DateTimeKind::Utc),
        LocalResult::None => zone_to_utc(local + TimeDelta::hours(1), zone),
    }
}

pub(super) fn floor_hour(utc: DateTime) -> DateTime {
    let date = utc.date().and_hms_opt(utc.hour(), 0, 0).unwrap_or(utc.naive());
    DateTime::new(date, DateTimeKind::Utc)
}

pub(super) fn next_hour(hour: DateTime) -> DateTime {
    hour + TimeDelta::hours(1)
}

pub(crate) fn shift(date: NaiveDate, days: i64) -> NaiveDate {
    let by = Days::new(days.unsigned_abs());
    let shifted = if days < 0 {
        date.checked_sub_days(by)
    } else {
        date.checked_add_days(by)
    };
    shifted.unwrap_or(date)
}

impl LogEditorViewModel {
    pub(super) fn day_range(&self) -> (DateTime, DateTime) {
        let date = self.date.get();
        (local_hour_utc(date, 0, self.zone), local_hour_utc(shift(date, 1), 0, self.zone))
    }

    /// Relit la journee sans l'attendre.
    pub(crate) fn start_loading(&self, select_hour: Option<DateTime>) {
        if let Some(vm) = self.this.upgrade() {
            start(async move {
                vm.load(select_hour).await;
            });
        }
    }

    /// Lit la journee affichee, en gardant l'heure (`select_hour` a la place, si elle est donnee), la ligne et les blocs deplies. Faux : une lecture plus
    /// recente l'a remplacee.
    pub async fn load(&self, select_hour: Option<DateTime>) -> bool {
        let reading = self.reading.get() + 1;
        self.reading.set(reading);
        self.is_busy.set(true);
        let day = match self.ensure_lists().await {
            Ok(()) => self.read_day().await,
            Err(error) => Err(error),
        };
        if self.reading.get() != reading {
            return false;
        }
        match day {
            Ok(day) => self.show_day(&day, select_hour),
            Err(error) => self.set_status(format!("Log indisponible : {error}"), true),
        }
        self.is_busy.set(false);
        true
    }

    async fn ensure_lists(&self) -> Result<()> {
        if !self.lists.is_empty() {
            return Ok(());
        }
        let lists = self.call(|store, station| async move { store.get_lists(station).await }).await?;
        // Une autre lecture a pu les apporter entre-temps.
        if self.lists.is_empty() {
            self.loading_lists.set(true);
            self.lists.extend(lists.into_iter().map(|list| Rc::new(LogListItem(list))));
            if self.selected_list.get().is_none() {
                self.selected_list.set(self.lists.get(0));
            }
            self.loading_lists.set(false);
        }
        Ok(())
    }

    /// La journee, et ce qui la complete : une lecture par ecran present, les heures principales deja chargees quand un ecran est affiche, la premiere heure
    /// du lendemain quand la derniere du jour est libre.
    async fn read_day(&self) -> Result<Day> {
        let (from, to) = self.day_range();
        let list = self.list_id();
        let is_main = list == LogListDto::MAIN_ID;
        let reads_main = self.show_remove_this_screen();
        self.call(move |store, station| async move {
            let hours: HashMap<_, _> = store
                .get_hours_of(station, from, to, list)
                .await?
                .into_iter()
                .map(|h| (h.hour_start_utc, h))
                .collect();
            let mut screens = DayScreenConflicts::new();
            if is_main {
                let present: HashSet<i32> = hours.values().flat_map(|h| &h.entries).filter_map(|e| e.screen_list_id).collect();
                let reads = present.into_iter().map(|screen| {
                    let read = store.get_hours_of(station, from, to, screen);
                    async move {
                        let read = read.await.ok().filter(|hours| hours.iter().all(|h| h.log_list_id == screen));
                        let by_hour = read.map(|hours| {
                            let mut by_hour: HashMap<DateTime, Vec<ScheduleConflictDto>> = HashMap::new();
                            for hour in hours {
                                by_hour.entry(hour.hour_start_utc).or_default().extend(hour.conflicts);
                            }
                            by_hour
                        });
                        (screen, by_hour)
                    }
                });
                screens = join_all(reads).await.into_iter().collect();
            }
            let mut main_loaded = HashSet::new();
            if reads_main {
                // Sans reponse, le serveur dira son refus.
                let main = store.get_hours_of(station, from, to, LogListDto::MAIN_ID).await;
                let loaded = main.into_iter().flatten().filter(|h| h.state == 1);
                main_loaded = loaded.map(|h| h.hour_start_utc).collect();
            }
            let mut after = None;
            if is_main && hours.values().any(|h| h.is_free && next_hour(h.hour_start_utc) == to) {
                let next = store.get_hours_of(station, to, next_hour(to), list).await;
                after = next.ok().and_then(|hours| hours.into_iter().next());
            }
            Ok(Day {
                hours,
                screens,
                main_loaded,
                after,
            })
        })
        .await
    }

    fn show_day(&self, day: &Day, select_hour: Option<DateTime>) {
        // Relus ici : l'operateur a pu choisir une autre ligne ou plier un bloc pendant la lecture.
        let keep_entry = self.selected_entry.get().map(|e| e.id());
        let keep_hour = select_hour.or_else(|| self.selected_hour.get().map(|h| h.hour_start_utc));
        let expanded: HashSet<DateTime> = self
            .hours
            .with(|hours| hours.iter().filter(|h| h.is_expanded.get()).map(|h| h.hour_start_utc).collect());
        let now = self.now();
        let (from, to) = self.day_range();

        self.main_loaded.set(day.main_loaded.clone());
        self.after_day.set(day.after.clone().map(Rc::new));
        let mut hours: Vec<Hour> = Vec::with_capacity(25);
        let mut previous_clock = None;
        let mut at = from;
        while at < to {
            let hour = LogHourViewModel::new(at, self.zone);
            let conflicts = |by_hour: &HashMap<DateTime, Vec<ScheduleConflictDto>>| by_hour.get(&at).cloned().unwrap_or_default();
            let screens: ScreenConflicts = day
                .screens
                .iter()
                .map(|(list, by_hour)| (*list, by_hour.as_ref().map(conflicts)))
                .collect();
            hour.apply(day.hours.get(&at).cloned().map(Rc::new), Some(now), Some(Rc::new(screens)));
            self.mark_loaded_editable(&hour, now);
            if hour.is_generated() {
                let clock = Some(hour.clock_name.get());
                hour.show_clock_name.set(clock != previous_clock);
                previous_clock = clock;
            }
            hour.is_expanded.set(expanded.contains(&at));
            hours.push(hour);
            at = next_hour(at);
        }

        self.selected_conflict.set(None);
        self.hours.clear();
        self.day_entries.clear();
        let lines: Vec<Entry> = hours.iter().flat_map(|h| h.lines()).collect();
        self.hours.extend(hours);
        self.day_entries.extend(lines);
        self.refresh_summary();
        let read_at = time_text::time_of_day(now.in_zone(self.zone).naive());
        self.set_status(format!("Journée chargée à {read_at}"), false);

        let now_hour = floor_hour(now);
        let find = |wanted: &dyn Fn(&Hour) -> bool| self.find_hour(wanted);
        self.selected_hour.set(
            find(&|h| Some(h.hour_start_utc) == keep_hour)
                .or_else(|| find(&|h| h.hour_start_utc == now_hour))
                .or_else(|| find(&|h| h.is_generated()))
                .or_else(|| self.hours.get(0)),
        );
        if let Some(entry) = keep_entry.and_then(|id| self.entry_of(id)) {
            self.selected_entry.set(Some(entry));
        }
    }

    pub(super) fn find_hour(&self, wanted: impl Fn(&Hour) -> bool) -> Option<Hour> {
        self.hours.with(|hours| hours.iter().find(|h| wanted(h)).cloned())
    }

    pub(super) fn hour_at(&self, start: DateTime) -> Option<Hour> {
        self.find_hour(|h| h.hour_start_utc == start)
    }

    /// Ligne de l'heure choisie.
    pub(super) fn entry_of(&self, id: i64) -> Option<Entry> {
        self.entries.with(|entries| entries.iter().find(|e| e.id() == id).cloned())
    }

    /// La journee a change ailleurs (contrat 1.14) ; `lists` : les listes aussi, celle affichee gardee.
    pub async fn reload_from_server(&self, lists: bool) {
        if lists && !self.lists.is_empty() {
            // Sans reponse, la journee se relit quand meme ; les listes le seront a la prochaine synchronisation.
            let fresh = self.call(|store, station| async move { store.get_lists(station).await }).await;
            let fresh: Vec<_> = fresh.into_iter().flatten().map(|list| Rc::new(LogListItem(list))).collect();
            if !fresh.is_empty() && self.lists.with(|shown| shown != fresh) {
                let keep = self.list_id();
                self.loading_lists.set(true);
                self.lists.replace_all(fresh);
                let kept = self.lists.with(|lists| lists.iter().find(|l| l.0.id == keep).cloned());
                self.selected_list.set(kept.or_else(|| self.lists.get(0)));
                self.loading_lists.set(false);
            }
        }
        self.load(None).await;
    }

    // ------------------------------------------------------------------ heure et ligne choisies

    pub(super) fn on_hour_selected(&self, hour: Option<&Hour>) {
        if let Some(before) = self.shown_hour.replace(hour.cloned()) {
            before.is_current.set(false);
        }
        if let Some(hour) = hour {
            hour.is_current.set(true);
            if hour.is_generated() {
                hour.is_expanded.set(true);
            }
        }
        self.show_hour(hour);
    }

    pub(super) fn on_entry_selected(&self, entry: Option<&Entry>) {
        // Une ligne d'un autre bloc : son heure devient l'heure choisie, les gestes portent sur elle.
        if let Some(hour) = entry.and_then(|e| e.hour())
            && self.selected_hour.get().as_ref() != Some(&hour)
            && self.hours.index_of(&hour).is_some()
        {
            self.selected_hour.set(Some(hour));
        }
        if !super::is_same(entry, self.selected_screen.get().as_ref()) {
            self.selected_screen.set(None);
        }
        self.on_selection_moved(entry);
    }

    fn show_hour(&self, hour: Option<&Hour>) {
        let keep = self.selected_entry.get().map(|e| e.id());
        self.entries.clear();
        self.conflicts.clear();
        self.selected_conflict.set(None);
        let Some((hour, _)) = hour.and_then(|h| Some((h, h.dto()?))) else {
            self.selected_entry.set(None);
            self.hour_summary.set("");
            return;
        };
        self.entries.extend(hour.lines());
        let mut conflicts = (*hour.conflicts()).clone();
        conflicts.sort_by_key(|c| (std::cmp::Reverse(c.severity.value()), c.position.unwrap_or(i32::MAX)));
        self.conflicts.extend(conflicts.into_iter().map(LogConflictViewModel::new));
        self.selected_entry
            .set(keep.and_then(|id| self.entry_of(id)).or_else(|| self.entries.get(0)));
        self.update_hour_summary(hour);
    }

    fn update_hour_summary(&self, hour: &Hour) {
        let entries = self.entries.to_vec();
        let length = |lines: &mut dyn Iterator<Item = &Entry>| {
            let ms = lines.map(|e| i64::from(e.dto.air_length_ms)).sum();
            time_text::duration_ms(ms)
        };
        let mut summary = format!(
            "{} élément{} · total {}",
            entries.len(),
            plural(entries.len()),
            length(&mut entries.iter())
        );
        if entries.iter().any(|e| e.is_in_screen()) {
            let groups = entries.iter().filter(|e| e.has_screen_header()).count();
            let s = plural(groups);
            let on_air = length(&mut entries.iter().filter(|e| e.is_in_screen()));
            summary += &format!(" · {groups} écran{s} intégré{s} {on_air}");
        }
        // Liste principale : la place des ecrans est reservee, l'heure fait 60:00 ecrans compris.
        if let Some(dto) = hour.dto().filter(|dto| dto.screens_ms > 0) {
            let of = |ms: i32| time_text::duration_ms(ms.into());
            summary += &format!(" · écrans réservés {} · heure {}", of(dto.screens_ms), of(dto.planned_ms));
        }
        self.hour_summary.set(summary);
    }

    /// Remplace le contenu d'une heure apres une operation, et choisit une ligne.
    pub(super) fn apply_hour(&self, dto: LogHourDto, select_entry: Option<i64>) {
        // Une autre liste a ete choisie pendant l'operation : cette heure n'est pas celle affichee.
        if self.is_busy.get() && self.working_list.get() != self.list_id() {
            return;
        }
        let Some(hour) = self.hour_at(dto.hour_start_utc) else { return };
        let old = hour.lines();
        let now = self.now();
        hour.apply(Some(Rc::new(dto)), Some(now), None);
        self.mark_loaded_editable(&hour, now);
        self.replace_day_lines(&hour, &old);
        if self.selected_hour.get().as_ref() == Some(&hour) {
            self.show_hour(Some(&hour));
            if let Some(entry) = select_entry.and_then(|id| self.entry_of(id)) {
                self.selected_entry.set(Some(entry));
            }
        }
        self.refresh_summary();
    }

    /// Les nouvelles lignes entrent avant que les anciennes sortent : le bloc de l'heure n'est jamais vide, la vue garde sa place et son defilement.
    fn replace_day_lines(&self, hour: &Hour, old: &[Entry]) {
        let first = old.first().and_then(|first| self.day_entries.index_of(first));
        let start = first.unwrap_or_else(|| {
            let before = self
                .hours
                .with(|hours| hours.iter().take_while(|h| *h != hour).map(|h| h.line_count()).sum::<usize>());
            before.min(self.day_entries.len())
        });
        for (index, line) in hour.lines().into_iter().enumerate() {
            self.day_entries.insert(start + index, line);
        }
        for line in old {
            if let Some(at) = self.day_entries.index_of(line) {
                self.day_entries.remove(at);
            }
        }
    }

    /// Heure modifiee hors de l'editeur (une voix enregistree) : remplacee si elle est affichee.
    pub fn apply_edited_hour(&self, dto: LogHourDto, select_entry: Option<i64>) {
        if dto.log_list_id == self.list_id() {
            self.working_list.set(self.list_id());
            self.apply_hour(dto, select_entry);
        }
    }

    pub fn select_conflict(&self, conflict: &LogConflictViewModel) {
        let Some(position) = conflict.row.position() else { return };
        let line = self
            .entries
            .with(|entries| entries.iter().find(|e| e.position() == position).cloned());
        if let Some(line) = line {
            self.selected_entry.set(Some(line));
        }
    }

    // ------------------------------------------------------------------ navigation

    pub(super) async fn step_day(&self, days: i64) {
        self.go_to_day(shift(self.date.get(), days)).await;
    }

    async fn go_to_day(&self, date: NaiveDate) -> bool {
        self.date.set(date);
        self.selected_hour.set(None);
        self.load(None).await
    }

    fn today(&self) -> NaiveDate {
        self.now().in_zone(self.zone).date()
    }

    pub(super) async fn go_today(&self) {
        self.go_to_day(self.today()).await;
    }

    fn hour_index(&self) -> Option<usize> {
        self.selected_hour.get().and_then(|h| self.hours.index_of(&h))
    }

    pub(super) async fn previous_hour(&self) {
        if let Some(at) = self.hour_index().filter(|at| *at > 0) {
            self.selected_hour.set(self.hours.get(at - 1));
        } else if self.go_to_day(shift(self.date.get(), -1)).await {
            self.selected_hour.set(self.hours.with(|hours| hours.last().cloned()));
        }
    }

    pub(super) async fn next_hour(&self) {
        let next = self.hour_index().and_then(|at| self.hours.get(at + 1));
        if next.is_some() {
            self.selected_hour.set(next);
        } else if self.go_to_day(shift(self.date.get(), 1)).await {
            self.selected_hour.set(self.hours.get(0));
        }
    }

    /// La journee et l'heure courantes de la station.
    pub(super) async fn go_to_now(&self) {
        self.date.set(self.today());
        self.load(Some(floor_hour(self.now()))).await;
    }

    /// Revient a la liste principale, sans la lire.
    pub(crate) fn show_main_list(&self) {
        let main = self
            .lists
            .with(|lists| lists.iter().find(|l| l.0.id == LogListDto::MAIN_ID).cloned());
        if main.is_some() {
            self.loading_lists.set(true);
            self.selected_list.set(main);
            self.loading_lists.set(false);
        }
    }

    /// La journee d'une ligne, son heure depliee et la ligne choisie.
    pub async fn go_to_entry(&self, hour_start_utc: DateTime, entry_id: i64) {
        self.date.set(hour_start_utc.in_zone(self.zone).date());
        if !self.load(Some(hour_start_utc)).await {
            return;
        }
        if let Some(hour) = self.selected_hour.get().filter(|h| h.hour_start_utc == hour_start_utc) {
            hour.is_expanded.set(true);
            if let Some(entry) = self.entry_of(entry_id) {
                self.selected_entry.set(Some(entry));
            }
        }
    }

    /// En-tete d'un bloc : replie, il se deplie et devient l'heure choisie ; deplie, il se replie et l'heure reste choisie.
    pub fn toggle_hour(&self, hour: &Hour) {
        if hour.is_expanded.get() {
            hour.is_expanded.set(false);
        } else {
            hour.is_expanded.set(true);
            self.selected_hour.set(Some(hour.clone()));
        }
    }
}
