//! Heures chargees dans la playlist d'un serveur : mise en place commune des tests de « Régénérer la suite » et de « Recharger l'heure ».

use std::collections::HashSet;
use std::sync::Arc;

use chrono::TimeDelta;
use radio_automation::actions::{ActionList, EventSchedule, PlayoutAction};
use radio_automation::{DateTimeSpans as _, EntryOrigin, EntryRef, EntryStatus, EntryTiming, PlaylistEntry};
use radio_contracts::{
    ClockDto, ClockSlotDto, ClockSlotKind, CuePointsDto, DateTime, EventDto, GridAssignmentDto, InsertPosition, ItemKind,
    LoadedHourLineDto, LoadedHourRegenerationDto, LoadedHourReloadDto, LogHourDto, LogListDto, PickSourceDto,
};
use radio_server_core::actions::EventService;
use radio_server_core::scheduling::loaded_hour_tail::project_starts;
use radio_server_core::scheduling::log_loader::{AirHeldBy, LoaderPlaylist, RegenerateRequest, ReloadRequest};
use radio_server_core::scheduling::scheduling_service::{Author, GenerationOptions, LoadedHourEdit};
use radio_server_core::scheduling::{LogLoader, SchedulingError, SchedulingService, scheduling_mapping as mapping};
use radio_server_data::{LogEntryRow, LogHourRow, MediaItem, RadioDb, hash_path, params};
use radio_server_encoders::UtcNow;

use super::air::AirSimulation;
use super::data::t0;
use super::station::FreeHourStation;
use super::support::MemoryStore;
use crate::common::sql;

pub const fn secs(n: i64) -> TimeDelta {
    TimeDelta::seconds(n)
}

pub const fn mins(n: i64) -> TimeDelta {
    TimeDelta::minutes(n)
}

/// L'heure qui suit [`t0`].
pub fn t1() -> DateTime {
    t0() + mins(60)
}

pub fn close(a: DateTime, b: DateTime, within: TimeDelta, why: &str) {
    assert!((a - b).abs() < within, "{why} : {a} au lieu de {b}");
}

/// Le refus contient tous ces morceaux.
pub fn refused(refusal: &Option<String>, parts: &[&str]) {
    let text = refusal.as_deref().expect("refus attendu");
    for part in parts {
        assert!(text.contains(part), "« {part} » absent de : {text}");
    }
}

/// L'edition du log est refusee, et dit tout cela.
pub fn edit_refused(edit: Result<LogHourDto, SchedulingError>, parts: &[&str]) {
    refused(&edit.err().map(|e| e.to_string()), parts);
}

pub fn ids<'a>(lines: impl IntoIterator<Item = &'a PlaylistEntry>) -> Vec<i64> {
    lines.into_iter().map(|e| e.id).collect()
}

pub fn line_ids<'a>(lines: impl IntoIterator<Item = &'a LoadedHourLineDto>) -> Vec<i64> {
    lines
        .into_iter()
        .map(|l| l.playlist_entry_id.expect("ligne sans identifiant"))
        .collect()
}

pub fn row_ids<'a>(rows: impl IntoIterator<Item = &'a LogEntryRow>) -> Vec<i64> {
    rows.into_iter().filter_map(|r| r.playlist_entry_id).collect()
}

pub fn index_of(list: &[PlaylistEntry], id: i64) -> usize {
    list.iter().position(|e| e.id == id).expect("ligne absente de la playlist")
}

fn cues(ms: i32) -> CuePointsDto {
    CuePointsDto {
        cue_out_ms: Some(ms),
        ..Default::default()
    }
}

/// Ligne ajoutee a la main par l'animateur.
pub fn manual(title: &str, seconds: i32) -> PlaylistEntry {
    let ms = seconds * 1000;
    PlaylistEntry {
        title: title.into(),
        artist: "Animateur".into(),
        file_path: format!("sim:{ms}/{title}"),
        duration_ms: ms,
        cues: cues(ms),
        origin: EntryOrigin::Manual,
        ..Default::default()
    }
}

