//! Porte de `FreeHourSecoursTests.cs` (complement ADR-0011 du 2026-11-17) : le serveur tombe pendant une heure libre, le secours prend la main avec ce qu'il lit en base,
//! sur le vrai moteur en temps simule. Rien ne coupe l'heure libre au top : l'heure suivante reprend a sa fin, sur la ligne prevue a cet instant, chargee par le serveur
//! ou non. Une station sans heure libre joue comme avant (le top coupe).

use std::sync::Arc;
use std::time::Duration;

use chrono::TimeDelta;
use radio_audio::TimeSpan;
use radio_automation::{EntryEvent, EntryEventKind};
use radio_contracts::DateTime;
use radio_server_core::scheduling::log_loader::LoaderPlaylist;
use radio_server_core::scheduling::scheduling_service::{Author, GenerationOptions};
use radio_server_core::scheduling::{LogLoader, SchedulingService};
use radio_server_core::secours::{SecoursPlan, SecoursPlaylist, SecoursReader, SecoursStationInfo};
use radio_server_core::{DurableWriter, PlaylistStore};

use crate::air::AirSimulation;
use crate::common::playout::fast_writer;
use crate::data::{paris, t0};
use crate::station::{FreeHourStation, SHOW_TITLE};

/// 59:15, fin a +63:20.
const REAL_SHOW_MS: i64 = 3_555_000;

fn min(minutes: i64) -> TimeDelta {
    TimeDelta::minutes(minutes)
}

fn sec(seconds: i64) -> TimeDelta {
    TimeDelta::seconds(seconds)
}

/// L'heure d'avant.
fn p() -> DateTime {
    t0() - min(60)
}

/// L'heure faite a la main.
fn h() -> DateTime {
    t0()
}

/// L'heure suivante.
fn y() -> DateTime {
    t0() + min(60)
}

/// Fin prevue de l'emission.
fn resume_at() -> DateTime {
    y() + sec(200)
}

#[track_caller]
fn assert_near(got: DateTime, expected: DateTime, ms: i64, why: &str) {
    let gap = (got - expected).abs();
    assert!(gap < TimeDelta::milliseconds(ms), "{why} : {got} au lieu de {expected}");
}

/// Le serveur d'une station : playlist en base et chargeur.
struct Server {
    writer: Arc<DurableWriter>,
    store: Arc<PlaylistStore>,
    port: Arc<dyn LoaderPlaylist>,
    loader: LogLoader,
    station_id: i32,
}

impl Server {
    async fn new(st: &FreeHourStation) -> Self {
        let writer = fast_writer(st.db());
        let store = Arc::new(PlaylistStore::new(st.station_id, st.db(), Arc::clone(&writer)));
        store.load().await.unwrap();
        Server {
            writer,
            port: store.clone(),
            store,
            loader: st.loader(),
            station_id: st.station_id,
        }
    }

    /// Chargeur toutes les 30 s et garde a chaque changement de la playlist, comme la station.
    async fn run(&self, sim: &mut AirSimulation, until: DateTime) {
        let playlist = self.store.playlist();
        let mut next_load = sim.now();
        let mut version = None;
        let mut t = sim.now();
        while t < until {
            t = until.min(t + sec(1));
            sim.run_until(t);
            if sim.now() >= next_load {
                next_load = sim.now() + sec(30);
                self.load(sim.now(), min(15)).await;
                version = None;
            }
            if version != Some(playlist.version()) {
                let realigned = self.loader.realign_after_free_hours(self.station_id, &self.port, sim.now());
                realigned.await.unwrap();
                version = Some(playlist.version());
            }
        }
    }

    async fn load(&self, now: DateTime, horizon: TimeDelta) {
        let loaded = self.loader.load_due_hours(self.station_id, &self.port, now, horizon);
        loaded.await.unwrap();
    }

    async fn stop(&self) {
        assert!(self.writer.flush(Duration::from_secs(10)).await);
        self.writer.dispose().await;
    }
}

/// La journee preparee en base.
async fn prepare(free: bool) -> FreeHourStation {
    let st = FreeHourStation::new().await;
    let service: SchedulingService = st.service();
    service.create_default_programming(st.station_id, "STD").await.unwrap();
    let options = GenerationOptions {
        seed: Some(3),
        ..Default::default()
    };
    service.generate(st.station_id, p(), h() + min(240), &options).await.unwrap();
    let xml = st.show_hour_xml(REAL_SHOW_MS, None, None);
    service.import_hour(st.station_id, h(), &xml, 0, Author::default()).await.unwrap();
    if free {
        let author = Author::new("test", None);
        service
            .set_hour_free(st.station_id, h(), true, p() - min(60), author)
            .await
            .unwrap();
    }
    st
}

