//! Programmation › LOG : une journee, ses heures (generees ou non, planifiees ou chargees), ses lignes groupees par heure, les conflits de l'heure choisie, et les
//! gestes sur une ligne, une heure ou la journee. Les heures sont dans le fuseau de la station.
//!
//! Une journee se relit souvent (synchronisation, fin d'une generation, geste) : les lignes sont refaites, la selection est gardee par numero de ligne.

mod entry;
mod free_hour;
mod generation;
mod hour;
mod lines;
pub(super) mod loading;
mod media_insert;
mod screens;
mod selection;
mod voice;

use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    rc::{Rc, Weak},
    sync::Arc,
};

use chrono::NaiveDate;
pub use entry::LogEntryViewModel;
pub use hour::{LogHourViewModel, ScreenConflicts};
pub use media_insert::{LogMediaInsertOutcome, LogMediaPlace};
use radio_client_core::{Result, log_store::LogStore};
use radio_contracts::{DateTime, LogHourDto, LogListDto, ScheduleConflictDto, TimeZone, permission_catalog, schedule_conflict_text, text};
use radio_ui::{
    bindable,
    model::{Command, Observable, ObservableList, Trigger},
};
pub use voice::{LogVoicePlacement, LogVoiceTrackOpener, LogVoiceTrackRequest, VoiceTrackReply};

use super::{ConflictRow, GenerateViewModel, MediaInsertTarget, time_text};
use crate::{
    abstractions::{LocalEvent, background},
    services::DialogService,
};

pub type Hour = Rc<LogHourViewModel>;
pub type Entry = Rc<LogEntryViewModel>;

/// Une liste du log (la principale, un ecran pub) dans le selecteur.
#[derive(Debug, Clone, PartialEq)]
pub struct LogListItem(pub LogListDto);

bindable!(record LogListItem: LogListDto { fn code, fn name });

impl LogListItem {
    pub fn code(&self) -> &str {
        &self.0.code
    }

    pub fn name(&self) -> &str {
        &self.0.name
    }
}

/// Conflit de l'heure affichee ; un clic mene a sa ligne.
#[derive(Debug)]
pub struct LogConflictViewModel {
    pub row: ConflictRow,
}

bindable!(LogConflictViewModel { ..row });

impl LogConflictViewModel {
    pub fn new(dto: ScheduleConflictDto) -> Rc<Self> {
        let mut row = ConflictRow::new(dto);
        if row.dto.detail.as_deref() == Some(LogHourViewModel::UNREAD_SCREEN_DETAIL) {
            row.label = "Écran non lu".to_owned();
        }
        Rc::new(Self { row })
    }
}

pub struct LogEditorViewModel {
    this: Weak<Self>,
    store: Arc<dyn LogStore>,
    dialogs: Rc<dyn DialogService>,
    station_id: i32,
    zone: TimeZone,
    utc_now: Rc<dyn Fn() -> DateTime>,
    pub station_label: String,

    pub lists: ObservableList<Rc<LogListItem>>,
    pub selected_list: Observable<Option<Rc<LogListItem>>>,
    /// Les listes changent sous le selecteur : ce n'est pas un choix de l'operateur.
    loading_lists: Cell<bool>,

    pub date: Observable<NaiveDate>,
    pub hours: ObservableList<Hour>,
    /// Lignes de l'heure choisie : les gestes portent sur elles.
    pub entries: ObservableList<Entry>,
    /// Toutes les lignes de la journee, heure par heure.
    pub day_entries: ObservableList<Entry>,
    pub conflicts: ObservableList<Rc<LogConflictViewModel>>,
    pub selected_hour: Observable<Option<Hour>>,
    shown_hour: RefCell<Option<Hour>>,
    pub selected_entry: Observable<Option<Entry>>,
    /// Conflit choisi dans la liste : sa ligne est choisie.
    pub selected_conflict: Observable<Option<Rc<LogConflictViewModel>>>,
    /// En-tete d'ecran choisi : la premiere ligne de son bloc.
    pub selected_screen: Observable<Option<Entry>>,
    pub status: Observable<String>,
    pub has_error: Observable<bool>,
    pub is_busy: Observable<bool>,
    pub day_summary: Observable<String>,
    /// « n éléments · total 1:01:20 » de l'heure affichee.
    pub hour_summary: Observable<String>,
    pub has_no_generated_hour: Observable<bool>,
    /// Numero de la derniere lecture demandee : une reponse en retard ne remplace pas la journee affichee.
    reading: Cell<u64>,
    /// Liste sur laquelle porte l'operation en cours.
    working_list: Cell<i32>,

