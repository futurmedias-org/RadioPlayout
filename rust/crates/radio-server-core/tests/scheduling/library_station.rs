//! Station « RADIO » des tests de service (Paris, 300 titres, jingles), ses horloges et ses grilles ; entrelacement force de deux ecritures.
#![allow(dead_code)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::TimeDelta;
use radio_automation::EntryTiming;
use radio_automation::actions::{ActionList, PlayoutAction};
use radio_contracts::{
    ClockDto, ClockSlotDto, ClockSlotKind, DateTime, GenerationReportDto, GridAssignmentDto, InsertPosition, ItemKind, LogEntryDto,
    LogHourDto, LogListDto, MusicTemplateDto, MusicTemplateSlotDto, PickSourceDto, ScheduleKind,
};
use radio_server_core::CoreError;
use radio_server_core::scheduling::log_loader::LoaderPlaylist;
use radio_server_core::scheduling::scheduling_service::{GenerationOptions, TestHook};
use radio_server_core::scheduling::{LogLoader, SchedulingError, SchedulingService};
use radio_server_data::{
    Category, ClockSlot, EventRow, GridAssignment, GridException, LogEntryRow, LogHourRow, MediaItem, MusicTemplate, RadioDb,
    RadioDbContext, Station, hash_path, params,
};

use super::support::MemoryStore;
use crate::common::TestDatabase;

/// Liste principale.
pub const MAIN: i32 = LogListDto::MAIN_ID;

pub fn hours(n: i64) -> TimeDelta {
    TimeDelta::hours(n)
}

pub fn minutes(n: i64) -> TimeDelta {
    TimeDelta::minutes(n)
}

/// Le refus d'une operation de programmation, en [`CoreError`] : pour `refused` et `invalid`.
pub fn core<T>(result: Result<T, SchedulingError>) -> radio_server_core::Result<T> {
    result.map_err(CoreError::from)
}

/// `Should().ThrowAsync<KeyNotFoundException>()` : le texte du refus.
#[track_caller]
pub fn not_found<T>(result: Result<T, SchedulingError>) -> String {
    match core(result) {
        Err(CoreError::NotFound(text)) => text,
        Err(other) => panic!("NotFound attendue, recu {other:?}"),
        Ok(_) => panic!("NotFound attendue"),
    }
}

/// Toutes les listes, graine donnee.
pub fn all_lists(seed: i32) -> GenerationOptions {
    GenerationOptions {
        all_lists: true,
        ..seeded(seed)
    }
}

pub fn seeded(seed: i32) -> GenerationOptions {
    GenerationOptions {
        seed: Some(seed),
        ..Default::default()
    }
}

/// Une liste seule, graine donnee.
pub fn list_only(seed: i32, log_list_id: i32) -> GenerationOptions {
    GenerationOptions {
        log_list_id,
        ..seeded(seed)
    }
}

// ------------------------------------------------------------------ horloges, sequences, grilles

pub fn source(category: i32) -> PickSourceDto {
    PickSourceDto {
        category_id: Some(category),
        ..Default::default()
    }
}

pub fn slot(position: i32, kind: ClockSlotKind, label: &str) -> ClockSlotDto {
    ClockSlotDto {
        position,
        kind,
        label: Some(label.into()),
        ..Default::default()
    }
}

/// Repere a l'instant donne ; `timing` : 1 heure fixe, 2 souple.
pub fn marker(position: i32, offset_ms: i32, timing: i32) -> ClockSlotDto {
    ClockSlotDto {
        position,
        kind: ClockSlotKind::Marker,
        offset_ms,
        timing,
        ..Default::default()
    }
}

pub fn item(position: i32, label: &str, media_item_id: i64) -> ClockSlotDto {
    ClockSlotDto {
        media_item_id: Some(media_item_id),
        ..slot(position, ClockSlotKind::Item, label)
    }
}