/// Le serveur tient l'antenne depuis `from`, puis tombe a `until`, playlist ecrite en base.
async fn server_until(st: &FreeHourStation, from: DateTime, until: DateTime) {
    let server = Server::new(st).await;
    server.load(from, min(5)).await;
    let mut sim = AirSimulation::on(Arc::clone(server.store.playlist()), from);
    sim.engine.play_next();
    server.run(&mut sim, until).await;
    server.stop().await;
}

async fn plan_at(st: &FreeHourStation, now: DateTime) -> SecoursPlan {
    let info = SecoursStationInfo {
        id: st.station_id,
        code: "RADIO".into(),
        name: "Ma radio".into(),
        time_zone: paris(),
    };
    SecoursReader::new(st.db()).read_plan(&info, now, 3).await.unwrap()
}

/// Le secours prend la main a `at` et tient l'antenne jusqu'a `until` ; il relit les heures du log toutes les 30 s.
async fn secours(st: &FreeHourStation, at: DateTime, until: DateTime) -> AirSimulation {
    let live = SecoursReader::new(st.db()).read_live(st.station_id, at).await.unwrap();
    let lines = SecoursPlaylist::default();
    lines.start(&live, Some(&plan_at(st, at).await), at);
    let mut sim = AirSimulation::on(Arc::clone(lines.playlist()), at);
    sim.engine.resume_after_restart(None, Some(TimeSpan::from_millis(300)), true);
    let mut next_plan = at + sec(30);
    let mut t = sim.now();
    while t < until {
        t = until.min(t + sec(1));
        sim.run_until(t);
        if sim.now() >= next_plan {
            next_plan = sim.now() + sec(30);
            lines.add_hours(&plan_at(st, sim.now()).await.hours, sim.now());
        }
    }
    sim
}

fn show_events(sim: &AirSimulation) -> Vec<EntryEvent> {
    let mut events = sim.events();
    events.retain(|e| e.entry.title == SHOW_TITLE);
    events
}

#[track_caller]
fn assert_show_never_cut(sim: &AirSimulation) {
    let cut = show_events(sim).iter().any(|e| e.kind == EntryEventKind::Cut);
    assert!(!cut, "rien ne coupe l'heure libre au top");
}

#[track_caller]
fn show_end(sim: &AirSimulation) -> DateTime {
    let ends = show_events(sim).into_iter().filter(|e| e.kind == EntryEventKind::Ended);
    let ends: Vec<DateTime> = ends.map(|e| e.at_utc).collect();
    assert_eq!(ends.len(), 1);
    ends[0]
}

fn started_in(sim: &AirSimulation, hour: DateTime) -> Vec<EntryEvent> {
    let mut events = sim.events();
    events.retain(|e| e.kind == EntryEventKind::Started && e.entry.log_hour_utc == Some(hour));
    events
}

/// La ligne prevue a la fin de l'emission part a cet instant.
async fn assert_next_hour_resumes(st: &FreeHourStation, sim: &AirSimulation) {
    let rows = st.rows(y()).await;
    let planned = rows.iter().rfind(|r| r.scheduled_at_utc <= resume_at()).unwrap();
    let started = started_in(sim, y()).into_iter().find(|e| e.entry.title == planned.title);
    let started = started.unwrap_or_else(|| panic!("la ligne prevue a la fin (« {} ») passe", planned.title));
    assert_near(started.at_utc, resume_at(), 100, "l'heure suivante reprend a la fin de l'emission");
}

#[track_caller]
fn assert_nothing_before_the_resume(sim: &AirSimulation) {
    let early = started_in(sim, y()).iter().any(|e| e.at_utc < resume_at() - sec(1));
    assert!(!early, "ni le top ni rien de prevu avant la reprise ne passe");
}

async fn assert_show_passes_whole_and_the_next_hour_resumes_at_its_end(st: &FreeHourStation, sim: &AirSimulation) {
    assert_show_never_cut(sim);
    assert_near(show_end(sim), resume_at(), 1000, "l'emission passe en entier");
    assert_next_hour_resumes(st, sim).await;
    assert_nothing_before_the_resume(sim);
    assert_eq!(sim.silent_blocks, [], "la ligne de reprise enchaine au segue de l'emission");
}

