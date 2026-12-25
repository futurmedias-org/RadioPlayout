//! Programmation › VOICE TRACK (contrat 1.13) : les voix a preparer a l'avance, sur un a sept jours, groupees par heure.
//!
//! Une voix s'enregistre entre ce qui la precede et ce qui la suit, ou se refait depuis les marqueurs d'avant la prise ; « Enregistrer la suite » les enchaine.
//! L'animateur enregistre et vide, l'observateur lit.

mod rows;

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    fmt,
    rc::{Rc, Weak},
    sync::Arc,
};

use chrono::{Datelike, NaiveDate};
use radio_client_core::{Error, Result, cue_store::CueAudition, log_store::LogStore};
use radio_contracts::{
    DateTime, LogHourDto, TimeZone, VoiceTrackScheduleDto, VoiceTrackScheduleHourDto, VoiceTrackScheduleItemDto, VoiceTrackScheduleKind,
    VoiceTrackScheduleState, perm, permission_catalog,
};
use radio_ui::{
    bindable,
    model::{Command, Observable, ObservableList, Trigger},
    value::Value,
};
pub use rows::{VoiceTrackDayRow, VoiceTrackHourRow, VoiceTrackItemRow, VoiceTrackRow};

use super::VoiceTrackChain;
use crate::{
    abstractions::{Answer, LocalEvent, background, blocking, start},
    local_time::in_zone,
    services::{ConfirmRequest, DialogService, UiClock},
    shortcuts::shortcut_catalog as catalog,
    view_models::{ListenVolumeViewModel, VoiceTrackReply, local_hour_utc, shift, time_text},
};

type Item = Rc<VoiceTrackItemRow>;

/// Une periode proposee (« 1 jour » a « 7 jours »).
#[derive(Debug)]
pub struct VoiceTrackPeriod {
    pub days: i32,
    pub label: String,
}

bindable!(VoiceTrackPeriod { days, label });

/// Ce qu'il faut enregistrer.
#[derive(Debug, Clone)]
pub enum VoiceRecordingTarget {
    One {
        item: Box<VoiceTrackScheduleItemDto>,
        hour_label: String,
    },
    /// Une voix apres l'autre.
    Chain(Rc<VoiceTrackChain>),
}

/// Recoit une phrase de la barre d'etat.
pub type TextReceiver = Rc<dyn Fn(&str)>;

/// Demande d'enregistrement d'emplacements, depuis cette page ou depuis le LOG.
#[derive(Clone)]
pub struct VoiceSlotRecording {
    pub target: VoiceRecordingTarget,
    /// `applied` a chaque voix validee ; `failed` quand rien ne s'ouvre.
    pub reply: VoiceTrackReply,
    /// Bilan d'une suite (« 11 voix enregistrées, 1 passée »).
    pub finished: Option<TextReceiver>,
}

impl fmt::Debug for VoiceSlotRecording {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "VoiceSlotRecording({:?})", self.target)
    }
}

/// Ouvre l'enregistreur. Faux : il est resté fermé.
pub type SlotRecorder = Rc<dyn Fn(VoiceSlotRecording) -> Answer<bool>>;
/// Fichier d'une voix, lisible depuis ce poste.
pub type VoiceFileResolver = Rc<dyn Fn(VoiceTrackScheduleItemDto) -> Answer<Option<String>>>;

pub type VoiceReceiver = Rc<dyn Fn(&VoiceTrackScheduleItemDto)>;

/// Ce que la page recoit de l'ecran.
pub struct VoiceTrackPageOptions {
    pub store: Arc<dyn LogStore>,
    pub dialogs: Rc<dyn DialogService>,
    pub station_id: i32,
    /// Droit « voix.enregistrer » : le compte enregistre et vide ; sinon il lit.
    pub can_record: bool,
    pub zone: TimeZone,
    pub utc_now: Rc<dyn Fn() -> DateTime>,
    pub clock: Option<Rc<dyn UiClock>>,
    /// Pre-ecoute du poste, sur le bus casque.
    pub audition: Option<Arc<dyn CueAudition>>,
    pub listen_volume: Option<Rc<ListenVolumeViewModel>>,
    pub resolve_voice_file: Option<VoiceFileResolver>,
    /// `None` : le LOG n'est pas visible de ce compte.
    pub open_in_log: Option<VoiceReceiver>,
}