pub fn fill(position: i32, label: &str, source: PickSourceDto) -> ClockSlotDto {
    ClockSlotDto {
        source,
        ..slot(position, ClockSlotKind::Fill, label)
    }
}

pub fn fill_until(position: i32, label: &str, source: PickSourceDto, until_ms: i32) -> ClockSlotDto {
    ClockSlotDto {
        fill_until_ms: Some(until_ms),
        ..fill(position, label, source)
    }
}

/// Creneau « Bloc de séquence » qui cite la sequence.
pub fn block(position: i32, sequence: i32) -> ClockSlotDto {
    ClockSlotDto {
        music_template_id: Some(sequence),
        ..slot(position, ClockSlotKind::Template, "Bloc")
    }
}

pub fn clock(station_id: i32, code: &str, name: &str, slots: Vec<ClockSlotDto>) -> ClockDto {
    ClockDto {
        station_id,
        code: code.into(),
        name: name.into(),
        slots,
        ..Default::default()
    }
}

/// Sequence d'un seul creneau, tire dans `category`.
pub fn sequence(station_id: i32, code: &str, name: &str, category: i32) -> MusicTemplateDto {
    MusicTemplateDto {
        station_id,
        code: code.into(),
        name: name.into(),
        slots: vec![MusicTemplateSlotDto {
            label: Some("Musique".into()),
            source: source(category),
            ..Default::default()
        }],
        ..Default::default()
    }
}

pub fn cell(day_of_week: i32, hour: i32, clock_id: i32) -> GridAssignmentDto {
    GridAssignmentDto {
        day_of_week,
        hour,
        clock_id,
        ..Default::default()
    }
}

/// La meme horloge toute la semaine dans une liste.
pub fn week(clock_id: i32, log_list_id: i32) -> Vec<GridAssignmentDto> {
    let day = |d| {
        (0..24).map(move |h| GridAssignmentDto {
            log_list_id,
            ..cell(d, h, clock_id)
        })
    };
    (0..7).flat_map(day).collect()
}

pub fn ids(entries: &[LogEntryDto]) -> Vec<i64> {
    entries.iter().map(|e| e.id).collect()
}

pub fn media_ids(entries: &[LogEntryDto]) -> Vec<Option<i64>> {
    entries.iter().map(|e| e.media_item_id).collect()
}

/// Tous les textes de conflit, pour les messages d'echec.
pub fn messages(report: &GenerationReportDto) -> String {
    let texts: Vec<&str> = report.conflicts.iter().map(|c| c.message.as_str()).collect();
    texts.join(" | ")
}

// ------------------------------------------------------------------ la station

pub struct LibraryStation {
    base: TestDatabase,
    pub id: i32,
    pub music: i32,
    pub jingles: i32,
    /// Categorie des spots ([`LibraryStation::with_spots`]).
    pub spots: i32,
    /// Le premier jingle.
    pub jingle: i64,
}

fn media(station_id: i32, category: i32, kind: ItemKind, path: String, title: String, seconds: i32) -> MediaItem {
    MediaItem {
        station_id,
        category_id: Some(category),
        kind,
        file_path_hash: hash_path(&path),
        file_path: path,
        title,
        duration_ms: seconds * 1000,
        search_text: "x".into(),
        ..Default::default()
    }
}

/// Le titre `i` de la mediatheque : 180 a 240 s, `artists` artistes, albums de douze titres, enchainement 4 s avant la fin.
fn song(station_id: i32, category: i32, i: i32, artists: i32, path: String, title: String) -> MediaItem {
    let seconds = 180 + (i * 7) % 61;
    MediaItem {
        artist: format!("Artiste {:03}", i % artists),
        album: Some(format!("Album {}", i / 12)),
        year: Some(1980 + i % 45),
        energy: Some(1 + i % 10),
        auto_cue_out_ms: Some(seconds * 1000),
        auto_segue_ms: Some(seconds * 1000 - 4000),
        ..media(station_id, category, ItemKind::Music, path, title, seconds)
    }
}

