//! Voice track libre cote serveur (`VoiceOverlayServiceTests`, complement ADR-0014 du 2026-10-01) : voix avant une ligne d'une heure planifiee, baisse sous la voix, voix
//! posee pendant une ligne (pose, reglage, retrait, refus), editions du log, chargement dans la playlist, persistance de la playlist, purge, as-run.

use std::time::Duration;

use chrono::TimeDelta;
use radio_audio::TimeSpan;
use radio_automation::{EntryEventKind, EntryTiming, OverlayEvent, PlaylistEntry};
use radio_contracts::{DateTime, ItemKind, LogHourDto, RegisterVoiceTrackRequest, ScheduleConflictKind, VoiceDuckDto, VoiceOverlayDto};
use radio_server_core::scheduling::LogLoader;
use radio_server_core::scheduling::scheduling_service::Author;

use crate::common::{invalid, refused};
use crate::data::{Voices, departures, line, only};

fn t0() -> DateTime {
    DateTime::utc(2026, 10, 2, 10, 0, 0)
}

const NOBODY: Author<'static> = Author { by: None, from: None };

async fn prepare() -> (Voices, LogHourDto) {
    let v = Voices::new().await;
    v.scheduling().create_default_programming(v.station_id, "STD").await.unwrap();
    let hour = v.generate(t0(), 1, 3).await;
    (v, hour)
}

fn request(v: &Voices, ms: i32) -> RegisterVoiceTrackRequest {
    RegisterVoiceTrackRequest {
        recorded_by: "Marc".into(),
        ..v.take(ms, t0() - TimeDelta::hours(1))
    }
}

fn duck(duck_db: f64, down_ms: i32, up_ms: i32) -> Option<VoiceDuckDto> {
    Some(VoiceDuckDto { duck_db, down_ms, up_ms })
}

fn voice(id: i64, offset_ms: i32) -> VoiceOverlayDto {
    VoiceOverlayDto {
        media_item_id: Some(id),
        offset_ms,
        ..Default::default()
    }
}

#[tokio::test]
async fn voice_track_before_a_line_goes_right_before_it_takes_its_hard_time_and_keeps_its_duck() {
    let (v, hour) = prepare().await;
    let first = &hour.entries[0];
    assert_eq!(first.timing, EntryTiming::Hard.value(), "la premiere ligne de l'heure porte le top");
    let svc = v.service();
    let before_first = RegisterVoiceTrackRequest {
        log_entry_id_after: Some(first.id),
        duck: duck(-9.0, 300, 700),
        ..request(&v, 10_000)
    };
    let (placed, after) = v.place(&svc, &before_first).await;

    assert_eq!(after.entries.len(), hour.entries.len() + 1);
    let vt = &after.entries[0];
    assert_eq!(
        (vt.kind, vt.media_item_id),
        (ItemKind::Voicetrack, Some(placed.track.media_item_id))
    );
    assert_eq!(vt.timing, EntryTiming::Hard.value(), "la voix part au top, a la place de la ligne");
    assert_eq!(vt.fixed_time_utc, first.fixed_time_utc);
    assert_eq!(vt.duck, duck(-9.0, 300, 700));
    let next = &after.entries[1];
    assert_eq!(next.id, first.id);
    assert_eq!(next.timing, EntryTiming::Normal.value(), "la ligne enchaine sous la voix");
    assert_eq!(next.cues, first.cues, "rien n'est retouche sur la ligne d'apres");
    assert_eq!(next.scheduled_at_utc, t0().add_ms(vt.air_length_ms.into()));
    assert!(after.is_manually_edited);
    assert_eq!(after.edited_by.as_deref(), Some("julie"));
    assert_eq!(after.edited_from.as_deref(), Some("10.0.0.5"));
    assert_eq!(after.version, hour.version + 1);

    // Apres une ligne : la baisse suit aussi.
    let after_line = RegisterVoiceTrackRequest {
        log_entry_id_before: Some(after.entries[4].id),
        duck: duck(-12.0, 400, 800),
        ..request(&v, 8_000)
    };
    let (_, second) = v.place(&svc, &after_line).await;
    assert_eq!(second.entries[5].kind, ItemKind::Voicetrack);
    assert_eq!(second.entries[5].duck, Some(VoiceDuckDto::default()));
}