/// Ligne de playlist d'une heure, sans base : [`log_row`] est sa ligne de log.
pub fn log_line(id: i64, hour: DateTime, seconds: i32) -> PlaylistEntry {
    PlaylistEntry {
        id,
        media_item_id: Some(id),
        title: format!("t{id}"),
        file_path: format!("/m/{id}.flac"),
        origin: EntryOrigin::Log,
        log_hour_utc: Some(hour),
        ..manual("", seconds)
    }
}

pub fn log_row(position: i32, playlist_id: i64, seconds: i32) -> LogEntryRow {
    LogEntryRow {
        position,
        playlist_entry_id: Some(playlist_id),
        media_item_id: Some(playlist_id),
        title: "t".into(),
        artist: "A".into(),
        file_path: format!("/m/{playlist_id}.flac"),
        duration_ms: seconds * 1000,
        cue_out_ms: Some(seconds * 1000),
        state: 1,
        ..Default::default()
    }
}

// ------------------------------------------------------------------ programmation

fn source(category_id: i32) -> PickSourceDto {
    PickSourceDto {
        category_id: Some(category_id),
        ..Default::default()
    }
}

fn slot(kind: ClockSlotKind, label: &str) -> ClockSlotDto {
    ClockSlotDto {
        kind,
        label: Some(label.into()),
        ..Default::default()
    }
}

/// Repere a cette minute (`timing` : 1 heure fixe, 2 souple).
pub fn marker(minute: i32, timing: i32) -> ClockSlotDto {
    ClockSlotDto {
        offset_ms: minute * 60_000,
        timing,
        ..slot(ClockSlotKind::Marker, "Repère")
    }
}

pub fn item(label: &str, media_id: i64) -> ClockSlotDto {
    ClockSlotDto {
        media_item_id: Some(media_id),
        ..slot(ClockSlotKind::Item, label)
    }
}

/// Element a l'heure fixe `minute`.
pub fn item_at(minute: i32, label: &str, media_id: i64) -> ClockSlotDto {
    ClockSlotDto {
        offset_ms: minute * 60_000,
        timing: 1,
        ..item(label, media_id)
    }
}

pub fn pick(label: &str, category_id: i32) -> ClockSlotDto {
    ClockSlotDto {
        source: source(category_id),
        ..slot(ClockSlotKind::Pick, label)
    }
}

pub fn fill(category_id: i32, until_ms: Option<i32>) -> ClockSlotDto {
    ClockSlotDto {
        source: source(category_id),
        fill_until_ms: until_ms,
        ..slot(ClockSlotKind::Fill, "Musique")
    }
}

/// Ecran `list_id` integre a l'heure, a heure fixe.
pub fn screen_slot(minute: i32, list_id: i32) -> ClockSlotDto {
    ClockSlotDto {
        offset_ms: minute * 60_000,
        timing: 1,
        log_list_id: Some(list_id),
        ..slot(ClockSlotKind::ListInsert, "Écran pub")
    }
}

/// Enregistre l'horloge et la pose sur toute la grille de sa liste (0 : la principale).
pub async fn use_clock(st: &FreeHourStation, code: &str, list_id: i32, slots: Vec<ClockSlotDto>) {
    let clock = ClockDto {
        station_id: st.station_id,
        code: code.into(),
        name: code.into(),
        slots: (0..).zip(slots).map(|(position, s)| ClockSlotDto { position, ..s }).collect(),
        log_list_id: list_id,
        ..Default::default()
    };
    let clock_id = st.service().save_clock(&clock, None).await.unwrap().id;
    let cell = |i: i32| GridAssignmentDto {
        day_of_week: i / 24,
        hour: i % 24,
        clock_id,
        log_list_id: list_id,
        ..Default::default()
    };
    let cells: Vec<_> = (0..7 * 24).map(cell).collect();
    st.service().set_grid(st.station_id, &cells).await.unwrap();
}

/// Station avec la programmation par defaut : heure fixe :00, jingle, remplissage ; repere souple :20, jingle, remplissage ; repere souple :40, jingle, remplissage.
pub async fn default_station() -> FreeHourStation {
    with_default(FreeHourStation::new().await).await
}

pub async fn with_default(st: FreeHourStation) -> FreeHourStation {
    st.service().create_default_programming(st.station_id, "STD").await.unwrap();
    st
}

