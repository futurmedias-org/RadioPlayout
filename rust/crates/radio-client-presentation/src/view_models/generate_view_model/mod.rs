//! Dialogue « Régénérer… » : une periode de jours, une plage d'heures de chaque jour, une liste, des options ; un apercu groupe par effet avant d'ecrire ; un
//! bouton nomme par ce qu'il fera ; puis le rapport, ses conflits groupes. La generation automatique du serveur prepare deja les jours a venir : ce dialogue sert
//! apres une modification de grille ou d'horloge.

mod rows;
mod run;

use std::{
    cell::Cell,
    rc::{Rc, Weak},
    sync::Arc,
};

use chrono::NaiveDate;
use indexmap::IndexMap;
use radio_client_core::{Result, log_store::LogStore};
use radio_contracts::{
    ConflictSeverity, DateTime, GenerationReportDto, LogListDto, ScheduleConflictDto, ScheduleConflictKind, TimeZone, tracked_generation,
};
use radio_ui::{
    bindable,
    model::{Command, Observable, ObservableList},
};
pub use rows::{
    GenerateAction, GenerateConflictGroupViewModel, GenerateConflictRowViewModel, GeneratePreviewGroupViewModel,
    GeneratePreviewRowViewModel,
};

use super::{
    DayValue,
    log_editor_view_model::{
        LogListItem,
        loading::{local_hour_utc, shift},
    },
    time_text,
};
use crate::{
    abstractions::{LocalEvent, background},
    text_order::TextKey,
};

/// Une heure des listes « De » et « À ».
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HourChoice {
    pub hour: i32,
    pub label: String,
}

bindable!(record HourChoice { hour, label });

pub struct GenerateViewModel {
    store: Arc<dyn LogStore>,
    station_id: i32,
    zone: TimeZone,
    utc_now: Rc<dyn Fn() -> DateTime>,

    pub lists: ObservableList<Rc<LogListItem>>,
    pub hour_choices: Vec<Rc<HourChoice>>,
    /// Une ligne par heure, dans l'ordre.
    pub preview: ObservableList<Rc<GeneratePreviewRowViewModel>>,
    pub preview_groups: ObservableList<Rc<GeneratePreviewGroupViewModel>>,
    /// Conflits du rapport, a corriger d'abord puis par heure.
    pub conflicts: ObservableList<Rc<GenerateConflictRowViewModel>>,
    pub groups: ObservableList<Rc<GenerateConflictGroupViewModel>>,

    pub from_date: Observable<DayValue>,
    pub to_date: Observable<DayValue>,
    pub hour_from: Observable<i32>,
    /// Incluse.
    pub hour_to: Observable<i32>,
    pub selected_list: Observable<Rc<LogListItem>>,
    /// Faux : seules les heures manquantes sont generees.
    pub overwrite: Observable<bool>,
    pub keep_manual: Observable<bool>,
    /// Le meme numero redonne le meme tirage ; vide : au hasard.
    pub seed_text: Observable<String>,
    pub show_advanced: Observable<bool>,
    pub is_busy: Observable<bool>,
    pub has_preview: Observable<bool>,
    pub summary: Observable<String>,
    pub status: Observable<String>,
    pub has_error: Observable<bool>,
    report: Observable<Option<Rc<GenerationReportDto>>>,
    pub report_text: Observable<String>,
    pub toggle_all_text: Observable<String>,
    /// Plages ecrites et plages a ecrire (une par jour face a un serveur ancien, sinon une seule).
    pub progress_done: Observable<usize>,
    pub progress_total: Observable<usize>,
    /// Part faite de la plage en cours, lue au serveur.
    pub job_fraction: Observable<f64>,
    /// Le serveur rend l'avancement heure par heure.
    pub is_tracked: Observable<bool>,
    pub progress_text: Observable<String>,
    pub is_running: Observable<bool>,
    /// Le poste ne sait pas ce qu'est devenue la generation : message en orange, jamais « refusée ».
    pub is_uncertain: Observable<bool>,
    /// Derniere generation de la station (moins d'une heure), rappelee a l'ouverture.
    pub last_run_text: Observable<String>,
    stop_after_current_day: Cell<bool>,
    /// Change avec la periode ou la liste : un apercu lu pour une autre demande est relu.
    asked: Cell<u64>,
    /// Une generation est finie : l'editeur relit la journee.
    pub completed: LocalEvent<()>,

    pub preview_command: Command,
    pub run_command: Command,
    pub set_horizon_command: Command,
    pub toggle_all_command: Command,
}

