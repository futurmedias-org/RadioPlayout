//! Heure libre sur une heure deja chargee (contrat 1.31) : portage de `Api/FreeHourOnAirApiTests.cs`. Sans station dans le processus, le refus d'avant est dans
//! `programming/free_hour.rs`.

use std::sync::Arc;

use chrono::TimeDelta;
use radio_automation::{EntryStatus, EntryTiming, PlaylistEntry};
use radio_contracts::{DateTime, LogHourDto};
use radio_server_core::scheduling::SchedulingService;
use radio_server_core::scheduling::log_loader::LoaderPlaylist;
use radio_server_core::scheduling::scheduling_service::{Author, GenerationOptions};
use serde_json::json;

use super::loaded_hours::{hour, planned, route};
use super::{World, assert_audited};

/// Top a heure fixe, titre a heure fixe interne (+00:38), puis une emission de 59 minutes.
fn show(top: i64) -> String {
    let line = |title: &str, ms: i32, more: &str| {
        format!("<Entry kind=\"Music\" title=\"{title}\" artist=\"\" filePath=\"/m/{ms}.wav\" durationMs=\"{ms}\" {more} />")
    };
    format!(
        "<LogHour version=\"1\">{}{}{}</LogHour>",
        line("Top", 8000, &format!("timing=\"Hard\" offsetMs=\"0\" mediaItemId=\"{top}\"")),
        line("Titre d'ouverture", 177_000, "timing=\"Hard\" offsetMs=\"38000\""),
        line("Émission en public", 3_540_000, "timing=\"Normal\""),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_loaded_hour_not_started_is_marked_free_the_air_playlist_follows_and_a_started_hour_is_refused_with_its_reason() {
    let world = World::with_log().await;
    let hour = hour();
    let next = hour + TimeDelta::hours(1);
    let service = SchedulingService::new(world.bench.database.db.clone());
    let station = world.bench.station_id;
    service.create_default_programming(station, "STD").await.unwrap();
    let options = GenerationOptions {
        seed: Some(3),
        ..Default::default()
    };
    service.generate(station, hour, hour + TimeDelta::hours(2), &options).await.unwrap();
    service
        .import_hour(station, hour, &show(world.media_id), 0, Author::default())
        .await
        .unwrap();
    // L'heure chargee en avance (horizon long), pas la suivante : le marquage demande qu'elle ne soit pas chargee.
    let store = Arc::clone(world.bench.host.service().store()) as Arc<dyn LoaderPlaylist>;
    let now = DateTime::utc_now();
    let horizon = hour - now + TimeDelta::minutes(1);
    world.loader.load_due_hours(station, &store, now, horizon).await.unwrap();
    assert_eq!((planned(&world, hour).await.state, planned(&world, next).await.state), (1, 0));
    let lines = || {
        let all = world.playlist().snapshot().into_iter();
        all.filter(|e| e.log_hour_utc == Some(hour)).collect::<Vec<PlaylistEntry>>()
    };
    assert_eq!(lines()[1].timing, EntryTiming::Hard, "son heure fixe interne est la");

    let prog = world.login("prog").await;
    let route = route(hour, "free");
    let marked: LogHourDto = prog.put(&route, json!({ "isFree": true })).await.dto();
    assert_eq!((marked.is_free, marked.edited_by.as_deref()), (true, Some("prog")));
    let timings: Vec<EntryTiming> = lines().iter().map(|e| e.timing).collect();
    let expected = [EntryTiming::Hard, EntryTiming::Normal, EntryTiming::Normal];
    assert_eq!(timings, expected, "son top reste, son heure fixe interne est retiree de l'antenne");

    // L'heure a commence a l'antenne (sa premiere ligne est partie) : refus avec la raison, rien ne change.
    world.playlist().mutate(|list| {
        let first = list.iter().find(|e| e.log_hour_utc() == Some(hour)).unwrap();
        first.update(|e| e.status = EntryStatus::Played);
    });
    let refused = prog.put(&route, json!({ "isFree": false })).await.refusal(409).detail.unwrap();
    let reason = "a déjà commencé à l'antenne : elle ne peut plus être démarquée heure libre.";
    assert!(refused.ends_with(reason), "{refused}");
    assert!(planned(&world, hour).await.is_free);

    let audit = world.audit("log.hour.free").await;
    assert_eq!(audit.len(), 2);
    let named = format!("{} (chargée) : ", hour.naive().format("%Y-%m-%d %H:%M:%SZ"));
    let done = format!("{named}heure libre, 1 heure(s) imposée(s) retirée(s) dans la playlist");
    assert_audited(&audit, "prog", true, |d| d == done);
    let refused = format!("{named}heure ordinaire refusée : l'heure de ");
    assert_audited(&audit, "prog", false, |d| d.starts_with(&refused));
    world.stop().await;
}