/// Ajoute un element a la mediatheque.
pub async fn add_item(st: &FreeHourStation, kind: ItemKind, category_id: Option<i32>, title: &str, ms: i32) -> i64 {
    let path = format!("sim:{ms}/{title}");
    let mut item = MediaItem {
        station_id: st.station_id,
        category_id,
        kind,
        file_path_hash: hash_path(&path),
        file_path: path,
        title: title.into(),
        duration_ms: ms,
        auto_cue_out_ms: Some(ms),
        search_text: "x".into(),
        ..Default::default()
    };
    st.context().add(&mut item).await.unwrap();
    item.id
}

/// Categorie de douze spots de 20 a 35 s.
pub async fn add_spots(st: &FreeHourStation) -> i32 {
    let category = crate::common::add_category(st.db(), st.station_id, "SPOTS").await;
    for i in 0..12 {
        add_item(st, ItemKind::Ad, Some(category), &format!("p {i:04}"), (20 + i * 3 % 16) * 1000).await;
    }
    category
}

/// Liste d'ecran `PUB<minute>` (jingle, spots, jingle) sur toute la grille : son identifiant.
pub async fn add_screen(st: &FreeHourStation, spots: i32, minute: i32, target_ms: i32) -> i32 {
    let list = LogListDto {
        station_id: st.station_id,
        code: format!("PUB{minute}"),
        name: format!("Ecran pub H{minute}"),
        insert_offset_min: Some(minute),
        sort_order: minute,
        target_ms: Some(target_ms),
        ..Default::default()
    };
    let list = st.service().save_list(&list).await.unwrap().id;
    let slots = vec![item("DECRO", st.top_id), fill(spots, None), item("RACCRO", st.top_id)];
    use_clock(st, &format!("EPUB{minute}"), list, slots).await;
    list
}

/// Evenement qui insere l'ecran `PUB<minute>` a sa minute.
pub async fn add_screen_event(st: &FreeHourStation, minute: i32) {
    let name = format!("Écran PUB{minute}");
    let insert = PlayoutAction::InsertList {
        list: format!("PUB{minute}"),
        position: InsertPosition::Next,
        timing: EntryTiming::Normal,
        offset_seconds: 0,
    };
    let actions = ActionList {
        name: Some(name.clone()),
        actions: vec![insert],
    };
    let event = EventDto {
        station_id: st.station_id,
        name,
        is_enabled: true,
        schedule: EventSchedule::hourly(&minute.to_string(), 0, 0).to_dto(),
        actions_xml: actions.to_xml().unwrap(),
        ..Default::default()
    };
    EventService::new(st.db()).save_event(&event, None).await.unwrap();
}

// ------------------------------------------------------------------ demandes

pub fn preview() -> RegenerateRequest {
    RegenerateRequest::default()
}

pub fn confirm(seed: Option<i32>) -> RegenerateRequest {
    RegenerateRequest {
        confirmed: true,
        requested_by: Some("steven".into()),
        seed,
        ..Default::default()
    }
}

pub fn confirm_preview(preview: &LoadedHourRegenerationDto, seed: Option<i32>) -> RegenerateRequest {
    RegenerateRequest {
        preview_token: preview.preview_token.clone(),
        ..confirm(seed)
    }
}

pub fn confirm_reload(preview: &LoadedHourReloadDto) -> ReloadRequest {
    ReloadRequest {
        confirmed: true,
        preview_token: preview.preview_token.clone(),
        requested_by: Some("steven".into()),
        requested_from: Some("poste 1".into()),
        ..Default::default()
    }
}