pub async fn add_station_named(db: &RadioDb, code: &str, name: &str) -> i32 {
    let mut station = Station {
        code: code.into(),
        name: name.into(),
        time_zone: "Europe/Paris".into(),
        ..Default::default()
    };
    db.context().add(&mut station).await.unwrap();
    station.id
}

pub async fn add_category_of(db: &RadioDb, station_id: i32, code: &str, kind: ItemKind) -> i32 {
    let mut category = Category {
        station_id,
        code: code.into(),
        name: code.into(),
        kind,
        ..Default::default()
    };
    db.context().add(&mut category).await.unwrap();
    category.id
}

/// Titres `offset`..`offset + n` d'une station.
pub async fn add_songs(db: &RadioDb, station_id: i32, category: i32, n: i32, artists: i32, offset: i32) {
    let one = |i: i32| {
        let path = format!("/m/{:06}.flac", offset + i);
        song(station_id, category, i, artists, path, format!("Titre {i:04}"))
    };
    let mut songs: Vec<MediaItem> = (0..n).map(one).collect();
    db.context().add_range(&mut songs).await.unwrap();
}

impl LibraryStation {
    /// La station sans mediatheque : ses categories de musique et de jingles.
    pub async fn empty() -> Self {
        let base = TestDatabase::new().await;
        let id = add_station_named(&base.db, "RADIO", "Ma radio").await;
        let music = add_category_of(&base.db, id, "MUS", ItemKind::Music).await;
        let jingles = add_category_of(&base.db, id, "JIN", ItemKind::Jingle).await;
        LibraryStation {
            base,
            id,
            music,
            jingles,
            spots: 0,
            jingle: 0,
        }
    }

    /// 300 titres de 40 artistes et trois jingles de 8 s.
    pub async fn new() -> Self {
        let mut st = Self::empty().await;
        add_songs(st.db(), st.id, st.music, 300, 40, 0).await;
        let jingle = |j| media(st.id, st.jingles, ItemKind::Jingle, format!("/j/{j}.wav"), format!("Jingle {j}"), 8);
        let mut jingles: Vec<MediaItem> = (0..3).map(jingle).collect();
        st.context().add_range(&mut jingles).await.unwrap();
        st.jingle = jingles[0].id;
        st
    }

    /// La meme, avec la programmation par defaut sur toute la grille.
    pub async fn programmed() -> Self {
        let st = Self::new().await;
        st.default_programming().await;
        st
    }

    /// `GenerationStation` : programmation par defaut, et deux ecrans d'un jingle a heure fixe, sans evenement qui les insere.
    pub async fn with_screens() -> Self {
        let st = Self::programmed().await;
        let svc = st.service();
        for (code, name, minute) in [("pub15", "Écran pub H15", 15), ("pub45", "Écran pub H45", 45)] {
            let list = svc.save_list(&st.list(code, name, minute, None)).await.unwrap();
            let spot = ClockSlotDto {
                offset_ms: minute * 60_000,
                timing: 1,
                ..item(0, "spot", st.jingle)
            };
            let clock = ClockDto {
                log_list_id: list.id,
                ..clock(st.id, &code.to_uppercase(), name, vec![spot])
            };
            let clock = svc.save_clock(&clock, None).await.unwrap();
            svc.set_grid(st.id, &week(clock.id, list.id)).await.unwrap();
        }
        st
    }

    /// 300 titres, trois jingles de 3 s, douze spots de 20 a 35 s ; pas d'horloge.
    pub async fn with_spots() -> Self {
        let mut st = Self::empty().await;
        st.spots = add_category_of(st.db(), st.id, "PUB", ItemKind::Ad).await;
        let one = |i| song(st.id, st.music, i, 40, format!("/m/{i:05}.wav"), format!("m {i:04}"));
        let mut items: Vec<MediaItem> = (0..300).map(one).collect();
        let short = |category, kind, prefix: &str, i: i32, seconds: i32| MediaItem {
            energy: Some(1 + i % 10),
            auto_cue_out_ms: Some(seconds * 1000),
            ..media(
                st.id,
                category,
                kind,
                format!("/{prefix}/{i:05}.wav"),
                format!("{prefix} {i:04}"),
                seconds,
            )
        };
        items.extend((0..3).map(|i| short(st.jingles, ItemKind::Jingle, "j", i, 3)));
        items.extend((0..12).map(|i| short(st.spots, ItemKind::Ad, "p", i, 20 + i * 3 % 16)));
        st.context().add_range(&mut items).await.unwrap();
        st.jingle = items[300].id;
        st
    }