pub struct VoiceTrackPageViewModel {
    this: Weak<Self>,
    options: VoiceTrackPageOptions,
    clock_names: RefCell<HashMap<DateTime, String>>,
    recorder: RefCell<Option<SlotRecorder>>,
    recorder_changed: Trigger,

    pub date: Observable<NaiveDate>,
    pub periods: Vec<Rc<VoiceTrackPeriod>>,
    pub period: Observable<Rc<VoiceTrackPeriod>>,
    loaded: Cell<bool>,
    /// Numero de la derniere lecture demandee : une reponse en retard est ignoree.
    reading: Cell<u64>,
    pub is_busy: Observable<bool>,
    pub error_text: Observable<String>,
    pub status: Observable<String>,
    pub has_error: Observable<bool>,
    schedule: Observable<Option<Rc<VoiceTrackScheduleDto>>>,
    pub rows: ObservableList<VoiceTrackRow>,
    /// « seulement à enregistrer ».
    pub only_to_record: Observable<bool>,
    pub selected_row: Observable<Option<VoiceTrackRow>>,
    marked: RefCell<Option<Item>>,
    /// Voix en cours d'ecoute au casque.
    pub listening_row: Observable<Option<Item>>,
    /// Change a chaque arret : un fichier qui arrive trop tard ne joue pas.
    listening: Cell<u64>,

    /// Une voix vient d'etre enregistree ou videe : l'heure modifiee.
    pub hour_changed: LocalEvent<LogHourDto>,
    /// La liste a ete refaite : la vue ramene la voix choisie a l'ecran.
    pub rows_rebuilt: LocalEvent<()>,

    pub previous_day_command: Command,
    pub next_day_command: Command,
    pub go_today_command: Command,
    pub go_tomorrow_command: Command,
    pub refresh_command: Command,
    pub record_command: Command,
    pub record_next_command: Command,
    pub clear_command: Command,
    pub listen_command: Command,
    pub open_in_log_command: Command,
}

bindable!(VoiceTrackPageViewModel {
    fn can_open_log,
    fn shows_role_hint,
    fn role_hint,
    fn listen_volume,
    fn date_text,
    fn is_today,
    fn is_tomorrow,
    periods,
    period,
    is_busy,
    error_text,
    status,
    has_error,
    rows,
    only_to_record,
    selected_row,
    fn selected_item,
    fn to_record,
    fn totals_text,
    fn totals_detail,
    fn show_loading,
    fn show_error,
    fn show_empty,
    fn show_all_done,
    fn empty_message,
    fn selected_text,
    fn record_label,
    fn action_hint,
    fn has_action_hint,
    fn has_chain,
    listening_row,
    fn is_listening,
    fn listen_label,
    previous_day_command,
    next_day_command,
    go_today_command,
    go_tomorrow_command,
    refresh_command,
    record_command,
    record_next_command,
    clear_command,
    listen_command,
    open_in_log_command
});

impl fmt::Debug for VoiceTrackPageViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "VoiceTrackPageViewModel({})", self.date.get())
    }
}

/// « 12 à enregistrer · 3 enregistrées ».
fn counts_text(to_record: i32, recorded: i32) -> String {
    match recorded {
        1 => format!("{to_record} à enregistrer · 1 enregistrée"),
        n => format!("{to_record} à enregistrer · {n} enregistrées"),
    }
}

/// « mardi 3 novembre ».
fn day_and_month(date: NaiveDate) -> String {
    let day = time_text::long_day(date);
    day.rsplit_once(' ').map_or(day.clone(), |(day, _)| day.to_owned())
}

fn is_open_slot(item: &VoiceTrackScheduleItemDto) -> bool {
    item.kind == VoiceTrackScheduleKind::Slot && item.state == VoiceTrackScheduleState::ToRecord && item.editable
}