/// Reponse a « qui tient l'antenne ? » ; les tests y glissent aussi ce qui arrive juste avant la playlist.
pub fn held_by<F>(ask: impl Fn() -> F + Send + Sync + 'static) -> Option<AirHeldBy>
where
    F: Future<Output = Option<&'static str>> + Send + 'static,
{
    Some(Arc::new(move || {
        let answer = ask();
        Box::pin(async move { Ok(answer.await.map(str::to_owned)) })
    }))
}

/// La base tombe pendant l'ecriture du LOG : plus aucune ecriture des heures, jusqu'a [`restore_log`].
pub async fn cut_log(db: &RadioDb) {
    cut(db, "UPDATE ON `LogHours`").await;
}

/// Toute ecriture `what` echoue, jusqu'a [`restore_log`].
pub async fn cut(db: &RadioDb, what: &str) {
    let trigger = format!("CREATE TRIGGER `cut` BEFORE {what} BEGIN SELECT RAISE(ABORT, 'base injoignable'); END");
    sql(db, &trigger).await;
}

pub async fn restore_log(db: &RadioDb) {
    sql(db, "DROP TRIGGER `cut`").await;
}

// ------------------------------------------------------------------ station a l'antenne

/// Heures generees a partir de [`t0`], l'heure T0 chargee dans la playlist du serveur.
pub struct OnAir {
    pub st: FreeHourStation,
    pub svc: SchedulingService,
    pub store: Arc<MemoryStore>,
    pub loader: LogLoader,
}

impl OnAir {
    pub async fn load(st: FreeHourStation, hours: i64, seed: i32, all_lists: bool) -> Self {
        let s = Self::generate(st, hours, seed, all_lists).await;
        s.load_due(t0(), mins(5)).await;
        s
    }

    /// Les heures sont generees, rien n'est encore charge.
    pub async fn generate(st: FreeHourStation, hours: i64, seed: i32, all_lists: bool) -> Self {
        let options = GenerationOptions {
            seed: Some(seed),
            all_lists,
            ..Default::default()
        };
        let svc = st.service();
        svc.generate(st.station_id, t0(), t0() + mins(60 * hours), &options).await.unwrap();
        OnAir {
            svc,
            store: st.store(),
            loader: st.loader(),
            st,
        }
    }

    /// Avec l'heure suivante, chargee par « Charger l'heure suivante » a cette minute.
    pub async fn and_next(self, minute: i64) -> Self {
        let store = self.live_store();
        let next = self.loader.load_next_hour(self.st.station_id, &store, t0() + mins(minute));
        assert_eq!(next.await.unwrap().hour_start_utc, Some(t1()));
        self
    }

    /// Programmation par defaut, deux heures chargees.
    pub async fn two_hours(seed: i32) -> Self {
        Self::load(default_station().await, 2, seed, false).await.and_next(10).await
    }

    pub fn live_store(&self) -> Arc<dyn LoaderPlaylist> {
        self.store.clone()
    }

    pub async fn load_due(&self, now: DateTime, horizon: TimeDelta) {
        let store = self.live_store();
        let load = self.loader.load_due_hours(self.st.station_id, &store, now, horizon);
        load.await.unwrap();
    }

    pub fn list(&self) -> Vec<PlaylistEntry> {
        self.store.list()
    }

    pub fn ids(&self) -> Vec<i64> {
        ids(&self.list())
    }

    /// Lignes de l'heure, dans l'ordre de la playlist.
    pub fn of(&self, hour: DateTime) -> Vec<PlaylistEntry> {
        let mut list = self.list();
        list.retain(|e| e.log_hour_utc == Some(hour));
        list
    }

    pub fn pending(&self, hour: DateTime) -> Vec<PlaylistEntry> {
        let mut list = self.of(hour);
        list.retain(PlaylistEntry::is_pending);
        list
    }

    pub fn entry(&self, id: i64) -> PlaylistEntry {
        let mut list = self.list();
        list.swap_remove(index_of(&list, id))
    }

    pub fn insert(&self, index: usize, entry: PlaylistEntry) -> PlaylistEntry {
        self.store.playlist().insert(index, entry).snapshot()
    }

    pub fn start_of(&self, id: i64, now: DateTime) -> DateTime {
        project_starts(&self.list(), now)[&id]
    }

    /// Fin prevue de la derniere ligne de l'heure dans la playlist (lignes gardees comprises).
    pub fn projected_end(&self, hour: DateTime, now: DateTime) -> DateTime {
        let last = self.pending(hour).pop().unwrap();
        self.start_of(last.id, now).plus(last.air_length())
    }

    /// Marqueurs retouches dans l'editeur de mix.
    pub fn change_cues(&self, e: &PlaylistEntry, change: impl FnOnce(&mut CuePointsDto)) {
        let mut cues = e.cues.clone();
        change(&mut cues);
        assert!(self.store.playlist().update_cues(e.id, &cues, None));
    }

    pub fn retouch(&self, e: &PlaylistEntry) {
        self.change_cues(e, |c| c.cue_in_ms += 200);
    }

    /// L'heure `hour` joue sa ligne `k`, partie `early` avant son heure prevue ; les precedentes sont jouees.
    pub fn play_line(&self, hour: DateTime, k: usize, early: TimeDelta) -> PlaylistEntry {
        self.store.edit(|list| {
            let lines: Vec<&EntryRef> = list.iter().filter(|e| e.log_hour_utc() == Some(hour)).collect();
            for line in &lines[..k] {
                line.update(|e| {
                    e.status = EntryStatus::Played;
                    e.started_at_utc = e.scheduled_at_utc;
                    e.ended_at_utc = e.scheduled_at_utc.map(|at| at.plus(e.air_length()));
                });
            }
            lines[k].update(|e| {
                e.status = EntryStatus::Playing;
                e.started_at_utc = e.scheduled_at_utc.map(|at| at - early);
                e.air_anchor_utc = e.started_at_utc;
            });
            lines[k].snapshot()
        })
    }

    /// Les `played` premieres lignes de l'heure T0 sont passees, la suivante joue depuis `into` : « maintenant » et la ligne a l'antenne.
    pub fn air(&self, played: usize, into: TimeDelta) -> (DateTime, PlaylistEntry) {
        let playing = self.play_line(t0(), played, TimeDelta::zero());
        (playing.started_at_utc.unwrap() + into, playing)
    }

    /// L'antenne joue la ligne de l'heure T0 prevue a `at`, partie `early` plus tot.
    pub fn air_at(&self, at: DateTime, early: TimeDelta) -> PlaylistEntry {
        let k = self.of(t0()).iter().rposition(|e| e.scheduled_at_utc <= Some(at)).unwrap();
        self.play_line(t0(), k, early)
    }

    /// Le vrai moteur sur la playlist du serveur, parti au top de l'heure T0.
    pub fn simulation(&self) -> AirSimulation {
        let sim = AirSimulation::on(self.store.shared(), t0());
        sim.engine.play_next();
        sim
    }

    pub async fn try_regen(
        &self,
        hour: DateTime,
        now: DateTime,
        request: RegenerateRequest,
    ) -> Result<LoadedHourRegenerationDto, SchedulingError> {
        let clock: UtcNow = Arc::new(move || now);
        self.loader
            .regenerate_loaded_hour(self.st.station_id, &self.live_store(), hour, &clock, &request)
            .await
    }

    /// « Maintenant » fige pour le test (le chargeur le relit au moment de lire et de remplacer).
    pub async fn regen(&self, hour: DateTime, now: DateTime, request: RegenerateRequest) -> LoadedHourRegenerationDto {
        self.try_regen(hour, now, request).await.unwrap()
    }

    /// Une regeneration appliquee.
    pub async fn regenerated(&self, hour: DateTime, now: DateTime, request: RegenerateRequest) -> LoadedHourRegenerationDto {
        let res = self.regen(hour, now, request).await;
        assert!(res.applied, "{:?}", res.refusal);
        res
    }

    /// Un apercu de regeneration sans refus.
    pub async fn regen_preview(&self, hour: DateTime, now: DateTime) -> LoadedHourRegenerationDto {
        let res = self.regen(hour, now, preview()).await;
        assert_eq!(res.refusal, None);
        res
    }

    pub async fn reload(&self, hour: DateTime, now: DateTime, request: ReloadRequest) -> LoadedHourReloadDto {
        let clock: UtcNow = Arc::new(move || now);
        self.loader
            .reload_loaded_hour(self.st.station_id, &self.live_store(), hour, &clock, &request)
            .await
            .unwrap()
    }

    pub async fn reloaded(&self, hour: DateTime, now: DateTime, request: ReloadRequest) -> LoadedHourReloadDto {
        let res = self.reload(hour, now, request).await;
        assert!(res.applied, "{:?}", res.refusal);
        res
    }

    pub async fn reload_preview(&self, hour: DateTime, now: DateTime) -> LoadedHourReloadDto {
        let res = self.reload(hour, now, ReloadRequest::default()).await;
        assert_eq!(res.refusal, None);
        res
    }

    // -------------------------------------------------------------- log de l'heure

    pub async fn hour(&self, hour: DateTime) -> LogHourDto {
        self.svc.hour(self.st.station_id, hour, 0).await.unwrap().unwrap()
    }

    pub async fn rows(&self, hour: DateTime) -> Vec<LogEntryRow> {
        self.st.rows(hour).await
    }

    pub async fn row_of(&self, hour: DateTime, media_id: i64) -> LogEntryRow {
        let mut rows = self.rows(hour).await;
        rows.retain(|r| r.media_item_id == Some(media_id));
        assert_eq!(rows.len(), 1, "une seule ligne de log pour l'element {media_id}");
        rows.remove(0)
    }

    pub async fn conflicts(&self, hour: DateTime) -> Vec<radio_contracts::ScheduleConflictDto> {
        mapping::conflicts_from_json(&self.st.hour_row(hour).await.conflicts_json)
    }

    /// Change des colonnes de l'heure directement en base.
    pub async fn set_hour(&self, hour: DateTime, set: &str) {
        let mut db = self.st.context();
        let one = "`StationId` = ? AND `LogListId` = 0 AND `HourStartUtc` = ?";
        let row = db.query::<LogHourRow>().filter(one, params![self.st.station_id, hour]);
        assert_eq!(row.update(set, params![]).await.unwrap(), 1);
    }

    /// Change des colonnes d'une ligne de log directement en base.
    pub async fn set_row(&self, row_id: i64, set: &str) {
        let mut db = self.st.context();
        let row = db.query::<LogEntryRow>().filter("`Id` = ?", params![row_id]);
        assert_eq!(row.update(set, params![]).await.unwrap(), 1);
    }

    /// Ce que la route du log donne : l'etat des lignes de la playlist de ce serveur.
    pub fn live(&self, now: DateTime) -> LoadedHourEdit {
        LoadedHourEdit::new(Some(self.list()), now)
    }

    pub async fn remove_row(&self, row_id: i64, now: DateTime) -> Result<LogHourDto, SchedulingError> {
        self.svc
            .remove_entry(self.st.station_id, row_id, Author::default(), Some(&self.live(now)))
            .await
    }

    pub async fn insert_row(&self, hour: DateTime, position: i32, media_id: i64, now: DateTime) -> Result<LogHourDto, SchedulingError> {
        let live = self.live(now);
        self.svc
            .insert_entry(self.st.station_id, hour, position, media_id, 0, Author::default(), Some(&live))
            .await
    }

    pub async fn move_row(&self, row_id: i64, position: i32, now: DateTime) -> Result<LogHourDto, SchedulingError> {
        self.svc
            .move_entry(self.st.station_id, row_id, position, Author::default(), Some(&self.live(now)))
            .await
    }

    pub async fn replace_row(&self, row_id: i64, media_id: Option<i64>, now: DateTime) -> Result<LogHourDto, SchedulingError> {
        self.svc
            .replace_entry(self.st.station_id, row_id, media_id, None, Author::default(), Some(&self.live(now)))
            .await
    }

    /// Le titre de rang `skip` parmi ceux absents de tous les logs, de cette duree si elle est donnee.
    pub async fn fresh_music(&self, skip: usize, duration_ms: Option<i32>) -> i64 {
        let mut db = self.st.context();
        let used = db.query::<LogEntryRow>().filter("`MediaItemId` IS NOT NULL", params![]);
        let used: HashSet<i64> = used.columns::<i64>("`MediaItemId`").await.unwrap().into_iter().collect();
        let music = db
            .query::<MediaItem>()
            .filter(
                "`StationId` = ? AND `Kind` = ?",
                params![self.st.station_id, ItemKind::Music.value()],
            )
            .filter_if(duration_ms.is_some(), "`DurationMs` = ?", params![duration_ms])
            .order_by("`Id`");
        let mut free = music
            .columns::<i64>("`Id`")
            .await
            .unwrap()
            .into_iter()
            .filter(|id| !used.contains(id));
        free.nth(skip).expect("un titre absent des logs")
    }
}