    pub fn db(&self) -> &RadioDb {
        &self.base.db
    }

    pub fn context(&self) -> RadioDbContext {
        self.base.db.context()
    }

    pub fn service(&self) -> SchedulingService {
        SchedulingService::new(self.base.db.clone())
    }

    pub fn loader(&self) -> LogLoader {
        LogLoader::new(self.base.db.clone())
    }

    pub fn store(&self) -> Arc<dyn LoaderPlaylist> {
        Arc::new(MemoryStore::new(self.id, &self.base.db))
    }

    pub async fn default_programming(&self) -> ClockDto {
        self.service().create_default_programming(self.id, "STD").await.unwrap()
    }

    /// Une liste d'ecran, inseree a la minute donnee.
    pub fn list(&self, code: &str, name: &str, minute: i32, target_ms: Option<i32>) -> LogListDto {
        LogListDto {
            station_id: self.id,
            code: code.into(),
            name: name.into(),
            insert_offset_min: Some(minute),
            sort_order: minute,
            target_ms,
            ..Default::default()
        }
    }

    /// Un ecran pub complet : sa liste, son horloge (jingle, spots jusqu'a la duree cible, jingle) sur toute la grille et, si `inserted`, l'evenement qui l'insere a sa
    /// minute. Rend sa liste.
    pub async fn ad_screen(&self, code: &str, name: &str, minute: i32, target_ms: i32, inserted: bool) -> i32 {
        let svc = self.service();
        let list = svc.save_list(&self.list(code, name, minute, Some(target_ms))).await.unwrap().id;
        let slots = vec![
            item(0, "DECRO", self.jingle),
            fill(1, "Spots", source(self.spots)),
            item(2, "RACCRO", self.jingle),
        ];
        let screen = ClockDto {
            log_list_id: list,
            ..clock(self.id, &format!("E{code}"), &format!("Écran {code}"), slots)
        };
        let screen = svc.save_clock(&screen, None).await.unwrap().id;
        svc.set_grid(self.id, &week(screen, list)).await.unwrap();
        if inserted {
            let insert = PlayoutAction::InsertList {
                list: code.into(),
                position: InsertPosition::Next,
                timing: EntryTiming::Normal,
                offset_seconds: 0,
            };
            let name = format!("Écran {code}");
            let mut event = EventRow {
                station_id: self.id,
                actions_xml: ActionList::new(Some(&name), vec![insert]).to_xml().unwrap(),
                name,
                schedule_kind: ScheduleKind::Daily.value(),
                days_mask: 127,
                hours_mask: 0xFF_FFFF,
                minutes: minute.to_string(),
                ..Default::default()
            };
            self.context().add(&mut event).await.unwrap();
        }
        list
    }

    /// Genere [from, from + n h[.
    pub async fn generate(&self, from: DateTime, n: i64, options: &GenerationOptions) -> GenerationReportDto {
        self.service().generate(self.id, from, from + hours(n), options).await.unwrap()
    }

    /// Une heure d'une liste, avec ses lignes.
    pub async fn hour_of(&self, list: i32, hour: DateTime) -> LogHourDto {
        self.service()
            .hour(self.id, hour, list)
            .await
            .unwrap()
            .expect("heure de log presente")
    }

    /// Une heure de la liste principale, avec ses lignes.
    pub async fn hour(&self, hour: DateTime) -> LogHourDto {
        self.hour_of(MAIN, hour).await
    }