impl VoiceTrackPageViewModel {
    pub fn new(options: VoiceTrackPageOptions) -> Rc<Self> {
        let today = (options.utc_now)().in_zone(options.zone).date();
        let period = |days| {
            let label = if days == 1 { "1 jour".to_owned() } else { format!("{days} jours") };
            Rc::new(VoiceTrackPeriod { days, label })
        };
        let periods: Vec<_> = (1..=7).map(period).collect();
        let page = Rc::new_cyclic(|this: &Weak<Self>| Self {
            this: this.clone(),
            clock_names: RefCell::default(),
            recorder: RefCell::default(),
            recorder_changed: Trigger::default(),
            date: Observable::new(today),
            period: Observable::new(periods[0].clone()),
            periods,
            loaded: Cell::default(),
            reading: Cell::default(),
            is_busy: Observable::default(),
            error_text: Observable::default(),
            status: Observable::default(),
            has_error: Observable::default(),
            schedule: Observable::default(),
            rows: ObservableList::new(),
            only_to_record: Observable::default(),
            selected_row: Observable::default(),
            marked: RefCell::default(),
            listening_row: Observable::default(),
            listening: Cell::default(),
            hour_changed: LocalEvent::new(),
            rows_rebuilt: LocalEvent::new(),
            previous_day_command: Command::future(this, |page: Rc<Self>| async move { page.go_to(shift(page.date.get(), -1)).await }),
            next_day_command: Command::future(this, |page: Rc<Self>| async move { page.go_to(shift(page.date.get(), 1)).await }),
            go_today_command: Command::future(this, |page: Rc<Self>| async move { page.go_to(page.today()).await }),
            go_tomorrow_command: Command::future(this, |page: Rc<Self>| async move { page.go_to(shift(page.today(), 1)).await }),
            refresh_command: Command::future(this, |page: Rc<Self>| async move { page.load(None).await }),
            record_command: Command::future_with(this, |page: Rc<Self>, row| async move { page.record(row).await })
                .when_with(this, Self::can_record),
            record_next_command: Command::future(this, |page: Rc<Self>| async move { page.record_next().await })
                .when(this, Self::can_record_next),
            clear_command: Command::future_with(this, |page: Rc<Self>, row| async move { page.clear(row).await })
                .when_with(this, Self::can_clear),
            listen_command: Command::future_with(this, |page: Rc<Self>, row| async move { page.listen(row).await })
                .when_with(this, Self::can_listen),
            open_in_log_command: Command::with(this, |page: &Self, row| {
                if let Some((item, open)) = page.target(row).zip(page.options.open_in_log.as_ref()) {
                    open(&item.dto);
                }
            })
            .when_with(this, |page, row| page.can_open_log() && page.target(row).is_some()),
            options,
        });
        let this = &page.this;
        page.period.changed(this, |page, _| {
            if page.loaded.get() {
                page.start_loading(None);
            }
        });
        page.only_to_record.changed(this, |page, _| page.rebuild());
        page.selected_row.changed(this, |page, row| page.mark(row.as_ref()));
        if let Some(clock) = &page.options.clock {
            clock.tick().on(this, |page, _| {
                let is_over = || page.options.audition.as_ref().is_some_and(|audition| !audition.is_playing());
                if page.is_listening() && is_over() {
                    page.stop_listening();
                }
            });
        }
        page
    }

    // ---- ce que le compte et le poste permettent

    pub fn can_open_log(&self) -> bool {
        self.options.open_in_log.is_some()
    }

    pub fn shows_role_hint(&self) -> bool {
        !self.options.can_record
    }

    pub fn role_hint(&self) -> String {
        let right = permission_catalog::label_of(perm::VOIX_ENREGISTRER);
        format!("La liste se lit : enregistrer et vider demandent le droit « {right} ».")
    }

    pub fn listen_volume(&self) -> Option<Rc<ListenVolumeViewModel>> {
        self.options.listen_volume.clone()
    }

    /// Enregistreur du poste ; `None` : « Enregistrer » est grise.
    pub fn set_recorder(&self, recorder: Option<SlotRecorder>) {
        self.recorder.replace(recorder);
        self.recorder_changed.raise();
    }

    fn recorder(&self) -> Option<SlotRecorder> {
        self.recorder_changed.track();
        self.recorder.borrow().clone()
    }

    // ---- periode

    fn today(&self) -> NaiveDate {
        (self.options.utc_now)().in_zone(self.options.zone).date()
    }