bindable!(GenerateViewModel {
    lists,
    hour_choices,
    preview_groups,
    groups,
    from_date,
    to_date,
    hour_from,
    hour_to,
    selected_list,
    overwrite,
    keep_manual,
    seed_text,
    show_advanced,
    has_preview,
    summary,
    status,
    has_error,
    fn has_report,
    fn has_conflicts,
    fn has_no_conflicts,
    report_text,
    toggle_all_text,
    fn period_text,
    fn horizon_days,
    fn run_text,
    fn preview_state_text,
    fn progress_fraction,
    fn is_progress_indeterminate,
    progress_text,
    is_running,
    is_uncertain,
    last_run_text,
    fn has_last_run,
    preview_command,
    run_command,
    set_horizon_command,
    toggle_all_command
});

/// « 06:00 » ; « minuit » pour 24.
fn hour_label(hour: i32) -> String {
    if hour >= 24 { "minuit".to_owned() } else { format!("{hour:02}:00") }
}

fn hours(n: usize) -> String {
    format!("{n} heure{}", if n > 1 { "s" } else { "" })
}

impl GenerateViewModel {
    /// Identifiant de « Toutes les listes » : jamais celui d'une vraie liste.
    pub const ALL_LISTS_ID: i32 = -1;

    /// `lists` : celles de l'editeur. Depuis la liste principale, « Toutes les listes » est choisi : les ecrans d'abord, puis la principale qui reserve leur place.
    pub fn new(
        store: Arc<dyn LogStore>,
        station_id: i32,
        zone: TimeZone,
        lists: Vec<Rc<LogListItem>>,
        selected_list_id: i32,
        from_date: NaiveDate,
        utc_now: Rc<dyn Fn() -> DateTime>,
    ) -> Rc<Self> {
        let all_lists = LogListDto {
            id: Self::ALL_LISTS_ID,
            station_id,
            code: "ALL".to_owned(),
            name: "Toutes les listes (écrans puis principale)".to_owned(),
            sort_order: -2,
            ..LogListDto::default()
        };
        let has_screens = lists.iter().any(|l| !l.0.is_main());
        let mut choices: Vec<_> = has_screens.then(|| Rc::new(LogListItem(all_lists))).into_iter().collect();
        choices.extend(lists);
        let find = |id: i32| choices.iter().find(|l| l.0.id == id).cloned();
        let selected = (selected_list_id == LogListDto::MAIN_ID)
            .then(|| find(Self::ALL_LISTS_ID))
            .flatten()
            .or_else(|| find(selected_list_id))
            .or_else(|| choices.first().cloned())
            .unwrap_or_else(|| Rc::new(LogListItem(LogListDto::main(station_id))));
        let listed = ObservableList::new();
        listed.extend(choices);
        let vm = Rc::new_cyclic(|this: &Weak<Self>| Self {
            store,
            station_id,
            zone,
            utc_now,
            lists: listed,
            hour_choices: (0..24)
                .map(|hour| {
                    Rc::new(HourChoice {
                        hour,
                        label: hour_label(hour),
                    })
                })
                .collect(),
            preview: ObservableList::new(),
            preview_groups: ObservableList::new(),
            conflicts: ObservableList::new(),
            groups: ObservableList::new(),
            from_date: Observable::new(DayValue(from_date)),
            to_date: Observable::new(DayValue(from_date)),
            hour_from: Observable::default(),
            hour_to: Observable::new(23),
            selected_list: Observable::new(selected),
            overwrite: Observable::default(),
            keep_manual: Observable::new(true),
            seed_text: Observable::default(),
            show_advanced: Observable::default(),
            is_busy: Observable::default(),
            has_preview: Observable::default(),
            summary: Observable::default(),
            status: Observable::default(),
            has_error: Observable::default(),
            report: Observable::default(),
            report_text: Observable::default(),
            toggle_all_text: Observable::new("Tout déplier".to_owned()),
            progress_done: Observable::default(),
            progress_total: Observable::default(),
            job_fraction: Observable::default(),
            is_tracked: Observable::default(),
            progress_text: Observable::default(),
            is_running: Observable::default(),
            is_uncertain: Observable::default(),
            last_run_text: Observable::default(),
            stop_after_current_day: Cell::default(),
            asked: Cell::default(),
            completed: LocalEvent::new(),
            preview_command: Command::future(this, |vm| async move { vm.compute_preview().await }).when(this, Self::can_preview),
            run_command: Command::future(this, |vm| async move { vm.run().await }).when(this, Self::can_run),
            set_horizon_command: Command::with(this, |vm, days: i64| {
                let last = shift(vm.from_date.get().0, days.clamp(1, 62) - 1);
                vm.to_date.set(DayValue(last));
            }),
            toggle_all_command: Command::new(this, Self::toggle_all),
        });
        let this = &Rc::downgrade(&vm);
        vm.overwrite.changed(this, |vm, _| vm.reclassify());
        vm.keep_manual.changed(this, |vm, _| vm.reclassify());
        vm.from_date.changed(this, |vm, from| {
            if vm.to_date.get() < *from {
                vm.to_date.set(*from);
            }
            vm.invalidate_preview();
        });
        vm.to_date.changed(this, |vm, to| {
            if *to < vm.from_date.get() {
                vm.from_date.set(*to);
            }
            vm.invalidate_preview();
        });
        vm.hour_from.changed(this, |vm, from| {
            if vm.hour_to.get() < *from {
                vm.hour_to.set(*from);
            }
            vm.invalidate_preview();
        });
        vm.hour_to.changed(this, |vm, to| {
            if *to < vm.hour_from.get() {
                vm.hour_from.set(*to);
            }
            vm.invalidate_preview();
        });
        vm.selected_list.changed(this, |vm, _| vm.invalidate_preview());
        vm.progress_text.changed(this, |vm, text| {
            vm.is_running.set(!text.is_empty());
        });
        vm
    }

