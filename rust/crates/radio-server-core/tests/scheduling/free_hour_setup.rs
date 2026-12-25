//! Antenne d'une heure libre : la station du cas reel, sa playlist, son chargeur et la garde de recalage, menes comme par le service de la station.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::TimeDelta;
use radio_audio::TimeSpan;
use radio_automation::actions::ActionEngine;
use radio_automation::{Clock as _, EntryEvent, EntryEventKind, EntryTiming, GapFill, PlaylistEntry, PlayoutMode};
use radio_contracts::{CuePointsDto, DateTime, IncidentDto, ItemKind};
use radio_server_core::scheduling::log_loader::{EditContext, LoadedHourFree, LoaderPlaylist};
use radio_server_core::scheduling::scheduling_service::{Author, GenerationOptions};
use radio_server_core::scheduling::{LogLoader, SchedulingService};
use radio_server_core::{DurableWriter, DurableWriterOptions, PlaylistStore};
use radio_server_data::{LogEntryRow, LogHourRow, LogList, MediaItem, Value, params};
use radio_server_encoders::UtcNow;

use crate::air::AirSimulation;
use crate::data::t0;
use crate::station::{FreeHourStation, SHOW_TITLE, show_on_air};
use crate::support::MemoryStore;

/// Emission du cas reel, 59:15 : partie a +04:05, elle finit a +63:20.
pub const REAL_SHOW_MS: i64 = 3_555_000;

/// Midi, l'heure faite a la main.
pub fn h() -> DateTime {
    t0()
}

/// L'heure suivante.
pub fn y() -> DateTime {
    h() + min(60)
}

/// L'heure d'apres.
pub fn z() -> DateTime {
    h() + min(120)
}

pub fn min(minutes: i64) -> TimeDelta {
    TimeDelta::minutes(minutes)
}

pub fn sec(seconds: i64) -> TimeDelta {
    TimeDelta::seconds(seconds)
}

#[track_caller]
pub fn assert_near(got: DateTime, expected: DateTime, ms: i64, why: &str) {
    assert!(
        (got - expected).abs() < TimeDelta::milliseconds(ms),
        "{why} : {got} au lieu de {expected}"
    );
}

/// Rang de la ligne prevue a l'instant `at` : depart prevu au plus tard a cet instant, la derniere.
pub fn planned_index(rows: &[LogEntryRow], at: DateTime) -> usize {
    rows.iter().rposition(|r| r.scheduled_at_utc <= at).unwrap()
}

pub fn planned_at(rows: &[LogEntryRow], at: DateTime) -> &LogEntryRow {
    &rows[planned_index(rows, at)]
}

/// La seule fin (ou coupure) de la ligne.
#[track_caller]
pub fn end_of(sim: &AirSimulation, id: i64) -> EntryEvent {
    let ends = |e: &EntryEvent| e.entry.id == id && matches!(e.kind, EntryEventKind::Ended | EntryEventKind::Cut);
    let ends: Vec<EntryEvent> = sim.events().into_iter().filter(ends).collect();
    assert_eq!(ends.len(), 1, "une seule fin attendue pour la ligne {id}");
    ends.into_iter().next().unwrap()
}

/// Blocs muets hors de la pause voulue `[from, to[`.
pub fn silent_outside(sim: &AirSimulation, from: DateTime, to: DateTime) -> Vec<DateTime> {
    sim.silent_blocks.iter().copied().filter(|t| *t < from || *t >= to).collect()
}

/// La journee preparee : programmation par defaut, l'heure `hour` faite a la main, libre ou non.
pub struct Day {
    pub hour: DateTime,
    /// Heures generees avant et a partir de `hour`.
    pub before: i64,
    pub after: i64,
    pub show_ms: i64,
    /// Heure fixe interne posee sur le titre d'ouverture.
    pub hard_at_ms: Option<i32>,
    pub closing_ms: Option<i64>,
    pub free: bool,
}

impl Default for Day {
    fn default() -> Self {
        Day {
            hour: h(),
            before: 0,
            after: 4,
            show_ms: REAL_SHOW_MS,
            hard_at_ms: None,
            closing_ms: None,
            free: true,
        }
    }
}