    /// Les heures d'une liste sur [from, from + n h[, avec leurs lignes.
    pub async fn hours_of(&self, list: i32, from: DateTime, n: i64) -> Vec<LogHourDto> {
        self.service().hours(self.id, from, from + hours(n), true, list).await.unwrap()
    }

    /// Les lignes en base d'une heure d'une liste, dans l'ordre.
    pub async fn rows_of(&self, list: i32, hour: DateTime) -> Vec<LogEntryRow> {
        let filter = "`LogHourId` IN (SELECT `Id` FROM `LogHours` WHERE `StationId` = ? AND `LogListId` = ? AND `HourStartUtc` = ?)";
        let mut db = self.context();
        let rows = db.query::<LogEntryRow>().filter(filter, params![self.id, list, hour]);
        rows.order_by("`Position`").to_list().await.unwrap()
    }

    pub async fn set_hour(&self, list: i32, hour: DateTime, set: &str) {
        let mut db = self.context();
        let row = db
            .query::<LogHourRow>()
            .filter("`LogListId` = ? AND `HourStartUtc` = ?", params![list, hour]);
        assert_eq!(row.update(set, params![]).await.unwrap(), 1);
    }

    pub async fn load_due(&self, loader: &LogLoader, store: &Arc<dyn LoaderPlaylist>, now: DateTime, horizon: TimeDelta) -> usize {
        loader.load_due_hours(self.id, store, now, horizon).await.unwrap()
    }
}

// ------------------------------------------------------------------ deux ecritures a la fois

/// Temps laisse a la seconde ecriture pour montrer qu'elle attend.
const HELD: Duration = Duration::from_millis(500);

/// Entrelacement force : `first` ecrit dans une transaction tenue ouverte (un poste arrete avant de valider) ; `second`, lancee alors, doit attendre sa fin. Rend le
/// resultat des deux.
pub async fn while_held<A, B: Send + 'static>(
    db: &RadioDb,
    first: impl AsyncFnOnce(&mut RadioDbContext) -> A,
    second: impl Future<Output = B> + Send + 'static,
) -> (A, B) {
    let mut held = db.context();
    held.begin_transaction().await.unwrap();
    let first = first(&mut held).await;
    let second = tokio::spawn(second);
    tokio::time::sleep(HELD).await;
    assert!(!second.is_finished(), "la seconde ecriture attend la fin de la premiere");
    held.commit().await.unwrap();
    (first, second.await.unwrap())
}

/// Crochet de test qui n'agit qu'au premier appel : ce qu'un autre poste fait au milieu d'une operation.
pub fn once<F: Future<Output = ()> + Send + 'static>(action: impl FnOnce() -> F + Send + 'static) -> TestHook {
    let action = Mutex::new(Some(action));
    Arc::new(move || match action.lock().unwrap().take() {
        Some(action) => Box::pin(action()),
        None => Box::pin(async {}),
    })
}

/// Aucune case, exception ni creneau ne cite une sequence supprimee.
pub async fn assert_no_dangling_reference(db: &RadioDb, sequence_id: i32) {
    let mut db = db.context();
    let known = db.query::<MusicTemplate>().filter("`Id` = ?", params![sequence_id]);
    if known.any().await.unwrap() {
        return;
    }
    let citing = || params![sequence_id];
    let cells = db.query::<GridAssignment>().filter("`MusicTemplateId` = ?", citing());
    assert_eq!(cells.count().await.unwrap(), 0, "aucune case ne cite une séquence supprimée");
    let dates = db.query::<GridException>().filter("`MusicTemplateId` = ?", citing());
    assert_eq!(dates.count().await.unwrap(), 0, "aucune exception ne cite une séquence supprimée");
    let slots = db.query::<ClockSlot>().filter("`MusicTemplateId` = ?", citing());
    assert_eq!(slots.count().await.unwrap(), 0, "aucun créneau ne cite une séquence supprimée");
}