    fn call<T, F, W>(&self, work: W) -> impl Future<Output = Result<T>> + use<T, F, W>
    where
        T: Send + 'static,
        F: Future<Output = Result<T>> + Send + 'static,
        W: FnOnce(Arc<dyn LogStore>, i32) -> F,
    {
        background(work(self.store.clone(), self.station_id))
    }

    fn set_status(&self, text: impl Into<String>, is_error: bool) {
        self.status.set(text.into());
        self.has_error.set(is_error);
    }

    // ------------------------------------------------------------------ periode

    /// L'apercu montre la liste principale, la generation fait les ecrans d'abord.
    pub fn is_all_lists(&self) -> bool {
        self.selected_list.with(|list| list.0.id == Self::ALL_LISTS_ID)
    }

    fn list_id_for_server(&self) -> i32 {
        if self.is_all_lists() {
            LogListDto::MAIN_ID
        } else {
            self.selected_list.with(|list| list.0.id)
        }
    }

    fn is_whole_day(&self) -> bool {
        self.hour_from.get() == 0 && self.hour_to.get() == 23
    }

    /// « lundi 21 septembre 2026 · de 06:00 à 10:00 · 1 jour, 4 heures ».
    pub fn period_text(&self) -> String {
        let (from, to) = (self.from_date.get().0, self.to_date.get().0);
        let days = if from == to {
            time_text::long_day(from)
        } else {
            let last = format!("{} {}", time_text::short_date(to), to.format("%Y"));
            format!("du {} au {last}", time_text::short_date(from))
        };
        let window = if self.is_whole_day() {
            "toute la journée".to_owned()
        } else {
            format!("de {} à {}", hour_label(self.hour_from.get()), hour_label(self.hour_to.get() + 1))
        };
        let count = self.day_count();
        let s = if count > 1 { "s" } else { "" };
        format!("{days} · {window} · {count} jour{s}, {}", hours(self.hour_count()))
    }

    pub fn day_count(&self) -> usize {
        let days = (self.to_date.get().0 - self.from_date.get().0).num_days() + 1;
        usize::try_from(days).unwrap_or(0)
    }

    pub fn hour_count(&self) -> usize {
        self.day_count() * usize::try_from(self.hour_to.get() - self.hour_from.get() + 1).unwrap_or(0)
    }

    /// Choix enfonce dans le dialogue.
    pub fn horizon_days(&self) -> usize {
        self.day_count()
    }

    /// Le serveur refuserait : l'apercu et la generation restent grises.
    pub fn is_too_long(&self) -> bool {
        self.day_count() > usize::try_from(tracked_generation::MAX_DAYS).unwrap_or(0)
    }