pub struct Setup {
    pub st: FreeHourStation,
    pub service: SchedulingService,
    pub loader: LogLoader,
    pub store: Arc<MemoryStore>,
    /// Lignes touchees par la garde pendant [`run`](Self::run).
    pub guard_changes: usize,
    /// Moteur d'actions, qui fait un tour par seconde pendant [`run`](Self::run).
    pub actions: Option<Arc<ActionEngine>>,
    incidents: Arc<Mutex<Vec<IncidentDto>>>,
}

impl Setup {
    pub async fn new(day: Day) -> Self {
        let xml = |st: &FreeHourStation| st.show_hour_xml(day.show_ms, day.hard_at_ms, day.closing_ms);
        Self::with_hour(&day, xml).await
    }

    /// L'heure faite a la main vient de `xml`.
    pub async fn with_hour(day: &Day, xml: impl FnOnce(&FreeHourStation) -> String) -> Self {
        let st = FreeHourStation::new().await;
        let service = st.service();
        service.create_default_programming(st.station_id, "STD").await.unwrap();
        let options = GenerationOptions {
            seed: Some(3),
            ..Default::default()
        };
        let (from, to) = (day.hour - min(60 * day.before), day.hour + min(60 * day.after));
        service.generate(st.station_id, from, to, &options).await.unwrap();
        service
            .import_hour(st.station_id, day.hour, &xml(&st), 0, Author::default())
            .await
            .unwrap();
        let mut setup = Setup {
            loader: st.loader(),
            store: st.store(),
            service,
            st,
            guard_changes: 0,
            actions: None,
            incidents: Arc::default(),
        };
        if day.free {
            setup.mark_free(day.hour, day.hour - min(60)).await;
        }
        setup.restart_loader();
        setup
    }

    /// Marque libre une heure planifiee.
    pub async fn mark_free(&self, hour: DateTime, now: DateTime) {
        let author = Author::new("test", None);
        let marked = self
            .service
            .set_hour_free(self.st.station_id, hour, true, now, author)
            .await
            .unwrap();
        assert!(marked.is_free);
    }

    /// Un chargeur neuf, qui ne sait rien des heures libres.
    pub fn restart_loader(&mut self) {
        let raised = self.incidents.clone();
        self.loader = self.st.loader().with_incidents(Arc::new(move |i| raised.lock().unwrap().push(i)));
    }

    /// Redemarrage du serveur : la playlist est relue de la base (l'ecrire avant), le chargeur repart sans memoire.
    pub async fn restart(&mut self) {
        let writer = Arc::new(DurableWriter::new(self.st.db().clone(), DurableWriterOptions::default()));
        let reloaded = PlaylistStore::new(self.st.station_id, self.st.db(), writer).load().await.unwrap();
        self.store = self.st.store();
        self.store.edit(|list| *list = reloaded.with(std::mem::take));
        let highest = self.store.list().iter().map(|e| e.id).max().unwrap_or(0);
        while self.store.playlist().new_id() < highest {}
        self.restart_loader();
    }

    pub fn port(&self) -> Arc<dyn LoaderPlaylist> {
        self.store.clone()
    }

    pub fn incidents(&self) -> Vec<IncidentDto> {
        self.incidents.lock().unwrap().clone()
    }

    /// Messages des incidents.
    pub fn messages(&self) -> Vec<String> {
        self.incidents().into_iter().map(|i| i.message).collect()
    }

    pub async fn load(&self, now: DateTime, horizon: TimeDelta) -> usize {
        self.loader
            .load_due_hours(self.st.station_id, &self.port(), now, horizon)
            .await
            .unwrap()
    }

    /// Le passage de H:45 : l'heure qui commence dans le quart d'heure entre dans la playlist.
    pub async fn load_at_45(&self, hour: DateTime) -> usize {
        self.load(hour + min(45) + sec(10), min(15)).await
    }

    pub async fn realign(&self, now: DateTime) -> Option<usize> {
        self.loader
            .realign_after_free_hours(self.st.station_id, &self.port(), now)
            .await
            .unwrap()
    }

