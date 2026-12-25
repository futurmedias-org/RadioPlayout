//! Porte de `SecoursPlayoutTests.cs`. Le moteur du secours, vrai moteur d'automation sur decodeur synthetique : position de reprise, reperes, gain, enchainement, fin
//! en fondu. Position calculee « exactement comme le serveur » : verifiee face a un vrai service d'antenne sur la meme base.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use radio_audio::testing::SyntheticDecoderFactory;
use radio_audio::{AudioEngineOptions, TimeSpan};
use radio_automation::{DateTimeSpans, EntryStatus, PlaylistEntry, SystemClock};
use radio_contracts::{CuePointsDto, DateTime};
use radio_server_core::StationPlayoutOptions;
use radio_server_core::secours::{
    LineStarted, SecoursLive, SecoursOptions, SecoursPlan, SecoursPlayout, SecoursReader, StreamSecoursPlayout,
};
use radio_server_data::{RadioDb, ReadOnlyCommandGuard};

use crate::common::playout::{Process, seed, server_options, wait_until};
use crate::common::{TestDatabase, add_station};
use crate::doubles::{info_of, live_of, log_hour, next, on_air, plan};

pub fn options(gain_db: f64) -> SecoursOptions {
    SecoursOptions {
        gain_db,
        check_files_exist: false,
        decoders: Some(Arc::new(SyntheticDecoderFactory::new())),
        engine: AudioEngineOptions {
            player_ring_seconds: 2,
            ..Default::default()
        },
        ..SecoursOptions::new("ffmpeg")
    }
}

struct Bench {
    playout: StreamSecoursPlayout,
    started: Arc<Mutex<Vec<(LineStarted, DateTime)>>>,
}

impl Bench {
    fn new() -> Self {
        Bench::with(7, 0.0)
    }

    fn with(station: i32, gain_db: f64) -> Self {
        let playout = StreamSecoursPlayout::new(info_of(station), Arc::new(options(gain_db)), Arc::new(SystemClock)).unwrap();
        let started = Arc::<Mutex<Vec<_>>>::default();
        let seen = Arc::clone(&started);
        playout
            .line_started()
            .subscribe(move |line| seen.lock().unwrap().push((line.clone(), DateTime::utc_now())));
        Bench { playout, started }
    }

    fn start(&self, lines: Vec<PlaylistEntry>, plan: Option<SecoursPlan>) {
        self.start_live(live_of(DateTime::utc_now(), lines), plan);
    }

    fn start_live(&self, live: SecoursLive, plan: Option<SecoursPlan>) {
        self.playout.start(&Arc::new(live), plan.map(Arc::new).as_ref()).unwrap();
    }

    fn started(&self) -> Vec<(LineStarted, DateTime)> {
        self.started.lock().unwrap().clone()
    }

    fn position(&self) -> f64 {
        self.playout.position().total_seconds()
    }

    async fn plays(&self, title: &str, seconds: f64) {
        wait_until(title, seconds, || self.playout.current().is_some_and(|c| c.title == title)).await;
    }
}

fn now() -> DateTime {
    DateTime::utc_now()
}

fn next_hour() -> DateTime {
    let now = now();
    let ticks = now.time_of_day_ticks() % 36_000_000_000;
    now.minus(TimeSpan::from_ticks(ticks)).plus(TimeSpan::from_secs(3600))
}

#[tokio::test(flavor = "multi_thread")]
async fn the_on_air_line_resumes_at_the_wall_clock_position_past_its_cue_in() {
    let bench = Bench::new();
    let mut line = on_air(now(), "A", 200_000, 42.0);
    line.cues.cue_in_ms = 2000;
    let anchor = line.air_anchor_utc.unwrap();
    bench.start(vec![line, next("B", 11, 200_000)], None);

    wait_until("A a l'antenne", 10.0, || !bench.started().is_empty()).await;
    // Position dans la ligne : celle de l'horloge, depuis le cue-in.
    let (position, clock) = (bench.position(), now().since(anchor).total_seconds());
    assert!((position - clock).abs() < 1.5, "{position} attendu {clock}");
    let started = bench.started();
    assert_eq!(started.len(), 1);
    let position = started[0].0.position.total_seconds();
    assert!((41.5..clock + 0.5).contains(&position), "{position}");
    bench.playout.dispose().await;
}