    /// Lignes choisies, par numero.
    marked: Observable<HashSet<i64>>,
    anchor: Cell<Option<i64>>,
    current: Cell<Option<i64>>,
    extending: Cell<bool>,
    /// La selection a change : la vue marque les lignes.
    pub marks_changed: LocalEvent<()>,

    /// Droit « Générer » du compte ; pose par l'ecran.
    pub can_generate: Observable<bool>,
    /// Droit de charger les heures dans la playlist d'antenne, ou entre la suite regeneree d'une heure.
    pub can_load_hours: Observable<bool>,
    generate: RefCell<Option<Rc<GenerateViewModel>>>,
    /// Le dialogue « Régénérer… » s'ouvre sur ce ViewModel.
    pub generate_requested: LocalEvent<Rc<GenerateViewModel>>,
    /// Premiere heure du lendemain, lue quand la derniere heure du jour est libre : le bandeau dit ce qu'elle deviendra.
    after_day: Observable<Option<Rc<LogHourDto>>>,
    /// Liste d'un ecran affichee : heures principales deja chargees, ou l'ecran ne se retire plus d'ici.
    main_loaded: Observable<HashSet<DateTime>>,
    voice_tracks: RefCell<Option<Rc<dyn LogVoiceTrackOpener>>>,
    voice_tracks_changed: Trigger,
    /// Volet de la mediatheque deplie (Ctrl+M).
    pub is_media_open: Observable<bool>,
    hour_target: Rc<dyn MediaInsertTarget>,

    pub previous_day_command: Command,
    pub next_day_command: Command,
    pub today_command: Command,
    pub refresh_command: Command,
    pub previous_hour_command: Command,
    pub next_hour_command: Command,
    pub go_to_now_command: Command,
    pub open_generate_command: Command,
    pub generate_day_command: Command,
    pub regenerate_hour_command: Command,
    pub reload_hour_command: Command,
    pub toggle_free_hour_command: Command,
    pub remove_screen_from_hour_command: Command,
    pub remove_this_screen_command: Command,
    pub export_hour_command: Command,
    pub import_hour_command: Command,
    pub replace_selected_command: Command,
    pub remove_selected_command: Command,
    pub move_up_command: Command,
    pub move_down_command: Command,
    pub extend_selection_command: Command,
    pub select_all_in_hour_command: Command,
    pub voice_track_before_command: Command,
    pub voice_track_after_command: Command,
    pub voice_track_over_command: Command,
    pub remove_overlay_command: Command,
    pub record_slot_command: Command,
    pub clear_slot_command: Command,
}

bindable!(LogEditorViewModel {
    station_label,
    lists,
    selected_list,
    fn has_several_lists,
    hours,
    conflicts,
    selected_hour,
    selected_entry,
    status,
    has_error,
    is_busy,
    day_summary,
    hour_summary,
    fn date_text,
    fn hour_title,
    fn has_no_conflicts,
    fn selected_hour_hint,
    fn has_selected_hour_hint,
    fn selected_screen_hint,
    fn selected_entry_block,
    is_media_open,
    fn regenerate_hour_label,
    fn regenerate_hour_hint,
    fn show_reload_hour,
    fn reload_hour_hint,
    fn show_free_hour_gestures,
    fn show_remove_this_screen,
    fn free_hour_label,
    fn free_hour_hint,
    fn free_hour_banner,
    fn has_free_hour_banner,
    fn is_slot_selected,
    fn record_slot_label,
    fn remove_label,
    fn remove_hint,
    fn move_up_label,
    fn move_down_label,
    fn move_hint,
    previous_day_command,
    next_day_command,
    today_command,
    refresh_command,
    previous_hour_command,
    next_hour_command,
    go_to_now_command,
    open_generate_command,
    generate_day_command,
    regenerate_hour_command,
    reload_hour_command,
    toggle_free_hour_command,
    remove_screen_from_hour_command,
    remove_this_screen_command,
    export_hour_command,
    import_hour_command,
    replace_selected_command,
    remove_selected_command,
    move_up_command,
    move_down_command,
    voice_track_before_command,
    voice_track_after_command,
    voice_track_over_command,
    remove_overlay_command,
    record_slot_command,
    clear_slot_command
});