    pub fn days(&self) -> i32 {
        self.period.with(|period| period.days)
    }

    pub fn is_today(&self) -> bool {
        self.date.get() == self.today()
    }

    pub fn is_tomorrow(&self) -> bool {
        self.date.get() == shift(self.today(), 1)
    }

    /// « lundi 2 novembre 2026 », « du lundi 2 au mercredi 4 novembre 2026 ».
    pub fn date_text(&self) -> String {
        let (start, days) = (self.date.get(), self.days());
        if days == 1 {
            return time_text::long_day(start);
        }
        let end = shift(start, i64::from(days) - 1);
        let mut from = day_and_month(start);
        if start.month() == end.month() {
            from.truncate(from.rfind(' ').unwrap_or(from.len()));
        }
        format!("du {from} au {}", time_text::long_day(end))
    }

    async fn go_to(&self, date: NaiveDate) {
        self.date.set(date);
        self.load(None).await;
    }

    // ---- lecture

    /// Premiere visite : la periode courante.
    pub fn ensure_loaded(&self) {
        if !self.loaded.get() {
            self.start_loading(None);
        }
    }

    pub fn is_loaded(&self) -> bool {
        self.loaded.get()
    }

    pub fn schedule(&self) -> Option<Rc<VoiceTrackScheduleDto>> {
        self.schedule.get()
    }

    fn start_loading(&self, status: Option<String>) {
        if let Some(page) = self.this.upgrade() {
            start(async move { page.load(status).await });
        }
    }

    /// Lit les voix de la periode et les horloges de ses heures ; la voix choisie le reste. `status` : la phrase a garder au lieu de « Voix lues à … ».
    pub async fn load(&self, status: Option<String>) {
        self.loaded.set(true);
        let version = self.reading.get() + 1;
        self.reading.set(version);
        self.is_busy.set(true);
        let (station, zone) = (self.options.station_id, self.options.zone);
        let (date, days) = (self.date.get(), self.days());
        let store = self.options.store.clone();
        let read = background(async move {
            let schedule = store.get_voice_track_schedule(station, date, days).await?;
            // Sans les horloges, les en-tetes d'heure ecrivent l'heure seule.
            let (from, to) = (local_hour_utc(date, 0, zone), local_hour_utc(shift(date, days.into()), 0, zone));
            Ok((schedule, store.get_hours(station, from, to).await.ok()))
        });
        let read = read.await;
        if version != self.reading.get() {
            return;
        }
        match read {
            Ok((schedule, hours)) => {
                if let Some(hours) = hours {
                    let named = hours.into_iter().filter_map(|hour| Some((hour.hour_start_utc, hour.clock_name?)));
                    self.clock_names.replace(named.filter(|(_, name)| !name.is_empty()).collect());
                }
                self.schedule.set(Some(Rc::new(schedule)));
                self.error_text.set("");
                self.rebuild();
                let now = in_zone((self.options.utc_now)(), zone);
                self.set_status(
                    status.unwrap_or_else(|| format!("Voix lues à {}", time_text::time_of_day(now))),
                    false,
                );
            }
            Err(error) => self.fail(&error),
        }
        self.is_busy.set(false);
    }

    fn fail(&self, error: &Error) {
        let text = match error {
            Error::NotSupported(_) => "Ce serveur ne prépare pas encore les voix à l'avance (contrat 1.13) : mettez-le à jour, ou enregistrez les voix depuis la playlist d'antenne.".to_owned(),
            Error::Api(api) if api.status == 404 => {
                "Ce serveur ne connaît pas les voix préparées à l'avance (contrat antérieur à 1.13) : mettez-le à jour.".to_owned()
            }
            _ => format!("Les voix à préparer n'ont pas pu être lues : {error}"),
        };
        self.schedule.set(None);
        self.error_text.set(text.as_str());
        self.rows.clear();
        self.set_status(text, true);
    }

    // ---- liste, filtre, selection

    pub fn selected_item(&self) -> Option<Item> {
        self.selected_row.with(|row| row.as_ref()?.as_item().cloned())
    }