/// Le secours ne prend pas d'avance sur la suite : le serveur de retour, cale sur la fin de la ligne, la reentendrait.
#[tokio::test(flavor = "multi_thread")]
async fn a_line_close_to_its_end_plays_its_last_seconds_and_the_next_one_leaves_at_its_segue() {
    let bench = Bench::new();
    let line = on_air(now(), "A", 60_000, 57.0); // segue a 59,5 s : il reste 2,5 s
    let segue = line.air_anchor_utc.unwrap().plus(TimeSpan::from_millis(59_500));
    bench.start(vec![line, next("B", 11, 200_000)], None);
    bench.plays("B", 10.0).await;
    let started = bench.started();
    assert_eq!(started[0].0.entry.title, "A", "la fin de A, pas le suivant en avance");
    let late = started[1].1.since(segue).total_seconds();
    assert!(
        late.abs() < 0.6,
        "au segue de A, comme si l'antenne n'avait pas ete coupee ({late} s)"
    );
    bench.playout.dispose().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_line_with_less_than_a_second_left_gives_way_to_the_next_one() {
    let bench = Bench::new();
    let lines = vec![on_air(now(), "A", 60_000, 58.8), next("B", 11, 200_000)]; // il reste 0,7 s
    bench.start(lines, None);
    wait_until("depart", 10.0, || !bench.started().is_empty()).await;
    let started = bench.started();
    assert_eq!(started[0].0.entry.title, "B", "une fin de moins d'une seconde n'est pas relancee");
    assert!(started[0].0.position < TimeSpan::from_secs(1));
    bench.playout.dispose().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn lines_chain_at_their_segue_and_a_log_hour_follows_the_playlist() {
    let bench = Bench::new();
    let hours = plan(now(), vec![log_hour(next_hour(), "Du log", 30_000)]);
    bench.start(vec![on_air(now(), "A", 8_000, 3.0), next("B", 11, 6_000)], Some(hours));
    bench.plays("A", 10.0).await;
    bench.plays("B", 10.0).await;
    bench.plays("Du log", 12.0).await;
    bench.playout.dispose().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn hours_added_during_the_outage_are_not_inserted_twice() {
    let bench = Bench::new();
    let hours = [log_hour(next_hour(), "Du log", 200_000)];
    bench.start(vec![on_air(now(), "A", 3_000, 0.0)], None);
    bench.playout.add_hours(&hours);
    bench.playout.add_hours(&hours);
    bench.plays("Du log", 10.0).await;
    let ids: std::collections::BTreeSet<i64> = bench.started().iter().map(|(l, _)| l.entry.id).collect();
    assert_eq!(ids.len(), 2, "un identifiant par ligne");
    bench.playout.dispose().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_gain_and_the_limiter_apply_to_what_reaches_the_encoder() {
    let peak_with = async |gain_db: f64| {
        let bench = Bench::with(7, gain_db);
        bench.start(vec![on_air(now(), "A", 200_000, 5.0)], None);
        bench.plays("A", 10.0).await;
        tokio::time::sleep(Duration::from_millis(600)).await; // fin du fondu d'entree
        let (pcm, mut buffer) = (bench.playout.pcm(), vec![0.0f32; 9600]);
        let mut peak = 0.0f32;
        for _ in 0..50 {
            let read = pcm.read(&mut buffer);
            peak = buffer[..read].iter().fold(peak, |peak, s| peak.max(s.abs()));
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        bench.playout.dispose().await;
        peak
    };
    let peak = peak_with(0.0).await;
    assert!((peak - 0.3).abs() < 0.02, "{peak}");
    let peak = peak_with(-6.0).await;
    assert!((peak - 0.15).abs() < 0.02, "{peak}");
    let peak = peak_with(12.0).await;
    assert!(peak <= 0.9 && peak > 0.8, "limiteur a -1 dBFS : {peak}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_final_fade_does_not_start_the_next_line() {
    let bench = Bench::new();
    bench.start(vec![on_air(now(), "A", 200_000, 5.0), next("B", 11, 200_000)], None);
    bench.plays("A", 10.0).await;
    bench.playout.fade_out(TimeSpan::from_millis(200));
    wait_until("fin du fondu", 5.0, || bench.playout.current().is_none()).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(bench.playout.current().is_none(), "en AUTO, B serait parti tout seul");
    bench.playout.dispose().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_line_is_skipped_and_never_runs_on_the_secours() {
    let bench = Bench::new();
    bench.start(vec![PlaylistEntry::command_entry("Stop", None), next("B", 11, 200_000)], None);
    bench.plays("B", 10.0).await;
    bench.playout.dispose().await;
}

fn covered() -> StationPlayoutOptions {
    StationPlayoutOptions {
        secours_covers: true,
        ..server_options()
    }
}

async fn read_live(db: &RadioDb, station: i32) -> SecoursLive {
    let reader = SecoursReader::new(&db.guarded(ReadOnlyCommandGuard::default()));
    reader.read_live(station, now()).await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_position_is_the_same_as_the_server_restart_on_the_same_database() {
    let database = TestDatabase::new().await;
    let station = add_station(&database.db, "RADIO").await;
    // Un serveur a tourne puis s'est arrete brutalement : la ligne est restee « a l'antenne » avec son ancre.
    let lines = [on_air(now(), "A", 200_000, 37.0), next("B", 0, 200_000)];
    let anchor = lines[0].air_anchor_utc.unwrap();
    seed(&database.db, station, lines).await;

    // Le secours lit la base en lecture seule et reprend...
    let live = read_live(&database.db, station).await;
    assert_eq!(live.on_air_line().unwrap().title, "A");
    let bench = Bench::with(station, 0.0);
    bench.start_live(live, None);
    bench.plays("A", 10.0).await;

    // ... et un vrai serveur relance sur la meme base reprend de son cote.
    let process = Process::start(&database.db, station, "RADIO", Arc::new(SystemClock), server_options()).await;
    let on_air = || process.service.engine().current().map(|e| e.title());
    wait_until("A sur le serveur", 10.0, || on_air().as_deref() == Some("A")).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let (server, secours) = (process.service.engine().current_position().total_seconds(), bench.position());
    assert!((server - secours).abs() < 0.75, "meme calcul (serveur {server}, secours {secours})");
    let clock = now().since(anchor).total_seconds();
    assert!((secours - clock).abs() < 1.5, "secours {secours}, horloge {clock}");
    bench.playout.dispose().await;
    process.stop().await;
}

/// Deploiement du 08/11 a 21:30, rejoue : arret propre dans les deux dernieres secondes d'un titre ; le secours finit le titre, enchaine le sweeper puis le titre
/// suivant ; le serveur revient ~5 s apres et reprend ou en est le secours : meme ligne, meme position.
#[tokio::test(flavor = "multi_thread")]
async fn the_restarted_server_joins_the_secours_when_the_line_ended_during_the_stop() {
    let database = TestDatabase::new().await;
    let station = add_station(&database.db, "RADIO").await;
    let stop = now();
    let ending = PlaylistEntry {
        air_stopped_at_utc: Some(stop), // il restait 2 s avant le segue
        ..on_air(stop, "Your Loving", 200_000, 197.5)
    };
    let lines = [
        ending,
        next("Sweeper court J", 0, 2_700), // 2,2 s d'antenne
        next("au commencement", 0, 200_000),
    ];
    seed(&database.db, station, lines).await;

    // Le secours prend le relais a la perte de la source, sur ce que la base dit.
    let bench = Bench::with(station, 0.0);
    bench.start_live(read_live(&database.db, station).await, None);
    bench.plays("au commencement", 15.0).await;
    tokio::time::sleep(Duration::from_secs(1)).await;

    // Le serveur revient sur la meme base ; le chart dit que le secours couvre la station.
    let process = Process::start(&database.db, station, "RADIO", Arc::new(SystemClock), covered()).await;
    wait_until("le serveur reprend l'antenne", 10.0, || process.current().is_some()).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let current = process.service.engine().current().unwrap().title();
    assert_eq!(
        current, "au commencement",
        "le secours a deja diffuse la fin de « Your Loving » et le sweeper"
    );
    let (server, secours) = (process.service.engine().current_position().total_seconds(), bench.position());
    assert!(
        (server - secours).abs() < 0.75,
        "la ou en est le secours (serveur {server}, secours {secours})"
    );
    let playlist = process.service.store().playlist().snapshot();
    let sweeper = playlist.iter().find(|e| e.title == "Sweeper court J").unwrap();
    assert_eq!(sweeper.note.as_deref(), Some("passé pendant l'arrêt (flux de secours)"));
    assert_eq!(sweeper.status, EntryStatus::Skipped);
    assert_eq!(
        sweeper.cues,
        CuePointsDto {
            cue_out_ms: Some(2700),
            segue_ms: Some(2200),
            ..sweeper.cues.clone()
        }
    );
    bench.playout.dispose().await;
    process.stop().await;
}
