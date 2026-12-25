//! Porte de `FreeHourRestartTests.cs`. Heure libre et redemarrage pendant son debordement : l'heure suivante a ete chargee calee sur la fin de l'emission (sans son
//! top) et persistee telle quelle ; le serveur s'arrete avant l'heure et repart apres : l'emission reprend a sa position, rien ne la coupe, la ligne de reprise suit.

use std::sync::Arc;
use std::time::Duration;

use chrono::TimeDelta;
use radio_audio::TimeSpan;
use radio_automation::{Clock, EntryOrigin, EntryStatus, EntryTiming, PlaylistEntry};
use radio_contracts::{CuePointsDto, DateTime, ItemKind};
use radio_server_core::scheduling::log_loader::{LoaderPlaylist, LogLoader};
use radio_server_core::{PlaylistStore, ServerAirState};
use radio_server_data::{AsRunEntry, IncidentRow, LogEntryRow, LogHourRow, PlaylistEntryRow, RadioDb, params};

use crate::common::playout::{JumpClock, Process, fast_writer, server_options, tone_path, wait_until};
use crate::common::{TestDatabase, add_station};

/// 21 h, l'heure qui suit l'heure libre (heures UTC du test).
fn next_hour() -> DateTime {
    DateTime::utc(2026, 11, 11, 20, 0, 0)
}

