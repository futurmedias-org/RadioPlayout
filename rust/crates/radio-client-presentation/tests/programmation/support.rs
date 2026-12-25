//! Magasin de log en memoire, qui note ses appels, et gestes des tests.

use std::{
    collections::BTreeMap,
    rc::Rc,
    sync::{Arc, Mutex, MutexGuard, mpsc},
    time::Duration,
};

use async_trait::async_trait;
use radio_client_core::{Error, Progress, Result, generation_tracking::GenerationProgress, log_store::LogStore};
use radio_client_presentation::{
    services::StubDialogService,
    view_models::{LogEditorViewModel, LogEntryViewModel, LogHourViewModel},
};
use radio_contracts::{
    ConflictSeverity, CuePointsDto, DateTime, GenerationJobDto, GenerationPreviewDto, GenerationPreviewHourDto, GenerationReportDto,
    GenerationRequestDto, ItemKind, LoadedHourLineDto, LoadedHourRegenerationDto, LogEntryDto, LogHourDto, LogListDto, ScheduleConflictDto,
    ScheduleConflictKind, TimeZone, loaded_hour_regeneration,
};
use radio_ui::{
    model::{Command, Dispatcher, ObservableList, Remote, ToValue},
    value::Value,
};

use crate::harness::{settle, wait_until};

/// Attend la fin d'une methode d'un modele partage.
macro_rules! done {
    ($vm:ident.$($call:tt)+) => {{
        let shared = $vm.clone();
        $crate::harness::wait(async move { shared.$($call)+.await })
    }};
}
pub(crate) use done;

/// Fait l'action comme le bouton, jusqu'au bout : rien si elle est grisee.
#[track_caller]
pub fn run(command: &Command) -> bool {
    run_with(command, Value::Null)
}

#[track_caller]
pub fn run_with(command: &Command, parameter: impl ToValue) -> bool {
    let done = command.execute(&parameter.to_value());
    wait_until("la fin d'une action", || !command.is_running());
    settle();
    done
}

pub fn can(command: &Command) -> bool {
    can_with(command, Value::Null)
}

pub fn can_with(command: &Command, parameter: impl ToValue) -> bool {
    command.can_execute(&parameter.to_value())
}

/// Element d'une liste, qui doit y etre.
#[track_caller]
pub fn find<T: Clone + 'static>(items: &ObservableList<T>, wanted: impl Fn(&T) -> bool) -> T {
    items
        .with(|items| items.iter().find(|item| wanted(item)).cloned())
        .expect("absent de la liste")
}

#[track_caller]
pub fn at<T: Clone + 'static>(items: &ObservableList<T>, index: usize) -> T {
    items.get(index).expect("la liste est plus courte")
}

pub fn ids(entries: &ObservableList<Rc<LogEntryViewModel>>) -> Vec<i64> {
    entries.with(|entries| entries.iter().map(|entry| entry.id()).collect())
}

/// Le lundi 21 septembre 2026 a `hour` h `minute`, UTC.
pub fn at_time(hour: u32, minute: u32) -> DateTime {
    DateTime::utc(2026, 9, 21, hour, minute, 0)
}

pub fn day() -> DateTime {
    at_time(0, 0)
}

pub fn plus_hours(at: DateTime, hours: i64) -> DateTime {
    at.add_ms(hours * 3_600_000)
}

/// Ligne de 3:20, posee a la suite des precedentes.
pub fn entry(id: i64, hour: DateTime, position: i32, artist: &str, title: &str) -> LogEntryDto {
    LogEntryDto {
        id,
        hour_start_utc: hour,
        position,
        media_item_id: Some(id),
        kind: ItemKind::Music,
        title: title.to_owned(),
        artist: artist.to_owned(),
        file_path: format!("/m/{id}"),
        duration_ms: 200_000,
        cues: CuePointsDto {
            cue_out_ms: Some(200_000),
            ..CuePointsDto::default()
        },
        scheduled_at_utc: hour.add_ms(200_000 * i64::from(position)),
        air_length_ms: 200_000,
        source_label: Some("Musique".to_owned()),
        ..LogEntryDto::default()
    }
}

pub fn hour(start: DateTime, state: i32, entries: Vec<LogEntryDto>) -> LogHourDto {
    LogHourDto {
        station_id: 1,
        hour_start_utc: start,
        clock_id: Some(1),
        clock_name: Some("Standard".to_owned()),
        generated_at_utc: Some(start),
        planned_ms: 3_600_000,
        state,
        entries,
        ..LogHourDto::default()
    }
}