    /// Marque (ou demarque) libre une heure deja chargee.
    pub async fn mark_loaded(&self, hour: DateTime, free: bool, now: &UtcNow, context: Option<&EditContext>) -> LoadedHourFree {
        let port = self.port();
        let marked = self
            .loader
            .set_loaded_hour_free(self.st.station_id, &port, hour, free, now, context, None, None);
        marked.await.unwrap()
    }

    pub async fn rows(&self, hour: DateTime) -> Vec<LogEntryRow> {
        self.st.rows(hour).await
    }

    /// Change des colonnes d'une ligne de log.
    pub async fn update_row(&self, id: i64, set: &str, values: Vec<Value>) {
        let mut db = self.st.context();
        let one = db.query::<LogEntryRow>().filter("`Id` = ?", params![id]);
        assert_eq!(one.update(set, values).await.unwrap(), 1);
    }

    /// Change des colonnes d'une heure de la liste principale.
    pub async fn update_hour(&self, hour: DateTime, set: &str, values: Vec<Value>) {
        let mut db = self.st.context();
        let one = "`StationId` = ? AND `LogListId` = 0 AND `HourStartUtc` = ?";
        let one = db.query::<LogHourRow>().filter(one, params![self.st.station_id, hour]);
        assert_eq!(one.update(set, values).await.unwrap(), 1);
    }

    /// Lignes de l'heure dans la playlist.
    pub fn lines(&self, hour: DateTime) -> Vec<PlaylistEntry> {
        let mut list = self.store.list();
        list.retain(|e| e.log_hour_utc == Some(hour));
        list
    }

    /// Lignes en attente de l'heure dans la playlist.
    pub fn coming(&self, hour: DateTime) -> Vec<PlaylistEntry> {
        let mut list = self.lines(hour);
        list.retain(PlaylistEntry::is_pending);
        list
    }

    /// Heures imposees des lignes de l'heure dans la playlist.
    pub fn times(&self, hour: DateTime) -> Vec<(i64, EntryTiming, Option<DateTime>)> {
        self.lines(hour).iter().map(|e| (e.id, e.timing, e.fixed_time_utc)).collect()
    }

    /// Rang d'une ligne dans la playlist.
    pub fn index_of(&self, id: i64) -> usize {
        self.store.list().iter().position(|e| e.id == id).unwrap()
    }

    pub fn show(&self) -> PlaylistEntry {
        self.store.list().into_iter().find(|e| e.title == SHOW_TITLE).unwrap()
    }

    /// L'emission de l'heure a l'antenne depuis `started`, sans rejeu.
    pub fn show_on_air(&self, hour: DateTime, started: DateTime) {
        show_on_air(&self.store, hour, started);
    }

    /// Depart reel de la ligne de playlist reliee a la ligne de log.
    pub async fn start_of_row(&self, sim: &AirSimulation, row_id: i64) -> Option<DateTime> {
        let mut db = self.st.context();
        let one = db.query::<LogEntryRow>().filter("`Id` = ?", params![row_id]);
        let linked = one.column::<Option<i64>>("`PlaylistEntryId`").await.unwrap().flatten();
        sim.start_of(linked?)
    }

    /// Antenne simulee avec le bouche-trou de la station devant une heure fixe (titres synthetiques de 2 minutes).
    pub fn air(&self, start: DateTime) -> AirSimulation {
        self.air_with(start, Duration::ZERO)
    }

    /// `slow_filler` : le bouche-trou repond apres ce delai reel (une base lente, une machine chargee).
    pub fn air_with(&self, start: DateTime, slow_filler: Duration) -> AirSimulation {
        let sim = AirSimulation::on(self.store.shared(), start);
        let made = Mutex::new(0);
        sim.engine.set_gap_filler(Some(Arc::new(move |request| {
            std::thread::sleep(slow_filler);
            let mut made = made.lock().unwrap();
            let mut entries = Vec::new();
            let mut covered = 0.0;
            while covered < request.gap.total_seconds() + 5.0 {
                *made += 1;
                entries.push(PlaylistEntry {
                    fade_out_ms: 500,
                    ..synthetic(&format!("Bouche-trou {made}"), &format!("bt{made}"), 120_000)
                });
                covered += 120.0;
            }
            Ok(Some(GapFill {
                entries,
                source: Some("musique de secours".into()),
            }))
        })));
        sim
    }