    fn mark(&self, row: Option<&VoiceTrackRow>) {
        let item = row.and_then(VoiceTrackRow::as_item).cloned();
        if let Some(before) = self.marked.replace(item.clone()) {
            before.is_selected.set(false);
        }
        if let Some(item) = item {
            item.is_selected.set(true);
        }
    }

    fn rebuild(&self) {
        let kept = self.selected_item().map(|item| item.id());
        let only_to_record = self.only_to_record.get();
        let mut rows = Vec::new();
        if let Some(schedule) = self.schedule.get() {
            let clock_names = self.clock_names.borrow();
            for day in &schedule.days {
                if schedule.days.len() > 1 {
                    rows.push(VoiceTrackRow::Day(VoiceTrackDayRow::new(day)));
                }
                for hour in day.hours.iter().filter(|hour| !only_to_record || hour.to_record > 0) {
                    let header = VoiceTrackHourRow::new(hour, clock_names.get(&hour.hour_start_utc).map(String::as_str));
                    let shown = hour
                        .items
                        .iter()
                        .filter(|item| !only_to_record || item.state == VoiceTrackScheduleState::ToRecord);
                    let items: Vec<_> = shown
                        .map(|item| VoiceTrackRow::Item(VoiceTrackItemRow::new(item, &header.label, self.options.zone)))
                        .collect();
                    rows.push(VoiceTrackRow::Hour(header));
                    rows.extend(items);
                }
            }
        }
        // La voix ecoutee garde sa marque et peut s'arreter depuis sa nouvelle rangee.
        let items = || rows.iter().filter(|row| row.as_item().is_some());
        if let Some(playing) = self.listening_row.get()
            && let Some(row) = items().filter_map(VoiceTrackRow::as_item).find(|item| item.id() == playing.id())
        {
            row.is_listening.set(true);
            self.listening_row.set(Some(row.clone()));
        }
        let is = |row: &&VoiceTrackRow, wanted: &dyn Fn(&Item) -> bool| row.as_item().is_some_and(wanted);
        let selected = items()
            .find(|row| is(row, &|item| Some(item.id()) == kept))
            .or_else(|| items().find(|row| is(row, &|item| item.is_to_record() && item.is_editable())))
            .or_else(|| items().next())
            .cloned();
        self.rows.replace_all(rows);
        self.selected_row.set(selected);
        self.rows_rebuilt.raise(&());
    }

    // ---- totaux et etats

    /// Voix a enregistrer de la periode, encore modifiables.
    pub fn to_record(&self) -> i32 {
        self.schedule
            .with(|schedule| schedule.as_ref().map_or(0, |schedule| schedule.to_record))
    }

    fn of_schedule(&self, write: impl Fn(&VoiceTrackScheduleDto) -> String) -> String {
        self.schedule
            .with(|schedule| schedule.as_ref().map(|schedule| write(schedule)).unwrap_or_default())
    }

    /// « 12 à enregistrer · 3 enregistrées · 4:00 de voix » (la duree prevue des voix a enregistrer).
    pub fn totals_text(&self) -> String {
        self.of_schedule(|s| {
            let counts = counts_text(s.to_record, s.recorded);
            format!("{counts} · {} de voix", time_text::duration_ms(s.to_record_ms.into()))
        })
    }

    pub fn totals_detail(&self) -> String {
        self.of_schedule(|s| {
            format!(
                "À enregistrer : {} voix, {} prévues au total. Enregistrées : {} voix, {}.",
                s.to_record,
                time_text::duration_ms(s.to_record_ms.into()),
                s.recorded,
                time_text::duration_ms(s.recorded_ms.into())
            )
        })
    }

    fn is_read(&self, of: impl Fn(&VoiceTrackScheduleDto) -> bool) -> bool {
        !self.is_busy.get() && self.error_text.with(String::is_empty) && self.schedule.with(|schedule| schedule.as_deref().is_some_and(of))
    }

    pub fn show_loading(&self) -> bool {
        self.is_busy.get() && self.schedule.with(Option::is_none) && self.error_text.with(String::is_empty)
    }

    pub fn show_error(&self) -> bool {
        !self.is_busy.get() && !self.error_text.with(String::is_empty)
    }

    pub fn show_empty(&self) -> bool {
        self.is_read(|s| s.to_record + s.recorded == 0)
    }