#[tokio::test]
async fn the_secours_taking_over_during_a_free_hour_before_the_next_hour_is_loaded_never_cuts_it_at_the_top() {
    let st = prepare(true).await;
    server_until(&st, h(), h() + min(30)).await;
    assert_eq!(st.hour_state(y()).await, 0, "l'heure suivante n'est pas encore chargee");
    let sim = secours(&st, h() + min(30), y() + min(10)).await;
    assert_show_passes_whole_and_the_next_hour_resumes_at_its_end(&st, &sim).await;
}

#[tokio::test]
async fn the_secours_taking_over_after_the_next_hour_was_aligned_by_the_server_plays_the_same_chronology() {
    let st = prepare(true).await;
    server_until(&st, h(), h() + min(50)).await;
    assert_eq!(st.hour_state(y()).await, 1, "chargee, calee par le serveur a H:45");
    let sim = secours(&st, h() + min(50), y() + min(10)).await;
    assert_show_passes_whole_and_the_next_hour_resumes_at_its_end(&st, &sim).await;
}

#[tokio::test]
async fn the_secours_taking_over_before_the_free_hour_is_loaded_plays_it_from_its_top_and_resumes_the_next_hour_at_its_end() {
    let st = prepare(true).await;
    server_until(&st, p(), p() + min(40)).await;
    assert_eq!(st.hour_state(h()).await, 0, "l'heure libre n'est pas encore chargee");
    let sim = secours(&st, p() + min(40), y() + min(10)).await;
    assert_near(started_in(&sim, h())[0].at_utc, h(), 50, "l'heure libre part a son top");
    let cut = sim
        .events()
        .iter()
        .any(|e| e.entry.log_hour_utc == Some(h()) && e.kind == EntryEventKind::Cut);
    assert!(!cut);
    // Le trou avant le top de l'heure libre (pas de bouche-trou sur le secours) n'est pas l'objet du test.
    assert!(sim.silent_blocks.iter().all(|t| *t < h()));
    assert_near(show_end(&sim), resume_at(), 1000, "l'emission passe en entier");
    assert_next_hour_resumes(&st, &sim).await;
}

/// Le secours a tenu l'antenne jusque pendant le debordement : le serveur reprend la ou il en est.
#[tokio::test]
async fn the_server_coming_back_during_the_overrun_after_the_secours_resumes_the_show_and_the_next_hour_at_its_end() {
    let st = prepare(true).await;
    server_until(&st, h(), h() + min(30)).await;
    let back = y() + min(1);
    assert_show_never_cut(&secours(&st, h() + min(30), back).await);

    let server = Server::new(&st).await;
    let mut sim = AirSimulation::on(Arc::clone(server.store.playlist()), back);
    sim.engine
        .resume_after_restart(Some(h() + min(30)), Some(TimeSpan::from_secs(1)), true);
    server.run(&mut sim, y() + min(10)).await;
    server.stop().await;

    let events = sim.events();
    let first = events.iter().find(|e| e.kind == EntryEventKind::Started).unwrap();
    assert_eq!(first.entry.title, SHOW_TITLE, "l'emission reprend la ou le secours l'a menee");
    assert_show_never_cut(&sim);
    assert_next_hour_resumes(&st, &sim).await;
    assert_nothing_before_the_resume(&sim);
    assert!(sim.silent_blocks.iter().all(|t| *t <= back + sec(2)));
}

#[tokio::test]
async fn without_a_free_hour_the_secours_plays_the_next_top_at_its_hour_exactly_as_before() {
    let st = prepare(false).await;
    server_until(&st, h(), h() + min(30)).await;
    let plan = plan_at(&st, h() + min(30)).await;
    assert!(plan.free_hours.is_empty());
    assert!(plan.hours.iter().all(|h| !h.is_free));
    let sim = secours(&st, h() + min(30), y() + min(10)).await;
    let mut ends = show_events(&sim);
    ends.retain(|e| e.kind != EntryEventKind::Started);
    let ends: Vec<EntryEventKind> = ends.iter().map(|e| e.kind).collect();
    assert_eq!(
        ends,
        [EntryEventKind::Cut],
        "heure ordinaire : le top de l'heure suivante coupe l'emission"
    );
    assert_near(started_in(&sim, y())[0].at_utc, y(), 50, "le top part a son heure");
}