impl LogEditorViewModel {
    pub fn new(
        store: Arc<dyn LogStore>,
        dialogs: Rc<dyn DialogService>,
        station_id: i32,
        station_label: &str,
        zone: TimeZone,
        utc_now: Rc<dyn Fn() -> DateTime>,
    ) -> Rc<Self> {
        let today = utc_now().in_zone(zone).date();
        let vm = Rc::new_cyclic(|this: &Weak<Self>| Self {
            this: this.clone(),
            store,
            dialogs,
            station_id,
            zone,
            utc_now,
            station_label: station_label.to_owned(),
            lists: ObservableList::new(),
            selected_list: Observable::default(),
            loading_lists: Cell::default(),
            date: Observable::new(today),
            hours: ObservableList::new(),
            entries: ObservableList::new(),
            day_entries: ObservableList::new(),
            conflicts: ObservableList::new(),
            selected_hour: Observable::default(),
            shown_hour: RefCell::default(),
            selected_entry: Observable::default(),
            selected_conflict: Observable::default(),
            selected_screen: Observable::default(),
            status: Observable::default(),
            has_error: Observable::default(),
            is_busy: Observable::default(),
            day_summary: Observable::default(),
            hour_summary: Observable::default(),
            has_no_generated_hour: Observable::default(),
            reading: Cell::default(),
            working_list: Cell::default(),
            marked: Observable::default(),
            anchor: Cell::default(),
            current: Cell::default(),
            extending: Cell::default(),
            marks_changed: LocalEvent::new(),
            can_generate: Observable::new(true),
            can_load_hours: Observable::new(true),
            generate: RefCell::default(),
            generate_requested: LocalEvent::new(),
            after_day: Observable::default(),
            main_loaded: Observable::default(),
            voice_tracks: RefCell::default(),
            voice_tracks_changed: Trigger::default(),
            is_media_open: Observable::default(),
            hour_target: Rc::new(lines::HourTarget(this.clone())),
            previous_day_command: Command::future(this, |vm| async move { vm.step_day(-1).await }),
            next_day_command: Command::future(this, |vm| async move { vm.step_day(1).await }),
            today_command: Command::future(this, |vm| async move { vm.go_today().await }),
            refresh_command: Command::future(this, |vm| async move {
                vm.load(None).await;
            }),
            previous_hour_command: Command::future(this, |vm| async move { vm.previous_hour().await }),
            next_hour_command: Command::future(this, |vm| async move { vm.next_hour().await }),
            go_to_now_command: Command::future(this, |vm| async move { vm.go_to_now().await }),
            open_generate_command: Command::new(this, Self::open_generate),
            generate_day_command: Command::future(this, |vm| async move { vm.generate_day().await }),
            regenerate_hour_command: Command::future(this, |vm| async move { vm.regenerate_hour().await })
                .when(this, Self::can_regenerate_hour),
            reload_hour_command: Command::future(this, |vm| async move { vm.reload_hour().await }).when(this, Self::can_reload_hour),
            toggle_free_hour_command: Command::future(this, |vm| async move { vm.toggle_free_hour().await })
                .when(this, Self::can_toggle_free_hour),
            remove_screen_from_hour_command: Command::future_with(this, |vm, first: Option<Entry>| async move {
                vm.remove_screen_from_hour(first).await;
            })
            .when_with(this, |vm, first: Option<Entry>| vm.can_remove_screen_from_hour(first.as_deref())),
            remove_this_screen_command: Command::future(this, |vm| async move { vm.remove_this_screen().await })
                .when(this, Self::can_remove_this_screen),
            export_hour_command: Command::future_with(this, |vm, format: Option<String>| async move {
                vm.export_hour(format.as_deref()).await;
            })
            .when(this, Self::can_export),
            import_hour_command: Command::future(this, |vm| async move { vm.import_hour().await }).when(this, Self::can_import),
            replace_selected_command: Command::future(this, |vm| async move { vm.replace_selected().await })
                .when(this, Self::can_edit_entry),
            remove_selected_command: Command::future(this, |vm| async move { vm.remove_selected().await })
                .when(this, Self::can_remove_selection),
            move_up_command: Command::future(this, |vm| async move { vm.move_by(-1).await }).when(this, |vm| vm.can_move(-1)),
            move_down_command: Command::future(this, |vm| async move { vm.move_by(1).await }).when(this, |vm| vm.can_move(1)),
            extend_selection_command: Command::with(this, |vm, delta: i32| vm.extend_selection(delta)),
            select_all_in_hour_command: Command::new(this, Self::select_all_in_hour),
            voice_track_before_command: voice::free_voice(this, LogVoicePlacement::Before),
            voice_track_after_command: voice::free_voice(this, LogVoicePlacement::After),
            voice_track_over_command: voice::free_voice(this, LogVoicePlacement::Over),
            remove_overlay_command: Command::future_with(this, |vm, entry| async move { vm.remove_overlay(entry).await })
                .when_with(this, Self::can_remove_overlay),
            record_slot_command: Command::with(this, Self::record_slot).when_with(this, Self::can_record_slot),
            clear_slot_command: Command::future_with(this, |vm, entry| async move { vm.clear_slot(entry).await })
                .when_with(this, Self::can_clear_slot),
        });
        let this = &vm.this;
        vm.selected_list.changed(this, |vm, list| {
            if list.is_some() && !vm.loading_lists.get() {
                vm.selected_hour.set(None);
                vm.start_loading(None);
            }
        });
        vm.selected_hour.changed(this, |vm, hour| vm.on_hour_selected(hour.as_ref()));
        vm.selected_entry.changed(this, |vm, entry| vm.on_entry_selected(entry.as_ref()));
        vm.selected_conflict.changed(this, |vm, conflict| {
            if let Some(conflict) = conflict {
                vm.select_conflict(conflict);
            }
        });
        vm.is_busy.changed(this, |vm, is_busy| {
            if !is_busy {
                vm.reconcile_after_reread();
            }
        });
        vm
    }