async fn add_hour(db: &RadioDb, mut hour: LogHourRow, lines: &[(&str, i32, DateTime, EntryTiming)]) {
    let mut db = db.context();
    db.add(&mut hour).await.unwrap();
    let row = |(position, &(title, seconds, at, timing)): (usize, &(&str, i32, DateTime, EntryTiming))| LogEntryRow {
        log_hour_id: hour.id,
        station_id: hour.station_id,
        position: position as i32,
        kind: ItemKind::Music,
        title: title.into(),
        artist: "test".into(),
        file_path: tone_path(f64::from(seconds)),
        duration_ms: seconds * 1000,
        cue_out_ms: Some(seconds * 1000),
        air_length_ms: seconds * 1000,
        fade_out_ms: 100,
        scheduled_at_utc: at,
        timing: timing.value(),
        fixed_time_utc: (timing != EntryTiming::Normal).then_some(at),
        ..Default::default()
    };
    let mut rows: Vec<LogEntryRow> = lines.iter().enumerate().map(row).collect();
    db.add_range(&mut rows).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restart_during_the_overrun_resumes_the_show_and_the_resume_line_follows_without_the_top() {
    let database = TestDatabase::new().await;
    let db = &database.db;
    let station = add_station(db, "RST").await;
    let (y, second) = (next_hour(), TimeDelta::seconds(1));
    let free_hour = y - TimeDelta::hours(1);
    let clock = Arc::new(JumpClock::starting(y - second * 10));

    // Heure libre de 20 h : son emission (20 s) part a 20:59:50 et finit a 21:00:10. Heure de 21 h ordinaire : top 4 s, jingle 3 s, T1 10 s, T2 30 s.
    let hour = LogHourRow {
        station_id: station,
        hour_start_utc: free_hour,
        clock_name: Some("Libre".into()),
        state: 1,
        is_free: true,
        ..Default::default()
    };
    add_hour(db, hour, &[("EMISSION", 20, y - second * 10, EntryTiming::Normal)]).await;
    let hour = LogHourRow {
        station_id: station,
        hour_start_utc: y,
        clock_name: Some("Ordinaire".into()),
        state: 0,
        ..Default::default()
    };
    let lines = [
        ("TOP", 4, y, EntryTiming::Hard),
        ("JINGLE", 3, y + second * 4, EntryTiming::Normal),
        ("T1", 10, y + second * 7, EntryTiming::Normal),
        ("T2", 30, y + second * 17, EntryTiming::Normal),
    ];
    add_hour(db, hour, &lines).await;

    let writer = fast_writer(db);
    let store = Arc::new(PlaylistStore::new(station, db, Arc::clone(&writer)));
    store.load().await.unwrap();
    let show = store.playlist().append(PlaylistEntry {
        title: "EMISSION".into(),
        artist: "test".into(),
        file_path: tone_path(20.0),
        duration_ms: 20_000,
        cues: CuePointsDto {
            cue_out_ms: Some(20_000),
            ..Default::default()
        },
        fade_out_ms: 100,
        origin: EntryOrigin::Log,
        log_hour_utc: Some(free_hour),
        scheduled_at_utc: Some(clock.utc_now()),
        ..Default::default()
    });
    let show = show.id();
    // Chargement de 21 h (H:45, ici quelques secondes avant) : l'heure libre finit a 21:00:10, l'heure reprend calee, sans son top.
    let playlist: Arc<dyn LoaderPlaylist> = store.clone();
    let loader = LogLoader::new(db.clone());
    let horizon = TimeDelta::minutes(15);
    loader.load_due_hours(station, &playlist, clock.utc_now(), horizon).await.unwrap();
    let loaded = store.playlist().snapshot().into_iter().filter(|e| e.log_hour_utc == Some(y));
    let loaded: Vec<_> = loaded.map(|e| (e.title, e.timing)).collect();
    assert_eq!(
        loaded,
        [("T1".to_owned(), EntryTiming::Normal), ("T2".to_owned(), EntryTiming::Normal)]
    );
    assert!(writer.flush(Duration::from_secs(10)).await);
    writer.dispose().await;
    let timing: Option<i32> = {
        let mut db = db.context();
        let row = db.query::<PlaylistEntryRow>().filter("`Title` = 'T1'", params![]);
        row.column("`Timing`").await.unwrap()
    };
    assert_eq!(
        timing,
        Some(EntryTiming::Normal.value()),
        "l'heure est persistee telle que transformee"
    );

    // Premiere vie : l'emission passe, arret propre a ~20:59:53, reprise 8 s plus tard (~21:00:01, apres le top de 21 h).
    let process = Process::start(db, station, "RST", clock.clone(), server_options()).await;
    wait_until("l'emission a l'antenne", 10.0, || process.current() == Some(show)).await;
    tokio::time::sleep(Duration::from_millis(2500)).await;
    process.service.prepare_shutdown().await;
    process.stop().await;
    clock.jump(TimeSpan::from_secs(8));
    assert!(clock.utc_now() > y, "le top de 21 h tombe pendant l'arret");

    let process = Process::start(db, station, "RST", clock.clone(), server_options()).await;
    wait_until("reprise", 10.0, || {
        process.service.state() == ServerAirState::OnAir && process.current().is_some()
    })
    .await;
    assert_eq!(
        process.current(),
        Some(show),
        "l'emission reprend a sa position : aucune heure fixe n'est tombee pendant l'arret"
    );
    let on_air = || process.service.engine().current().map(|e| e.title());
    wait_until("T1 suit l'emission", 20.0, || on_air().as_deref() == Some("T1")).await;
    wait_until("fin du fondu de l'emission", 5.0, || {
        process.entry(show).status == EntryStatus::Played
    })
    .await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    process.flushed().await;

    let mut read = db.context();
    let as_run = read
        .query::<AsRunEntry>()
        .filter("`PlaylistEntryId` = ?", params![show])
        .to_list()
        .await
        .unwrap();
    assert_eq!(as_run.len(), 1, "une diffusion, reprise apres le redemarrage");
    let note = as_run[0].note.as_deref().unwrap();
    assert!(note.starts_with("repris après redémarrage"), "{note}");
    let playlist = process.service.store().playlist().snapshot();
    assert!(
        playlist.iter().all(|e| e.title != "TOP" && e.title != "JINGLE"),
        "le top et le jingle prevus avant la reprise ne passent pas"
    );
    let dropped = read.query::<LogEntryRow>().filter("`Title` IN ('TOP', 'JINGLE')", params![]);
    assert_eq!(dropped.columns::<i32>("`State`").await.unwrap(), [3, 3]);
    let incidents = read.query::<IncidentRow>().filter("`Kind` IN ('playlist', 'reprise')", params![]);
    let incidents: Vec<String> = incidents.columns("`Message`").await.unwrap();
    assert!(incidents.iter().all(|m| !m.contains("dépassée")), "{incidents:?}");
    drop(read);
    process.stop().await;
}