    /// Plages [de, a[ : une par jour quand la plage d'heures n'est pas la journee entiere, sinon une seule.
    pub fn ranges(&self) -> Vec<(DateTime, DateTime)> {
        let (from, to) = (self.from_date.get().0, self.to_date.get().0);
        let at = |date, hour: i32| local_hour_utc(date, u32::try_from(hour).unwrap_or(0), self.zone);
        if self.is_whole_day() {
            return vec![(at(from, 0), at(shift(to, 1), 0))];
        }
        let (first, last) = (self.hour_from.get(), self.hour_to.get());
        let days = from.iter_days().take_while(|day| *day <= to);
        days.map(|day| {
            let end = if last == 23 { at(shift(day, 1), 0) } else { at(day, last + 1) };
            (at(day, first), end)
        })
        .collect()
    }

    // ------------------------------------------------------------------ apercu

    fn invalidate_preview(&self) {
        self.asked.set(self.asked.get() + 1);
        self.has_preview.set(false);
        self.preview.clear();
        self.preview_groups.clear();
        self.summary.set("");
    }

    fn can_preview(&self) -> bool {
        !self.is_busy.get() && self.hour_count() > 0 && !self.is_too_long()
    }

    async fn compute_preview(&self) {
        self.is_busy.set(true);
        let read = self.load_preview().await;
        self.is_uncertain.set(false);
        match read {
            Ok(()) => self.set_status("Aperçu calculé : rien n'est encore écrit", false),
            Err(error) => self.set_status(format!("Aperçu impossible : {error}"), true),
        }
        self.is_busy.set(false);
    }

    async fn load_preview(&self) -> Result<()> {
        loop {
            let asked = self.asked.get();
            let (ranges, list) = (self.ranges(), self.list_id_for_server());
            let read = self
                .call(move |store, station| async move {
                    let mut hours = Vec::new();
                    for (from, to) in ranges {
                        hours.extend(store.preview_generation(station, from, to, list).await?.hours);
                    }
                    Ok(hours)
                })
                .await;
            // La periode a change pendant la lecture : cet apercu ne dirait pas ce que « Générer » ecrira.
            if self.asked.get() != asked {
                if self.is_too_long() {
                    return Ok(());
                }
                continue;
            }
            let mut hours = read?;
            hours.sort_by_key(|h| h.hour_start_utc);
            self.show_preview(hours);
            self.has_preview.set(true);
            return Ok(());
        }
    }

    fn reclassify(&self) {
        let hours: Vec<_> = self.preview.with(|rows| rows.iter().map(|row| row.dto.clone()).collect());
        self.show_preview(hours);
    }

    fn show_preview(&self, hours: Vec<radio_contracts::GenerationPreviewHourDto>) {
        let (overwrite, keep_manual, show_day) = (self.overwrite.get(), self.keep_manual.get(), self.day_count() > 1);
        let row = |dto| Rc::new(GeneratePreviewRowViewModel::new(dto, self.zone, overwrite, keep_manual, show_day));
        let rows: Vec<_> = hours.into_iter().map(row).collect();
        self.preview.replace_all(rows.clone());
        if rows.is_empty() {
            return;
        }
        let of = |action| rows.iter().filter(|r| r.action == action).cloned().collect::<Vec<_>>();
        let groups = GenerateAction::ALL.iter().map(|action| (*action, of(*action)));
        let groups: Vec<_> = groups
            .filter(|(_, rows)| !rows.is_empty())
            .map(|(action, rows)| GeneratePreviewGroupViewModel::new(action, rows))
            .collect();
        self.preview_groups.replace_all(groups);
        let count = |action| rows.iter().filter(|r| r.action == action).count();
        let kept = count(GenerateAction::Keep);
        let holes = rows.iter().filter(|r| r.has_no_clock && r.action.is_written()).count();
        let mut summary = format!(
            "{} heures : {} à générer, {} à régénérer, {kept} conservée{}, {} déjà dans la playlist",
            rows.len(),
            count(GenerateAction::Generate),
            count(GenerateAction::Overwrite),
            if kept > 1 { "s" } else { "" },
            count(GenerateAction::Locked)
        );
        if holes > 0 {
            summary += &format!(" · {holes} sans horloge dans la grille");
        }
        if self.is_all_lists() {
            summary += " · liste principale : les écrans sont générés d'abord, leur place est réservée";
        }
        self.summary.set(summary);
    }

    pub fn count_of(&self, action: GenerateAction) -> usize {
        self.preview.with(|rows| rows.iter().filter(|r| r.action == action).count())
    }