#[tokio::test]
async fn overlay_is_posed_moved_and_removed_without_changing_the_hour_timing() {
    let (v, hour) = prepare().await;
    let (host, station) = (&hour.entries[2], v.station_id);
    assert_eq!(host.kind, ItemKind::Music);
    let svc = v.service();
    let title = format!("VT : pendant {}", host.title);
    let vt = v
        .register(&RegisterVoiceTrackRequest {
            title: title.clone(),
            ..request(&v, 12_000)
        })
        .await;

    // Le poste envoie le voice track et le calage ; chemin et titre viennent de la mediatheque du serveur.
    let sent = VoiceOverlayDto {
        file_path: r"C:\poste\prise.wav".into(),
        title: "ignore".into(),
        cue_in_ms: 300,
        cue_out_ms: 11_500,
        duck_db: -14.0,
        duck_down_ms: 500,
        duck_up_ms: 900,
        gain_db: 2.0,
        ..voice(vt.media_item_id, 90_000)
    };
    let posed = svc.set_overlay(station, host.id, Some(&sent), Some("julie"), Some("10.0.0.5"));
    let posed = posed.await.unwrap();

    let expected = VoiceOverlayDto {
        file_path: vt.file_path.clone(),
        title,
        duration_ms: 12_000,
        ..sent.clone()
    };
    assert_eq!(posed.entries[2].overlay, Some(expected));
    assert_eq!(
        posed.entries[2].air_length_ms, host.air_length_ms,
        "une voix posee n'ajoute aucun temps d'antenne"
    );
    assert_eq!(posed.planned_ms, hour.planned_ms);
    assert_eq!(departures(&posed), departures(&hour));
    assert!(posed.is_manually_edited);
    let edits = |h: &LogHourDto| {
        let edits = h.conflicts.iter().filter(|c| c.kind == ScheduleConflictKind::ManualEdit);
        edits.map(|c| (c.position, c.message.clone())).collect::<Vec<_>>()
    };
    let message = format!("Voix posée pendant « {} » à 1:30", host.title);
    assert!(edits(&posed).iter().any(|(p, m)| *p == Some(2) && m.starts_with(&message)));

    let change = VoiceOverlayDto {
        offset_ms: 30_000,
        duck_db: -6.0,
        ..sent.clone()
    };
    let moved = svc.set_overlay(station, host.id, Some(&change), Some("julie"), None).await.unwrap();
    let overlay = moved.entries[2].overlay.as_ref().unwrap();
    assert_eq!((overlay.offset_ms, overlay.duck_db), (30_000, -6.0));
    assert!(only(edits(&moved)).1.contains("réglée à 0:30"));

    // Les editions du log gardent la voix avec sa ligne (deplacement), la perdent quand la ligne est remplacee.
    let sched = v.scheduling();
    let after_move = sched.move_entry(station, host.id, 5, NOBODY, None).await.unwrap();
    assert_eq!(line(&after_move, host.id).overlay.as_ref().unwrap().offset_ms, 30_000);
    let replaced = sched.replace_entry(station, host.id, None, Some(1), NOBODY, None).await.unwrap();
    assert!(replaced.entries.iter().all(|e| e.overlay.is_none()));
    let notes = || replaced.entries.iter().filter_map(|e| e.note.as_deref());
    assert!(notes().any(|n| n.contains("voix posée retirée")));

    // Retrait sur une autre ligne.
    let other = replaced.entries[1].id;
    let early = VoiceOverlayDto { offset_ms: 1_000, ..sent };
    svc.set_overlay(station, other, Some(&early), None, None).await.unwrap();
    let removed = svc.set_overlay(station, other, None, Some("julie"), None).await.unwrap();
    assert_eq!(removed.entries[1].overlay, None);
    assert!(removed.conflicts.iter().any(|c| c.message.starts_with("Voix posée retirée")));
}

#[tokio::test]
async fn overlay_is_refused_where_it_cannot_play() {
    let (v, hour) = prepare().await;
    let (host, station) = (&hour.entries[2], v.station_id);
    let svc = v.service();
    let vt = v.register(&request(&v, 5_000)).await;
    let ok = voice(vt.media_item_id, 10_000);
    let set = async |line: i64, overlay: VoiceOverlayDto| svc.set_overlay(station, line, Some(&overlay), None, None).await;

    assert!(invalid(set(999_999, ok.clone()).await).contains("inconnue"));
    let no_media = VoiceOverlayDto {
        media_item_id: None,
        ..ok.clone()
    };
    assert!(invalid(set(host.id, no_media).await).contains("voice track enregistré"));
    let music = voice(host.media_item_id.unwrap(), 10_000);
    assert!(invalid(set(host.id, music).await).contains("n'est pas un voice track"));
    let beyond = voice(vt.media_item_id, host.air_length_ms + 1_000);
    assert!(invalid(set(host.id, beyond).await).contains("après la fin de l'élément"));

    // Sur une ligne voice track : refus.
    let after_host = RegisterVoiceTrackRequest {
        log_entry_id_before: Some(host.id),
        ..request(&v, 6_000)
    };
    let (_, placed) = v.place(&svc, &after_host).await;
    let vt_line = &placed.entries[3];
    assert_eq!(vt_line.kind, ItemKind::Voicetrack);
    assert!(invalid(set(vt_line.id, ok.clone()).await).contains("ne peut pas porter de voix"));

    // Heure chargee : la voix se pose dans la playlist.
    v.update_hour(t0(), "`State` = 1").await;
    assert!(refused(set(host.id, ok).await).contains("déjà chargée"));
}