    /// Fait tourner l'antenne : chargeur toutes les 30 s, garde a chaque changement de la playlist (en AUTO, hors pause), comme la station.
    pub async fn run(&mut self, sim: &mut AirSimulation, until: DateTime) {
        let mut next_load = sim.now();
        let mut version = None;
        // L'horloge du rejeu s'arrete au dernier bloc rendu (juste avant l'instant demande) : le pas suit son propre instant.
        let mut t = sim.now();
        while t < until {
            t = until.min(t + sec(1));
            sim.run_until(t);
            if let Some(actions) = &self.actions {
                actions.tick().await;
            }
            if sim.now() >= next_load {
                next_load = sim.now() + sec(30);
                self.load(sim.now(), min(15)).await;
                version = None;
            }
            let playlist = self.store.shared();
            if version != Some(playlist.version()) && !sim.engine.is_paused() && sim.engine.mode() == PlayoutMode::Auto {
                version = Some(playlist.version());
                let changed = self.realign(sim.now()).await.expect("porte du chargeur libre");
                self.guard_changes += changed;
                if changed > 0 {
                    version = Some(playlist.version());
                }
            }
        }
    }

    pub async fn media(&self, filter: &str) -> Vec<MediaItem> {
        let mut db = self.st.context();
        let filter = format!("`StationId` = ? AND {filter}");
        let items = db.query::<MediaItem>().filter(filter, params![self.st.station_id]);
        items.order_by("`Id`").to_list().await.unwrap()
    }

    /// Ecran pub « PUB50 » de quatre spots pour l'heure H, liste separee que son evenement inserera a :50. Rend le numero de la liste.
    pub async fn add_screen(&self) -> i32 {
        let list_id = self.add_list("PUB50", "Écran pub H50", 50).await;
        let spot = |(i, m): (usize, MediaItem)| LogEntryRow {
            station_id: self.st.station_id,
            position: i as i32,
            media_item_id: Some(m.id),
            kind: ItemKind::Ad,
            title: m.title,
            artist: m.artist,
            file_path: m.file_path,
            duration_ms: 30_000,
            cue_out_ms: Some(30_000),
            air_length_ms: 30_000,
            scheduled_at_utc: h() + min(50) + sec(30 * i as i64),
            ..Default::default()
        };
        let entries: Vec<LogEntryRow> = self.media("`Kind` = 4").await.into_iter().enumerate().map(spot).collect();
        let mut hour = LogHourRow {
            station_id: self.st.station_id,
            log_list_id: list_id,
            hour_start_utc: h(),
            clock_name: Some("Pub".into()),
            planned_ms: 30_000 * entries.len() as i32,
            entries,
            ..Default::default()
        };
        self.st.context().add(&mut hour).await.unwrap();
        list_id
    }

    pub async fn add_list(&self, code: &str, name: &str, minute: i32) -> i32 {
        let mut list = LogList {
            station_id: self.st.station_id,
            code: code.into(),
            name: name.into(),
            insert_offset_min: Some(minute),
            ..Default::default()
        };
        self.st.context().add(&mut list).await.unwrap();
        list.id
    }
}

/// Horloge arretee.
pub fn at(now: DateTime) -> UtcNow {
    Arc::new(move || now)
}

/// Horloge et engagements du moteur, comme les donne la station.
pub fn live(sim: &AirSimulation) -> (UtcNow, EditContext) {
    let (clock, engine) = (sim.clock.clone(), sim.engine.clone());
    (Arc::new(move || clock.utc_now()), Arc::new(move || engine.edit_context()))
}

/// Ligne hors log, fichier synthetique.
pub fn synthetic(title: &str, name: &str, ms: i32) -> PlaylistEntry {
    PlaylistEntry {
        title: title.into(),
        file_path: format!("sim:{ms}/{name}"),
        duration_ms: ms,
        cues: CuePointsDto {
            cue_out_ms: Some(ms),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Duree en temps du moteur.
pub fn span(ms: i64) -> TimeSpan {
    TimeSpan::from_millis(ms)
}