    /// « Régénérer 13 heures », « Générer 3 heures, en régénérer 13 », « Rien à générer ».
    pub fn run_text(&self) -> String {
        if !self.has_preview.get() {
            return "Générer".to_owned();
        }
        match (self.count_of(GenerateAction::Generate), self.count_of(GenerateAction::Overwrite)) {
            (0, 0) => "Rien à générer".to_owned(),
            (0, over) => format!("Régénérer {}", hours(over)),
            (new, 0) => format!("Générer {}", hours(new)),
            (new, over) => format!("Générer {}, en régénérer {over}", hours(new)),
        }
    }

    /// Ce qui s'ecrit a la place de l'apercu quand il n'y en a pas.
    pub fn preview_state_text(&self) -> &'static str {
        if self.has_preview.get() {
            ""
        } else if self.is_too_long() {
            tracked_generation::TOO_LONG
        } else if self.has_report() {
            "Heures écrites : le rapport est à droite. Recalculez l'aperçu (F5) pour une autre période."
        } else {
            "Aperçu à calculer (F5) : rien n'est écrit avant."
        }
    }

    // ------------------------------------------------------------------ rapport

    pub fn has_report(&self) -> bool {
        self.report.with(Option::is_some)
    }

    pub fn report(&self) -> Option<Rc<GenerationReportDto>> {
        self.report.get()
    }

    pub fn has_conflicts(&self) -> bool {
        self.report.with(|report| report.as_ref().is_some_and(|r| !r.conflicts.is_empty()))
    }

    pub fn has_no_conflicts(&self) -> bool {
        self.report.with(|report| report.as_ref().is_some_and(|r| r.conflicts.is_empty()))
    }

    /// A corriger d'abord, puis par heure. Un groupe a corriger ou court est deplie d'office ; un long groupe a verifier reste replie.
    pub fn show_conflicts(&self, conflicts: &[ScheduleConflictDto]) {
        let mut ordered = conflicts.to_vec();
        ordered.sort_by_key(|c| {
            (
                std::cmp::Reverse(c.severity.value()),
                c.hour_start_utc,
                c.position.unwrap_or(i32::MAX),
            )
        });
        let rows: Vec<_> = ordered
            .into_iter()
            .map(|c| GenerateConflictRowViewModel::new(c, self.zone))
            .collect();
        let mut by_kind: IndexMap<(ScheduleConflictKind, i32), Vec<Rc<GenerateConflictRowViewModel>>> = IndexMap::new();
        for row in &rows {
            let key = (row.row.dto.kind, row.row.dto.severity.value());
            by_kind.entry(key).or_default().push(row.clone());
        }
        let mut groups: Vec<_> = by_kind
            .into_iter()
            .map(|((kind, _), rows)| {
                let severity = rows[0].row.dto.severity;
                let is_expanded = severity == ConflictSeverity::Error || rows.len() <= 3;
                GenerateConflictGroupViewModel::new(kind, severity, rows, is_expanded)
            })
            .collect();
        groups.sort_by_cached_key(|g| {
            (
                std::cmp::Reverse(g.severity.value()),
                std::cmp::Reverse(g.rows.len()),
                TextKey::new(&g.label),
            )
        });
        self.conflicts.replace_all(rows);
        self.groups.replace_all(groups);
        self.update_toggle_all_text();
    }

    /// Deplie tous les groupes, ou les replie tous s'ils le sont deja.
    fn toggle_all(&self) {
        let groups = self.groups.to_vec();
        let expand = groups.iter().any(|g| !g.is_expanded.get());
        for group in groups {
            group.is_expanded.set(expand);
        }
        self.update_toggle_all_text();
    }

    fn update_toggle_all_text(&self) {
        let is_all = self
            .groups
            .with(|groups| !groups.is_empty() && groups.iter().all(|g| g.is_expanded.get()));
        self.toggle_all_text.set(if is_all { "Tout replier" } else { "Tout déplier" });
    }

    // ------------------------------------------------------------------ avancement

    pub fn progress_fraction(&self) -> f64 {
        match self.progress_total.get() {
            0 => 0.0,
            total => ((self.progress_done.get() as f64 + self.job_fraction.get()) / total as f64).clamp(0.0, 1.0),
        }
    }

    /// Une seule plage sans suivi du serveur : barre animee.
    pub fn is_progress_indeterminate(&self) -> bool {
        !self.is_tracked.get() && self.progress_total.get() <= 1
    }

    pub fn has_last_run(&self) -> bool {
        self.last_run_text.with(|text| !text.is_empty())
    }
}

impl std::fmt::Debug for GenerateViewModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "GenerateViewModel({})", self.period_text())
    }
}