    pub fn zone(&self) -> TimeZone {
        self.zone
    }

    pub fn store(&self) -> &Arc<dyn LogStore> {
        &self.store
    }

    pub(super) fn now(&self) -> DateTime {
        (self.utc_now)()
    }

    /// Un appel au magasin, hors du fil de l'interface.
    fn call<T, F, W>(&self, work: W) -> impl Future<Output = Result<T>> + use<T, F, W>
    where
        T: Send + 'static,
        F: Future<Output = Result<T>> + Send + 'static,
        W: FnOnce(Arc<dyn LogStore>, i32) -> F,
    {
        background(work(self.store.clone(), self.station_id))
    }

    /// Une operation a la fois ; un refus s'ecrit dans la barre d'etat.
    async fn run(&self, operation: impl Future<Output = Result<()>>) {
        if self.is_busy.get() {
            return;
        }
        self.working_list.set(self.list_id());
        self.is_busy.set(true);
        if let Err(error) = operation.await {
            self.set_status(error.to_string(), true);
        }
        self.is_busy.set(false);
    }

    pub fn set_status(&self, text: impl Into<String>, is_error: bool) {
        self.status.set(text.into());
        self.has_error.set(is_error);
    }

    // ------------------------------------------------------------------ textes de la journee

    pub fn list_id(&self) -> i32 {
        self.selected_list
            .with(|list| list.as_ref().map_or(LogListDto::MAIN_ID, |list| list.0.id))
    }

    fn is_main_list(&self) -> bool {
        self.list_id() == LogListDto::MAIN_ID
    }

    pub fn list_name(&self) -> String {
        self.selected_list
            .with(|list| list.as_ref().map_or("Liste principale".to_owned(), |list| list.0.name.clone()))
    }

    /// Avec une seule liste, le selecteur est masque.
    pub fn has_several_lists(&self) -> bool {
        self.lists.len() > 1
    }

    /// « lundi 21 septembre 2026 ».
    pub fn date_text(&self) -> String {
        time_text::long_day(self.date.get())
    }