pub fn conflict(
    kind: ScheduleConflictKind,
    severity: ConflictSeverity,
    hour: DateTime,
    position: Option<i32>,
    text: &str,
) -> ScheduleConflictDto {
    ScheduleConflictDto {
        kind,
        severity,
        hour_start_utc: hour,
        position,
        message: text.to_owned(),
        ..ScheduleConflictDto::default()
    }
}

/// Heures par liste et par debut.
type Hours = BTreeMap<(i32, DateTime), LogHourDto>;

type Tell<'a> = &'a dyn Fn(GenerationProgress);

type Runs = Box<dyn Fn(&GenerationRequestDto, Tell<'_>) -> Result<GenerationReportDto> + Send + Sync>;
type Follows = Box<dyn Fn(Tell<'_>) -> Result<GenerationJobDto> + Send + Sync>;

/// Ce que le serveur repond a une generation.
#[derive(Default)]
pub struct GenerationScript {
    /// Vrai : un serveur 1.27, qui suit la generation.
    pub tracks: bool,
    pub run: Option<Runs>,
    /// La generation en cours, ou la derniere.
    pub current: Option<GenerationJobDto>,
    pub follow: Option<Follows>,
}

pub struct FakeLogStore {
    pub calls: Mutex<Vec<String>>,
    pub hours: Mutex<Hours>,
    pub lists: Mutex<Vec<LogListDto>>,
    /// Refus de toute lecture.
    pub fail: Mutex<Option<String>>,
    /// Refus de lire les ecrans pub.
    pub screens_fail: Mutex<bool>,
    /// Faux : un serveur de moins de 1.26.
    pub regenerates_loaded: bool,
    /// Refus de « Régénérer la suite » rendu par le serveur.
    pub loaded_refusal: Option<String>,
    pub generation: Option<GenerationScript>,
    pub interface: Remote,
}

impl Default for FakeLogStore {
    fn default() -> Self {
        Self {
            calls: Mutex::default(),
            hours: Mutex::default(),
            lists: Mutex::new(vec![LogListDto::main(1)]),
            fail: Mutex::default(),
            screens_fail: Mutex::default(),
            regenerates_loaded: true,
            loaded_refusal: None,
            generation: None,
            interface: Dispatcher::remote(),
        }
    }
}

impl FakeLogStore {
    /// Dit l'avancement, et attend que l'interface l'ait lu : la reponse vient toujours apres.
    fn tell(&self, progress: Option<&Progress<GenerationProgress>>, state: GenerationProgress) {
        let Some(progress) = progress else { return };
        progress(state);
        let (read, wait) = mpsc::channel();
        self.interface.post(move || {
            let _ = read.send(());
        });
        let _ = wait.recv_timeout(Duration::from_secs(30));
    }

    /// 10:00 planifiee (4 lignes, une erreur et un avertissement), 11:00 chargee (2 lignes).
    pub fn day() -> Self {
        let store = Self::default();
        let h10 = at_time(10, 0);
        let mut jingle = entry(1, h10, 0, "", "Jingle");
        jingle.kind = ItemKind::Jingle;
        jingle.timing = 1;
        jingle.fixed_time_utc = Some(h10);
        let mut relaxed = entry(3, h10, 2, "Stromae", "Alors on danse");
        relaxed.note = Some("séparation artiste réduite de moitié".to_owned());
        store.put(LogHourDto {
            conflicts: vec![
                conflict(
                    ScheduleConflictKind::RuleRelaxed,
                    ConflictSeverity::Warning,
                    h10,
                    Some(2),
                    "Stromae - Alors on danse : séparation artiste réduite de moitié",
                ),
                conflict(
                    ScheduleConflictKind::HourUnderrun,
                    ConflictSeverity::Error,
                    h10,
                    Some(3),
                    "Il manque 46:32 pour remplir l'heure",
                ),
            ],
            delta_ms: -2_792_000,
            ..hour(
                h10,
                0,
                vec![
                    jingle,
                    entry(2, h10, 1, "Angèle", "Bruxelles"),
                    relaxed,
                    entry(4, h10, 3, "Daft Punk", "Get Lucky"),
                ],
            )
        });
        let h11 = at_time(11, 0);
        store.put(hour(
            h11,
            1,
            vec![entry(11, h11, 0, "Zaz", "Je veux"), entry(12, h11, 1, "M", "Je dis aime")],
        ));
        store
    }

    /// La liste principale et un ecran « PUB15 » (liste 7), 10:00 planifiee dans les deux.
    pub fn with_screen() -> Self {
        let store = Self::default();
        store.add_screen_list();
        let h10 = at_time(10, 0);
        store.put(hour(h10, 0, vec![entry(1, h10, 0, "A", "a"), entry(2, h10, 1, "B", "b")]));
        store.put(LogHourDto {
            log_list_id: 7,
            ..hour(h10, 0, vec![entry(3, h10, 0, "", "Spot")])
        });
        store
    }

    pub fn add_screen_list(&self) {
        self.lists.lock().unwrap().push(LogListDto {
            id: 7,
            station_id: 1,
            code: "PUB15".to_owned(),
            name: "Écran pub H15".to_owned(),
            insert_offset_min: Some(15),
            sort_order: 1,
            ..LogListDto::default()
        });
    }

    pub fn put(&self, hour: LogHourDto) {
        self.hours().insert((hour.log_list_id, hour.hour_start_utc), hour);
    }

    pub fn hours(&self) -> MutexGuard<'_, Hours> {
        self.hours.lock().unwrap()
    }

    fn note(&self, call: String) {
        self.calls.lock().unwrap().push(call);
    }

    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    pub fn clear_calls(&self) {
        self.calls.lock().unwrap().clear();
    }

    /// Les appels qui commencent par `prefix`.
    pub fn calls_of(&self, prefix: &str) -> Vec<String> {
        self.calls().into_iter().filter(|call| call.starts_with(prefix)).collect()
    }

    fn edit(&self, entry_id: i64, change: impl FnOnce(&mut Vec<LogEntryDto>, usize)) -> Result<LogHourDto> {
        let mut hours = self.hours();
        let hour = hours
            .values_mut()
            .find(|hour| hour.entries.iter().any(|entry| entry.id == entry_id));
        let hour = hour.ok_or_else(|| Error::InvalidArgument("inconnue".to_owned()))?;
        let index = hour.entries.iter().position(|entry| entry.id == entry_id).unwrap();
        change(&mut hour.entries, index);
        renumber(&mut hour.entries);
        Ok(hour.clone())
    }
}

fn renumber(entries: &mut [LogEntryDto]) {
    for (position, entry) in entries.iter_mut().enumerate() {
        entry.position = position as i32;
    }
}

/// « 09-21 10 ».
fn stamp(at: DateTime) -> String {
    at.naive().format("%m-%d %H").to_string()
}

fn unread<T>() -> Result<T> {
    Err(Error::NotSupported("pas dans ce bouchon".to_owned()))
}

#[async_trait]
impl LogStore for FakeLogStore {
    async fn get_hours(&self, station_id: i32, from_utc: DateTime, to_utc: DateTime) -> Result<Vec<LogHourDto>> {
        self.get_hours_of(station_id, from_utc, to_utc, 0).await
    }

    async fn get_hours_of(&self, _station_id: i32, from_utc: DateTime, to_utc: DateTime, log_list_id: i32) -> Result<Vec<LogHourDto>> {
        self.note(match log_list_id {
            0 => format!("get:{}-{}", stamp(from_utc), stamp(to_utc)),
            list => format!("get-list-{list}:{}-{}", stamp(from_utc), stamp(to_utc)),
        });
        if let Some(why) = &*self.fail.lock().unwrap() {
            return Err(Error::InvalidOperation(why.clone()));
        }
        if log_list_id != 0 && *self.screens_fail.lock().unwrap() {
            return Err(Error::InvalidOperation("coupure".to_owned()));
        }
        let hours = self.hours();
        let range = hours.range((log_list_id, from_utc)..(log_list_id, to_utc));
        Ok(range.map(|(_, hour)| hour.clone()).collect())
    }

    async fn get_lists(&self, _station_id: i32) -> Result<Vec<LogListDto>> {
        self.note("lists".to_owned());
        Ok(self.lists.lock().unwrap().clone())
    }

    async fn replace_entry(&self, _station_id: i32, entry_id: i64) -> Result<LogHourDto> {
        self.note(format!("replace:{entry_id}"));
        self.edit(entry_id, |entries, index| {
            entries[index].id = 900 + entry_id;
            entries[index].media_item_id = Some(900 + entry_id);
            entries[index].artist = "Nouveau".to_owned();
            entries[index].title = format!("Titre {entry_id}");
            entries[index].note = Some("remplacé".to_owned());
        })
    }

    async fn remove_entry(&self, _station_id: i32, entry_id: i64) -> Result<LogHourDto> {
        self.note(format!("remove:{entry_id}"));
        self.edit(entry_id, |entries, index| {
            entries.remove(index);
        })
    }

    async fn move_entry(&self, _station_id: i32, entry_id: i64, new_position: i32) -> Result<LogHourDto> {
        self.note(format!("move:{entry_id}:{new_position}"));
        self.edit(entry_id, |entries, index| {
            let entry = entries.remove(index);
            entries.insert(new_position as usize, entry);
        })
    }

    async fn generate(&self, station_id: i32, from_utc: DateTime, to_utc: DateTime, overwrite: bool) -> Result<GenerationReportDto> {
        let request = GenerationRequestDto {
            from_utc,
            to_utc,
            overwrite,
            ..GenerationRequestDto::default()
        };
        self.generate_with(station_id, &request).await
    }

    /// Les heures de 04:00 manquent de titres.
    async fn generate_with(&self, station_id: i32, request: &GenerationRequestDto) -> Result<GenerationReportDto> {
        let (from, to, list) = (request.from_utc, request.to_utc, request.log_list_id);
        self.note(format!(
            "generate:{}-{}:{}:{}:{list}:{}{}",
            stamp(from),
            stamp(to),
            request.overwrite,
            request.keep_manual,
            request.seed.map(|seed| seed.to_string()).unwrap_or_default(),
            if request.all_lists == Some(true) { ":all" } else { "" }
        ));
        let mut report = GenerationReportDto {
            station_id,
            from_utc: from,
            to_utc: to,
            elapsed_seconds: 0.2,
            ..GenerationReportDto::default()
        };
        let mut hours = self.hours();
        let mut at = from;
        while at < to {
            let is_kept = hours
                .get(&(list, at))
                .is_some_and(|hour| hour.state == 1 || !request.overwrite || (request.keep_manual && hour.is_manually_edited));
            if is_kept {
                report.hours_skipped += 1;
            } else {
                let line = entry(5_000 + i64::from(report.entries), at, 0, "Gen", "Titre");
                let drawn = LogHourDto {
                    log_list_id: list,
                    ..hour(at, 0, vec![line])
                };
                hours.insert((list, at), drawn);
                if at.hour() == 4 {
                    let text = "Il manque 10:00 pour remplir l'heure";
                    let short = conflict(ScheduleConflictKind::HourUnderrun, ConflictSeverity::Error, at, Some(0), text);
                    report.conflicts.push(short);
                }
                report.hours_generated += 1;
                report.entries += 1;
            }
            at = plus_hours(at, 1);
        }
        Ok(report)
    }

    fn tracks_generations(&self) -> bool {
        self.generation.as_ref().is_some_and(|script| script.tracks)
    }

    async fn run_generation(
        &self,
        station_id: i32,
        request: &GenerationRequestDto,
        progress: Option<&Progress<GenerationProgress>>,
    ) -> Result<GenerationReportDto> {
        self.note("run".to_owned());
        match self.generation.as_ref().and_then(|script| script.run.as_ref()) {
            Some(answer) => answer(request, &|state| self.tell(progress, state)),
            None => self.generate_with(station_id, request).await,
        }
    }

    async fn current_generation(&self, _station_id: i32) -> Result<Option<GenerationJobDto>> {
        Ok(self.generation.as_ref().and_then(|script| script.current.clone()))
    }

    async fn follow_generation(
        &self,
        _station_id: i32,
        job: GenerationJobDto,
        progress: Option<&Progress<GenerationProgress>>,
    ) -> Result<GenerationJobDto> {
        match self.generation.as_ref().and_then(|script| script.follow.as_ref()) {
            Some(answer) => answer(&|state| self.tell(progress, state)),
            None => Ok(job),
        }
    }

    async fn regenerate_hour(&self, station_id: i32, hour_start_utc: DateTime) -> Result<GenerationReportDto> {
        self.note(format!("regen:{:02}", hour_start_utc.hour()));
        self.put(hour(hour_start_utc, 0, vec![entry(7000, hour_start_utc, 0, "Regen", "Titre")]));
        Ok(GenerationReportDto {
            station_id,
            from_utc: hour_start_utc,
            to_utc: plus_hours(hour_start_utc, 1),
            hours_generated: 1,
            entries: 1,
            elapsed_seconds: 0.1,
            ..GenerationReportDto::default()
        })
    }

    async fn preview_generation(
        &self,
        station_id: i32,
        from_utc: DateTime,
        to_utc: DateTime,
        log_list_id: i32,
    ) -> Result<GenerationPreviewDto> {
        self.note(format!("preview:{}-{}:{log_list_id}", stamp(from_utc), stamp(to_utc)));
        let hours = self.hours();
        let mut rows = Vec::new();
        let mut at = from_utc;
        while at < to_utc {
            let known = hours.get(&(log_list_id, at));
            // La grille de la liste principale n'a pas d'horloge a 23:00.
            let has_clock = log_list_id != 0 || at.hour() != 23;
            rows.push(GenerationPreviewHourDto {
                hour_start_utc: at,
                clock_id: has_clock.then_some(1),
                clock_name: has_clock.then(|| "Standard".to_owned()),
                exists: known.is_some(),
                state: known.map_or(-1, |hour| hour.state),
                is_manually_edited: known.is_some_and(|hour| hour.is_manually_edited),
                ..GenerationPreviewHourDto::default()
            });
            at = plus_hours(at, 1);
        }
        Ok(GenerationPreviewDto {
            station_id,
            log_list_id,
            from_utc,
            to_utc,
            hours: rows,
        })
    }

    async fn insert_entry(&self, _station_id: i32, hour_start_utc: DateTime, position: i32, media_item_id: i64) -> Result<LogHourDto> {
        let place = if position == i32::MAX {
            "end".to_owned()
        } else {
            position.to_string()
        };
        self.note(format!("insert:{:02}:{place}:{media_item_id}", hour_start_utc.hour()));
        let mut hours = self.hours();
        let hour = hours.get_mut(&(0, hour_start_utc)).filter(|hour| hour.state == 0);
        let hour = hour.ok_or_else(|| Error::InvalidArgument("Heure non planifiée".to_owned()))?;
        let index = (position.max(0) as usize).min(hour.entries.len());
        let line = entry(9000 + media_item_id, hour_start_utc, 0, &format!("Média {media_item_id}"), "Ajouté");
        hour.entries.insert(index, line);
        renumber(&mut hour.entries);
        Ok(hour.clone())
    }

    fn regenerates_loaded_hours(&self) -> bool {
        self.regenerates_loaded
    }

    async fn regenerate_loaded_hour(
        &self,
        _station_id: i32,
        hour_start_utc: DateTime,
        confirmed: bool,
        preview_token: Option<&str>,
    ) -> Result<LoadedHourRegenerationDto> {
        let step = if confirmed { "confirm" } else { "preview" };
        let token = preview_token.map(|token| format!(":{token}")).unwrap_or_default();
        self.note(format!("regen-loaded:{:02}:{step}{token}", hour_start_utc.hour()));
        if let Some(why) = &self.loaded_refusal {
            return Ok(LoadedHourRegenerationDto::refused(hour_start_utc, why));
        }
        let mut hours = self.hours();
        let hour = hours.get_mut(&(0, hour_start_utc)).unwrap();
        let line = |entry: &LogEntryDto| LoadedHourLineDto {
            playlist_entry_id: Some(entry.id),
            kind: entry.kind,
            title: entry.title.clone(),
            artist: entry.artist.clone(),
            start_utc: Some(entry.scheduled_at_utc),
            air_length_ms: entry.air_length_ms,
            ..LoadedHourLineDto::default()
        };
        let replaced: Vec<_> = hour.entries[1..].iter().map(line).collect();
        let answer = LoadedHourRegenerationDto {
            hour_start_utc,
            applied: confirmed,
            from_utc: Some(hour_start_utc.add_ms(240_000)),
            clock_name: Some("Standard".to_owned()),
            done: 1,
            ..LoadedHourRegenerationDto::default()
        };
        if !confirmed {
            let label = format!("{:02}:00", hour_start_utc.hour());
            return Ok(LoadedHourRegenerationDto {
                confirm_question: Some(loaded_hour_regeneration::question(&label)),
                confirm_detail: Some(loaded_hour_regeneration::detail(
                    "11:04:00",
                    replaced.len() as i32,
                    Some("Standard"),
                    1,
                    &[],
                    None,
                    None,
                    0,
                )),
                preview_token: Some("jeton-11".to_owned()),
                replaced,
                ..answer
            });
        }
        hour.entries.truncate(1);
        hour.entries.push(entry(8000, hour_start_utc, 1, "Nouveau", "Suite tirée"));
        hour.version += 1;
        hour.edited_by = Some("julie".to_owned());
        Ok(LoadedHourRegenerationDto {
            replaced,
            added: vec![line(&hour.entries[1])],
            conflicts: vec![conflict(
                ScheduleConflictKind::RuleRelaxed,
                ConflictSeverity::Warning,
                hour_start_utc,
                Some(1),
                "séparation assouplie",
            )],
            message: Some("suite de l'heure 11h régénérée à partir de 11:04:00 : 1 élément(s) tiré(s), 1 remplacé(s)".to_owned()),
            ..answer
        })
    }

    async fn export_hour(&self, _station_id: i32, hour_start_utc: DateTime, format: &str, log_list_id: i32) -> Result<String> {
        self.note(format!("export:{:02}:{format}:{log_list_id}", hour_start_utc.hour()));
        Ok("<LogHour version=\"1\" />".to_owned())
    }

    async fn import_hour(&self, _station_id: i32, hour_start_utc: DateTime, content: &str, log_list_id: i32) -> Result<LogHourDto> {
        self.note(format!("import:{:02}:{log_list_id}:{}", hour_start_utc.hour(), content.len()));
        self.put(hour(hour_start_utc, 0, vec![entry(77, hour_start_utc, 0, "Import", "Orté")]));
        Ok(self.hours()[&(0, hour_start_utc)].clone())
    }

    async fn clear_voice_slot(&self, _station_id: i32, _slot_entry_id: i64) -> Result<LogHourDto> {
        unread()
    }
}

/// L'editeur de log sur un magasin en memoire ; il est 10:30.
pub struct Desk {
    pub vm: Rc<LogEditorViewModel>,
    pub store: Arc<FakeLogStore>,
    pub dialogs: Rc<StubDialogService>,
}

impl Desk {
    /// Journee non lue.
    pub fn closed(store: FakeLogStore, zone: TimeZone) -> Self {
        let (store, dialogs) = (Arc::new(store), Rc::new(StubDialogService::default()));
        let vm = LogEditorViewModel::new(store.clone(), dialogs.clone(), 1, "RADIO1", zone, Rc::new(|| at_time(10, 30)));
        Self { vm, store, dialogs }
    }

    pub fn of(store: FakeLogStore) -> Self {
        let desk = Self::closed(store, TimeZone::UTC);
        let vm = desk.vm.clone();
        done!(vm.load(None));
        desk
    }

    pub fn new() -> Self {
        Self::of(FakeLogStore::day())
    }

    /// L'heure qui commence a `hour` h UTC.
    #[track_caller]
    pub fn hour(&self, hour: u32) -> Rc<LogHourViewModel> {
        find(&self.vm.hours, |h| h.hour_start_utc == at_time(hour, 0))
    }

    #[track_caller]
    pub fn select_hour(&self, hour: u32) {
        let hour = self.hour(hour);
        self.vm.selected_hour.set(Some(hour));
    }

    /// Ligne `index` de l'heure choisie.
    #[track_caller]
    pub fn entry(&self, index: usize) -> Rc<LogEntryViewModel> {
        at(&self.vm.entries, index)
    }

    #[track_caller]
    pub fn select(&self, index: usize) {
        let entry = self.entry(index);
        self.vm.selected_entry.set(Some(entry));
    }

    #[track_caller]
    pub fn selected(&self) -> Rc<LogEntryViewModel> {
        self.vm.selected_entry.get().expect("aucune ligne choisie")
    }

    pub fn status(&self) -> String {
        self.vm.status.get()
    }

    #[track_caller]
    pub fn confirmation(&self) -> radio_client_presentation::services::ConfirmRequest {
        self.dialogs.confirmations.borrow().last().cloned().expect("aucune confirmation")
    }
}