#[tokio::test]
async fn overlays_and_ducks_reach_the_playlist_survive_a_restart_and_keep_their_voice_tracks_from_the_purge() {
    let (v, hour) = prepare().await;
    let svc = v.service();
    let vt = v
        .register(&RegisterVoiceTrackRequest {
            title: "voix posée".into(),
            recorded_at_utc: DateTime::utc_now() - TimeDelta::days(60),
            ..request(&v, 5_000)
        })
        .await;
    let overlay = voice(vt.media_item_id, 20_000);
    let host = &hour.entries[3];
    svc.set_overlay(v.station_id, host.id, Some(&overlay), None, None).await.unwrap();
    let ducked = RegisterVoiceTrackRequest {
        log_entry_id_after: Some(hour.entries[6].id),
        duck: duck(-10.0, 200, 600),
        ..request(&v, 6_000)
    };
    let lines = v.place(&svc, &ducked).await.1.entries.len();

    let with_voice = |list: &[PlaylistEntry]| only(list.iter().filter(|e| e.overlay.is_some())).clone();
    let voice_track = |list: &[PlaylistEntry]| only(list.iter().filter(|e| e.kind == ItemKind::Voicetrack)).clone();
    let (store, writer) = v.playlist().await;
    let port = store.clone() as _;
    let added = LogLoader::new(v.db().clone())
        .load_due_hours(v.station_id, &port, t0() - TimeDelta::minutes(5), TimeDelta::minutes(30))
        .await
        .unwrap();
    assert_eq!(added, lines);
    let list = store.playlist().snapshot();
    let on_air = with_voice(&list);
    assert_eq!(on_air.title, host.title);
    let on_air = on_air.overlay.unwrap();
    assert_eq!((on_air.file_path, on_air.offset_ms), (vt.file_path.clone(), 20_000));
    assert_eq!(voice_track(&list).duck, duck(-10.0, 200, 600));
    assert!(writer.flush(Duration::from_secs(10)).await);
    writer.dispose().await;

    // Redemarrage : la playlist relue de la base garde voix et baisse.
    let (reloaded, writer) = v.playlist().await;
    let list = reloaded.playlist().snapshot();
    assert_eq!(with_voice(&list).overlay.unwrap().media_item_id, Some(vt.media_item_id));
    assert_eq!(voice_track(&list).duck.unwrap().duck_db, -10.0);
    writer.dispose().await;

    // Le voice track pose pendant une ligne est reference : la purge le garde.
    assert_eq!(svc.purge(v.station_id, TimeDelta::days(30)).await.unwrap(), 0);
    assert!(std::fs::exists(&vt.file_path).unwrap());
}

#[test]
fn overlay_as_run_line_is_attached_to_its_host_with_its_own_key() {
    let start = DateTime::utc(2026, 10, 2, 10, 1, 0);
    let event = |kind, seconds: i64| OverlayEvent {
        kind,
        host: PlaylistEntry {
            id: 42,
            title: "Bruxelles".into(),
            artist: "Angèle".into(),
            kind: ItemKind::Music,
            ..Default::default()
        },
        overlay: VoiceOverlayDto {
            file_path: "/srv/vt/a.wav".into(),
            title: "VT : pendant Bruxelles".into(),
            duration_ms: 9_000,
            cue_out_ms: 9_000,
            ..voice(7, 60_000)
        },
        at_utc: start + TimeDelta::seconds(seconds),
        started_at_utc: Some(start),
        played: TimeSpan::from_secs(seconds),
    };
    let ended = event(EntryEventKind::Ended, 9).to_as_run("srv", "server", "Serveur");
    assert_eq!((ended.kind, ended.media_item_id), (ItemKind::Voicetrack, Some(7)));
    assert_eq!(ended.playlist_entry_id, Some(42));
    assert_eq!((&*ended.title, &*ended.artist), ("VT : pendant Bruxelles", "Voice track"));
    assert_eq!(ended.played_ms, 9_000);
    assert_eq!(ended.note.as_deref(), Some("voix pendant « Bruxelles »"));
    assert_eq!(
        ended.client_key,
        format!("srv:42:voix:{}", start.ticks()),
        "jamais la cle de la ligne hote"
    );
    let cut = event(EntryEventKind::Cut, 3).to_as_run("srv", "server", "Serveur");
    assert!(cut.note.unwrap().ends_with("· coupée"));
}