    /// « Heure 12:00 · Standard musique + habillage ».
    pub fn hour_title(&self) -> String {
        match self.selected_hour.get() {
            None => "Aucune heure choisie".to_owned(),
            Some(h) if h.is_generated() => format!("Heure {} · {}", h.label, h.clock_name.get()),
            Some(h) => format!("Heure {}", h.label),
        }
    }

    /// Heure generee sans aucun conflit : la vue l'ecrit en toutes lettres.
    pub fn has_no_conflicts(&self) -> bool {
        self.conflicts.is_empty() && self.selected_hour.get().is_some_and(|h| h.is_generated())
    }

    /// Rappel sous la barre de la liste : heure chargee, ou non generee ; vide sinon.
    pub fn selected_hour_hint(&self) -> String {
        let Some(h) = self.selected_hour.get() else {
            return String::new();
        };
        let regenerates = self.store.regenerates_loaded_hours();
        if h.is_loaded() && h.loaded_editable.get() {
            if h.is_log_changed.get() {
                return "Heure chargée, LOG modifié : la playlist d'antenne passe telle qu'elle était chargée. « Recharger l'heure » y applique le LOG ; ce qui joue, ce qui est préchargé et ce qui part bientôt ne bougent pas.".to_owned();
            }
            let regenerate = if regenerates {
                " ; « Régénérer la suite » tire à nouveau ce qui reste à venir"
            } else {
                ""
            };
            format!(
                "Heure chargée : son LOG se modifie ici, la playlist d'antenne ne change pas avant « Recharger l'heure »{regenerate}. Les lignes déjà passées et les voix ne se modifient plus."
            )
        } else if h.is_loaded() && self.is_loaded_hour_selected() && regenerates {
            "Heure chargée dans la playlist : ses lignes se modifient dans la playlist d'antenne ; « Régénérer la suite » tire à nouveau ce qui reste à venir (ce qui joue et les retouches à la main ne bougent pas).".to_owned()
        } else if h.is_loaded() {
            "Heure chargée dans la playlist : lecture seule ici, elle se modifie dans la playlist d'antenne.".to_owned()
        } else if !h.is_generated() {
            format!(
                "Heure {} non générée : la génération automatique du serveur prépare chaque nuit les jours à venir ; « Régénérer… » la produit maintenant.",
                h.label
            )
        } else {
            String::new()
        }
    }

    pub fn has_selected_hour_hint(&self) -> bool {
        !self.selected_hour_hint().is_empty()
    }

    fn refresh_summary(&self) {
        let generated: Vec<Hour> = self
            .hours
            .with(|hours| hours.iter().filter(|h| h.is_generated()).cloned().collect());
        let errors = generated.iter().map(|h| h.errors.get()).sum();
        let warnings = generated.iter().map(|h| h.warnings.get()).sum();
        let entries = generated.iter().map(|h| h.count.get()).sum();
        self.day_summary.set(if generated.is_empty() {
            "Aucune heure générée pour cette journée".to_owned()
        } else {
            Self::day_summary_text(generated.len(), self.hours.len(), entries, errors, warnings)
        });
        self.has_no_generated_hour.set(generated.is_empty());
    }

    /// « 2/24 heures · 6 éléments · 1 à corriger · 1 à vérifier ».
    pub fn day_summary_text(generated: usize, total: usize, entries: usize, errors: i32, warnings: i32) -> String {
        let counts = schedule_conflict_text::counts(errors, warnings);
        let counts = if counts.is_empty() { "rien à corriger" } else { &counts };
        format!("{generated}/{total} heures · {entries} élément{} · {counts}", plural(entries))
    }
}

/// « s » au pluriel.
fn plural(n: usize) -> &'static str {
    if n > 1 { "s" } else { "" }
}

fn capitalize(phrase: &str) -> String {
    let mut chars = phrase.chars();
    chars
        .next()
        .map_or(String::new(), |first| text::upper_char(first).to_string() + chars.as_str())
}

fn no_right(permission: &str) -> String {
    format!(
        "Votre compte n'a pas le droit « {} » sur cette station",
        permission_catalog::label_of(permission)
    )
}

fn is_same(a: Option<&Entry>, b: Option<&Entry>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => Rc::ptr_eq(a, b),
        _ => false,
    }
}

impl std::fmt::Debug for LogEditorViewModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "LogEditorViewModel({}, {})", self.station_label, self.date.get())
    }
}