    /// Le filtre ne montre plus rien parce que tout est enregistre.
    pub fn show_all_done(&self) -> bool {
        self.only_to_record.get() && self.is_read(|s| s.to_record == 0 && s.recorded > 0)
    }

    pub fn empty_message(&self) -> &'static str {
        let is_generated = |s: &Rc<VoiceTrackScheduleDto>| s.days.iter().any(|day| day.generated_hours != 0);
        if self.schedule.with(|schedule| schedule.as_ref().is_none_or(is_generated)) {
            "Ajoutez un créneau Voice track dans une horloge (onglet HORLOGES), puis régénérez les heures concernées : chaque créneau devient une voix à enregistrer ici."
        } else {
            "Rien n'est encore généré sur cette période : la génération automatique du serveur prépare chaque nuit les jours à venir. Les voix apparaîtront avec les heures."
        }
    }

    /// « 15:19:49 · VT après l'ouverture ».
    pub fn selected_text(&self) -> String {
        match self.selected_item() {
            Some(item) => format!("{} · {}", item.time_text, item.label),
            None => "Aucune voix choisie".to_owned(),
        }
    }

    pub fn record_label(&self) -> &'static str {
        match self.selected_item() {
            Some(item) if item.is_recorded() && item.is_slot() => "Réenregistrer",
            _ => "Enregistrer",
        }
    }

    /// Pourquoi la voix choisie ne s'enregistre pas ; vide sinon.
    pub fn action_hint(&self) -> String {
        let Some(item) = self.selected_item() else {
            return String::new();
        };
        if !self.options.can_record {
            self.role_hint()
        } else if item.is_overlay() {
            "Voix posée pendant une ligne : elle se règle depuis le LOG (« Voice track pendant cette ligne »).".to_owned()
        } else if !item.is_slot() {
            "Voix libre posée avant ou après une ligne : elle se modifie dans le LOG.".to_owned()
        } else if !item.is_editable() {
            let reason = self.hour_of(&item, |hour| {
                VoiceTrackHourRow::reason_short(hour.read_only_reason.as_deref()).to_owned()
            });
            format!(
                "Heure {} en lecture seule ({}) : la voix ne se prépare plus ici ; une heure chargée se modifie dans la playlist d'antenne.",
                item.hour_label,
                reason.unwrap_or_else(|| VoiceTrackHourRow::reason_short(None).to_owned())
            )
        } else {
            String::new()
        }
    }

    pub fn has_action_hint(&self) -> bool {
        !self.action_hint().is_empty()
    }

    fn hour_of<T>(&self, item: &VoiceTrackItemRow, read: impl Fn(&VoiceTrackScheduleHourDto) -> T) -> Option<T> {
        self.schedule.with(|schedule| {
            let mut hours = schedule.as_ref()?.days.iter().flat_map(|day| &day.hours);
            hours.find(|hour| hour.hour_start_utc == item.dto.hour_start_utc).map(read)
        })
    }

    // ---- enregistrer

    fn target(&self, row: Option<Item>) -> Option<Item> {
        row.or_else(|| self.selected_item())
    }

    fn can_edit(&self) -> bool {
        self.options.can_record && !self.is_busy.get()
    }

    fn can_record(&self, row: Option<Item>) -> bool {
        self.can_edit() && self.recorder().is_some() && self.target(row).is_some_and(|item| item.is_slot() && item.is_editable())
    }

    fn reply(&self) -> VoiceTrackReply {
        let (applied, failed) = (self.this.clone(), self.this.clone());
        VoiceTrackReply {
            applied: Rc::new(move |hour, message| {
                if let Some(page) = applied.upgrade() {
                    page.hour_changed.raise(&hour);
                    page.set_status(message, false);
                    page.start_loading(Some(message.to_owned()));
                }
            }),
            failed: Rc::new(move |reason| {
                if let Some(page) = failed.upgrade() {
                    page.set_status(format!("Voice track impossible : {reason}"), true);
                }
            }),
        }
    }

    /// Ouvre l'enregistreur sur la voix ; sur un emplacement deja rempli, c'est la refaire.
    async fn record(&self, row: Option<Item>) {
        let Some((item, open)) = self.target(row).zip(self.recorder()) else {
            return;
        };
        self.selected_row.set(Some(VoiceTrackRow::Item(item.clone())));
        self.stop_listening();
        let recording = VoiceSlotRecording {
            target: VoiceRecordingTarget::One {
                item: Box::new(item.dto.clone()),
                hour_label: item.hour_label.clone(),
            },
            reply: self.reply(),
            finished: None,
        };
        if open(recording).await {
            let take = if item.is_recorded() { "Reprise" } else { "Prise" };
            let text = format!("{take} de la voix de {} ({}) dans l'écran Voice track.", item.time_text, item.label);
            self.set_status(text, false);
        }
    }

    /// Emplacements a enregistrer de la periode, dans l'ordre de passage, avec leur jour local.
    fn chain_items(&self) -> Vec<(i64, NaiveDate)> {
        self.schedule.with(|schedule| {
            let days = schedule.as_ref().map(|schedule| schedule.days.as_slice()).unwrap_or_default();
            let items = days.iter().flat_map(|day| {
                let items = day.hours.iter().flat_map(|hour| &hour.items);
                items.map(|item| (item, day.date))
            });
            let mut items: Vec<_> = items.filter(|(item, _)| is_open_slot(item)).collect();
            items.sort_by_key(|(item, _)| item.scheduled_at_utc);
            items.into_iter().map(|(item, day)| (item.log_entry_id, day)).collect()
        })
    }

    /// Il reste une voix a enregistrer sur la periode.
    pub fn has_chain(&self) -> bool {
        !self.chain_items().is_empty()
    }

    fn can_record_next(&self) -> bool {
        self.can_edit() && self.recorder().is_some() && self.has_chain()
    }

    /// « Enregistrer la suite » : a partir de la voix choisie si elle est a faire, puis les autres, celles d'avant comprises.
    async fn record_next(&self) {
        let mut items = self.chain_items();
        let Some(open) = self.recorder().filter(|_| !items.is_empty()) else {
            return;
        };
        let selected = self.selected_item().filter(|item| is_open_slot(&item.dto)).map(|item| item.id());
        let first = items.iter().position(|(id, _)| Some(*id) == selected).unwrap_or(0);
        items.rotate_left(first);
        let (store, station) = (self.options.store.clone(), self.options.station_id);
        let chain = VoiceTrackChain::new(
            items,
            Rc::new(move |id, day| {
                let store = store.clone();
                Box::pin(background(async move { read_slot(&*store, station, id, day).await }))
            }),
        );
        self.stop_listening();
        let this = self.this.clone();
        let recording = VoiceSlotRecording {
            target: VoiceRecordingTarget::Chain(chain.clone()),
            reply: self.reply(),
            finished: Some(Rc::new(move |summary| {
                if let Some(page) = this.upgrade() {
                    page.start_loading(Some(summary.to_owned()));
                }
            })),
        };
        if open(recording).await {
            self.set_status(format!("Suite de {} voix ouverte dans l'écran Voice track.", chain.count()), false);
        }
    }

    /// « Enregistrer la suite » demandee depuis un autre ecran : apres la premiere lecture.
    pub async fn record_next_when_loaded(&self) {
        if !self.is_loaded() {
            self.load(None).await;
        }
        self.record_next_command.execute(&Value::Null);
    }

    /// Relit un emplacement au serveur : son contexte a jour, juste avant sa prise.
    pub async fn resolve(&self, id: i64, day: NaiveDate) -> Result<Option<VoiceTrackScheduleItemDto>> {
        let (store, station) = (self.options.store.clone(), self.options.station_id);
        background(async move { read_slot(&*store, station, id, day).await }).await
    }

    // ---- vider

    fn can_clear(&self, row: Option<Item>) -> bool {
        let suits = |item: Item| item.is_slot() && item.is_recorded() && item.is_editable();
        self.can_edit() && self.target(row).is_some_and(suits)
    }

    async fn clear(&self, row: Option<Item>) {
        let Some(item) = self.target(row) else { return };
        let question = ConfirmRequest::destructive(
            format!("Vider la voix de {} ?", item.time_text),
            format!(
                "« {} » ({}) ne passera plus à cette place : l'emplacement « {} » redevient à enregistrer et ce qui le précède retrouve sa fin. Le fichier de la voix reste dans la médiathèque.",
                item.spoken_title(),
                time_text::duration_ms(item.dto.duration_ms.into()),
                item.label
            ),
            "Vider la voix",
        );
        if !self.options.dialogs.confirm(question.or_else("Garder la voix")).await {
            return;
        }
        self.stop_listening();
        self.is_busy.set(true);
        let (store, station, id) = (self.options.store.clone(), self.options.station_id, item.id());
        let cleared = background(async move { store.clear_voice_slot(station, id).await }).await;
        let done = match cleared {
            Ok(hour) => {
                self.hour_changed.raise(&hour);
                let done = format!(
                    "Voix de {} vidée (heure {}) : elle est de nouveau à enregistrer.",
                    item.time_text, item.hour_label
                );
                self.set_status(done.as_str(), false);
                Some(done)
            }
            Err(error) => {
                self.set_status(format!("Vider refusé : {error}"), true);
                None
            }
        };
        self.is_busy.set(false);
        if done.is_some() {
            self.load(done).await;
        }
    }

    // ---- ecouter

    pub fn is_listening(&self) -> bool {
        self.listening_row.with(Option::is_some)
    }

    pub fn listen_label(&self) -> &'static str {
        if self.is_listening() { "Arrêter" } else { "Écouter" }
    }

    fn can_listen(&self, row: Option<Item>) -> bool {
        let is_audible = self.options.audition.as_ref().is_some_and(|audition| audition.is_available());
        let suits = |item: Item| item.is_recorded() && item.dto.media_item_id.is_some();
        is_audible && self.options.resolve_voice_file.is_some() && (self.is_listening() || self.target(row).is_some_and(suits))
    }

    /// La voix enregistree au casque, jamais a l'antenne ; un second appui arrete.
    async fn listen(&self, row: Option<Item>) {
        if self.is_listening() {
            self.stop_listening();
            return;
        }
        let options = &self.options;
        let Some(((item, audition), resolve)) = self
            .target(row)
            .zip(options.audition.clone())
            .zip(options.resolve_voice_file.as_ref())
        else {
            return;
        };
        let asked = self.listening.get();
        let path = resolve(item.dto.clone()).await.filter(|path| !path.is_empty());
        if asked != self.listening.get() {
            return;
        }
        let Some(path) = path else {
            let text = format!(
                "Écoute impossible : le fichier de la voix de {} est introuvable depuis ce poste.",
                item.time_text
            );
            self.set_status(text, true);
            return;
        };
        let player = audition.clone();
        let played = blocking(move || player.play(&path, 0, None, 0.0)).await;
        if asked != self.listening.get() {
            audition.stop();
            return;
        }
        if let Some(Err(error)) = played {
            self.set_status(format!("Écoute impossible : {error}"), true);
            return;
        }
        item.is_listening.set(true);
        self.listening_row.set(Some(item.clone()));
        let stop = catalog::display("Ctrl+P");
        self.set_status(format!("Écoute au casque : {} · {stop} pour arrêter", item.spoken_title()), false);
    }

    /// Changement d'onglet ou d'ecran, enregistrement, vidage.
    pub fn stop_listening(&self) {
        self.listening.set(self.listening.get() + 1);
        let Some(row) = self.listening_row.get() else { return };
        if let Some(audition) = &self.options.audition {
            audition.stop();
        }
        row.is_listening.set(false);
        self.listening_row.set(None);
    }

    fn set_status(&self, text: impl Into<String>, is_error: bool) {
        self.status.set(text.into());
        self.has_error.set(is_error);
    }
}

async fn read_slot(store: &dyn LogStore, station_id: i32, id: i64, day: NaiveDate) -> Result<Option<VoiceTrackScheduleItemDto>> {
    let schedule = store.get_voice_track_schedule(station_id, day, 1).await?;
    let items = schedule.days.into_iter().flat_map(|day| day.hours).flat_map(|hour| hour.items);
    Ok(items
        .into_iter()
        .find(|item| item.log_entry_id == id && item.kind == VoiceTrackScheduleKind::Slot))
}
