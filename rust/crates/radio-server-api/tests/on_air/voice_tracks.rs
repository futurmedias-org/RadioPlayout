//! Voix posees par l'API : avant une ligne d'une heure planifiee, pendant une ligne, dans la playlist d'antenne.

use chrono::TimeDelta;
use radio_contracts::{DateTime, ItemKind, LogHourDto, VoiceDuckDto, VoiceTrackPlacementDto};
use radio_server_core::scheduling::SchedulingService;
use radio_server_core::scheduling::scheduling_service::GenerationOptions;
use radio_server_data::{LogHourRow, params};
use serde_json::{Value, json};

use super::{S, World, accepted, command, message, song, take, upload_voice, wav};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn free_voice_tracks_go_before_a_line_and_over_a_line() {
    let world = World::new().await;
    let (db, station) = (&world.bench.database.db, world.bench.station_id);
    let service = SchedulingService::new(db.clone());
    service.create_default_programming(station, "STD").await.unwrap();
    let from = DateTime::utc(2026, 10, 5, 8, 0, 0);
    let options = GenerationOptions::default();
    let report = service.generate(station, from, from + TimeDelta::hours(1), &options).await;
    assert_eq!(report.unwrap().hours_generated, 1);
    let target = service.hour(station, from, 0).await.unwrap().unwrap().entries.swap_remove(2);
    let julie = world.login("julie").await;
    let voice = wav(world.dir().join("prise.wav"), 2, 0.2);

    // Avant la ligne, avec la baisse sous la voix.
    let mut meta = take("VT : avant");
    meta["logEntryIdAfter"] = target.id.into();
    meta["duck"] = json!({ "duckDb": -10.0, "downMs": 300, "upMs": 600 });
    let before: VoiceTrackPlacementDto = upload_voice(&julie, meta, &voice).await.dto();
    let hour = before.hour.unwrap();
    assert_eq!(hour.entries[2].kind, ItemKind::Voicetrack);
    let duck = VoiceDuckDto {
        duck_db: -10.0,
        down_ms: 300,
        up_ms: 600,
    };
    assert_eq!(hour.entries[2].duck, Some(duck));
    assert_eq!(hour.entries[3].id, target.id);
    assert_eq!(hour.edited_by.as_deref(), Some("julie"));

    // Pendant la ligne : le WAV seul, puis la pose. Le chemin du serveur fait foi.
    let mut meta = take("VT : pendant");
    meta["cues"]["segueMs"] = Value::Null;
    let alone: VoiceTrackPlacementDto = upload_voice(&julie, meta, &voice).await.dto();
    assert_eq!(alone.hour, None);
    let overlay = |offset: i32, media: i64| {
        json!({
            "mediaItemId": media, "filePath": "C:\\poste\\prise.wav", "title": "", "durationMs": 0, "cueInMs": 0, "cueOutMs": 2000, "offsetMs": offset,
            "duckDb": -12.0, "duckDownMs": 400, "duckUpMs": 800, "gainDb": 1.5,
        })
    };
    let track = alone.track.media_item_id;
    let route = format!("{S}/log/entries/{}/overlay", target.id);
    let posed: LogHourDto = julie.put(&route, overlay(60_000, track)).await.dto();
    let find = |hour: &LogHourDto| hour.entries.iter().find(|e| e.id == target.id).unwrap().clone();
    let line = find(&posed);
    let voice_on_line = line.overlay.unwrap();
    assert_eq!(
        (&voice_on_line.file_path, voice_on_line.offset_ms),
        (&alone.track.file_path, 60_000)
    );
    assert_eq!(line.air_length_ms, target.air_length_ms);
    assert_eq!(posed.planned_ms, hour.planned_ms, "une voix posee n'ajoute aucun temps d'antenne");

    // Lecture seule : refus. Pas un voice track : 400. Heure chargee : 409.
    let visitor = world.login("visiteur").await;
    visitor.put(&route, overlay(60_000, track)).await.refusal(403);
    julie.put(&route, overlay(60_000, world.media_id)).await.refusal(400);
    let removed: LogHourDto = julie.delete(&route).await.dto();
    assert_eq!(find(&removed).overlay, None);
    let mut context = db.context();
    let row = context
        .query::<LogHourRow>()
        .filter("`StationId` = ? AND `HourStartUtc` = ?", params![station, from]);
    assert_eq!(row.update("`State` = 1", params![]).await.unwrap(), 1);
    let kept = world.audit("log.overlay").await.len() + world.audit("log.overlay.remove").await.len();
    assert_eq!(kept, 2);
    julie.put(&route, overlay(60_000, track)).await.refusal(409);

    // Playlist d'antenne : le fichier est resolu sur la mediatheque du serveur.
    let host = world.playlist().append(song("Hôte")).id();
    let set = json!({ "kind": "SetOverlay", "entryId": host, "overlay": overlay(30_000, track) });
    let set = command(&julie, set).await;
    accepted(&set);
    let shown = |state: Option<radio_contracts::StationStateDto>| {
        let line = state.unwrap().playlist.into_iter().find(|e| e.id == host);
        line.unwrap().overlay.map(|o| o.file_path)
    };
    assert_eq!(shown(set.state), Some(alone.track.file_path));
    let clear = command(&julie, json!({ "kind": "ClearOverlay", "entryId": host })).await;
    accepted(&clear);
    assert_eq!(shown(clear.state), None);
    let bad = json!({ "kind": "SetOverlay", "entryId": host, "overlay": overlay(30_000, world.media_id) });
    let bad = command(&julie, bad).await;
    assert!(!bad.accepted && message(&bad).contains("n'est pas un voice track"));
    world.stop().await;
}
