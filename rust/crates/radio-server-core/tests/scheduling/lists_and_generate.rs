//! Porte de `ListsAndGenerateTests.cs` : grille par liste et rotation, listes separees, heures retouchees gardees, apercu, import et export.

use radio_automation::EntryTiming;
use radio_contracts::{
    ClockDto, ClockSlotDto, CuePointsDto, GridAssignmentDto, ItemKind, LogEntryDto, LogHourDto, LogListDto, ScheduleConflictKind,
};
use radio_server_core::scheduling::log_hour_exchange;
use radio_server_core::scheduling::scheduling_service::{Author, GenerationOptions};

use super::data::t0;
use super::library_station::{LibraryStation, MAIN, cell, clock, core, hours, ids, item, list_only, media_ids, minutes, seeded};
use crate::common::invalid;

fn anonymous() -> Author<'static> {
    Author::default()
}

#[tokio::test(flavor = "multi_thread")]
async fn grid_cells_are_keyed_by_rotation_and_list_and_zero_clears_them() {
    let st = LibraryStation::new().await;
    let svc = st.service();
    let std = st.default_programming().await;
    let alt = svc.save_clock(&clock(st.id, "ALT", "Alternative", vec![]), None).await.unwrap();
    let even_weeks = |clock_id| GridAssignmentDto {
        rotation: "w2of2".into(),
        ..cell(1, 8, clock_id)
    };
    svc.set_grid(st.id, &[even_weeks(alt.id)]).await.unwrap();
    let grid = svc.grid(st.id, Some(MAIN)).await.unwrap();
    assert_eq!(grid.len(), 7 * 24 + 1);
    let has = |rotation: &str, clock_id| {
        grid.iter()
            .any(|g| (g.day_of_week, g.hour, g.rotation.as_str(), g.clock_id) == (1, 8, rotation, clock_id))
    };
    assert!(has("w2of2", alt.id));
    assert!(has("default", std.id), "la case par defaut reste");

    svc.set_grid(st.id, &[even_weeks(0)]).await.unwrap();
    assert_eq!(svc.grid(st.id, Some(MAIN)).await.unwrap().len(), 7 * 24);

    let bad_rotation = GridAssignmentDto {
        rotation: "w9of2".into(),
        ..cell(1, 8, std.id)
    };
    assert!(invalid(svc.set_grid(st.id, &[bad_rotation]).await).contains("Rotation"));
    let bad_list = GridAssignmentDto {
        log_list_id: 42,
        ..cell(1, 8, std.id)
    };
    assert!(invalid(svc.set_grid(st.id, &[bad_list]).await).contains("Liste"));

    svc.copy_day(st.id, 1, 2, MAIN).await.unwrap();
    let tuesday = svc.grid(st.id, Some(MAIN)).await.unwrap();
    assert_eq!(tuesday.iter().filter(|g| g.day_of_week == 2).count(), 24);
}

#[tokio::test(flavor = "multi_thread")]
async fn separate_lists_have_their_own_grid_hours_and_generation() {
    let st = LibraryStation::programmed().await;
    let svc = st.service();
    let lists = svc.lists(st.id).await.unwrap();
    assert!(lists.len() == 1 && lists[0].id == LogListDto::MAIN_ID);

    let ads = svc.save_list(&st.list("pub15", "Écran pub H15", 15, None)).await.unwrap();
    assert!(ads.id > 0);
    assert_eq!(ads.code, "PUB15");
    assert_eq!(svc.lists(st.id).await.unwrap().len(), 2);

    // Horloge de l'ecran pub : deux jingles (la mediatheque de test n'a pas de pubs) a heure fixe H+15.
    let first = ClockSlotDto {
        offset_ms: 15 * 60_000,
        timing: 1,
        ..item(0, "spot 1", st.jingle)
    };
    let screen = ClockDto {
        color: Some("#E74C3C".into()),
        log_list_id: ads.id,
        ..clock(st.id, "PUB", "Écran pub", vec![first, item(1, "spot 2", st.jingle)])
    };
    let screen = svc.save_clock(&screen, None).await.unwrap();
    assert_eq!(screen.log_list_id, ads.id);
    let one = |d, h| GridAssignmentDto {
        log_list_id: ads.id,
        ..cell(d, h, screen.id)
    };
    let cells: Vec<GridAssignmentDto> = (0..7).flat_map(|d| (6..20).map(move |h| one(d, h))).collect();
    svc.set_grid(st.id, &cells).await.unwrap();
    assert_eq!(svc.grid(st.id, Some(ads.id)).await.unwrap().len(), 7 * 14);
    assert_eq!(
        svc.grid(st.id, Some(MAIN)).await.unwrap().len(),
        7 * 24,
        "la grille principale n'a pas bouge"
    );

    assert_eq!(st.generate(t0(), 3, &seeded(1)).await.hours_generated, 3);
    assert_eq!(st.generate(t0(), 3, &list_only(1, ads.id)).await.hours_generated, 3);
    let ad_hours = st.hours_of(ads.id, t0(), 3).await;
    assert_eq!(ad_hours.len(), 3);
    assert!(ad_hours.iter().all(|h| h.log_list_id == ads.id && h.entries.len() == 2));
    assert_eq!(ad_hours[0].entries[0].fixed_time_utc, Some(t0() + minutes(15)));
    let main = st.hours_of(MAIN, t0(), 3).await;
    assert!(main.iter().all(|h| h.log_list_id == 0 && h.entries.len() > 2));

    // L'edition d'une heure pub ne touche pas la principale, et inversement.
    let edited = svc.remove_entry(st.id, ad_hours[0].entries[1].id, anonymous(), None).await.unwrap();
    assert_eq!(edited.log_list_id, ads.id);
    assert!(edited.is_manually_edited);
    assert!(!st.hour(t0()).await.is_manually_edited);

    // Suppression de la liste : grille, heures et lignes disparaissent ; l'horloge revient en liste principale.
    assert!(svc.delete_list(st.id, ads.id).await.unwrap());
    assert!(svc.grid(st.id, Some(ads.id)).await.unwrap().is_empty());
    assert!(st.hours_of(ads.id, t0(), 3).await.is_empty());
    let clocks = svc.clocks(st.id).await.unwrap();
    assert_eq!(clocks.iter().find(|c| c.code == "PUB").unwrap().log_list_id, 0);
    invalid(core(svc.delete_list(st.id, 0).await));
}

#[tokio::test(flavor = "multi_thread")]
async fn keep_manual_preserves_hand_edited_hours_and_preview_tells_what_will_happen() {
    let st = LibraryStation::programmed().await;
    let svc = st.service();
    let h1 = t0() + hours(1);
    st.generate(t0(), 4, &seeded(1)).await;
    let line = st.hour(h1).await.entries[2].id;
    svc.remove_entry(st.id, line, anonymous(), None).await.unwrap();
    let edited = ids(&st.hour(h1).await.entries);
    st.set_hour(MAIN, t0() + hours(3), "`State` = 1").await; // chargee en playlist : verrouillee

    let preview = svc.preview(st.id, t0(), t0() + hours(6), MAIN).await.unwrap().hours;
    assert_eq!(preview.len(), 6);
    assert!(preview[0].exists && preview[0].state == 0 && !preview[0].is_manually_edited && preview[0].clock_name.is_some());
    assert!(preview[1].is_manually_edited);
    assert_eq!(preview[3].state, 1);
    assert!(!preview[4].exists);
    assert!(preview[4].clock_id.is_some(), "la grille couvre l'heure meme si rien n'est genere");

    let options = |seed, keep_manual| GenerationOptions {
        overwrite: true,
        keep_manual,
        ..seeded(seed)
    };
    let report = st.generate(t0(), 6, &options(2, true)).await;
    assert_eq!(report.hours_generated, 4, "0, 2, 4 et 5 ; 1 conservee (manuelle), 3 verrouillee");
    assert_eq!(report.hours_skipped, 2);
    let mut locked = report.conflicts.iter().filter(|c| c.kind == ScheduleConflictKind::HourLocked);
    assert!(locked.any(|c| c.message.contains("conservée")));
    assert_eq!(ids(&st.hour(h1).await.entries), edited, "l'heure modifiee a la main est intacte");

    assert_eq!(st.generate(h1, 1, &options(3, false)).await.hours_generated, 1);
    assert!(!st.hour(h1).await.is_manually_edited, "regeneree : repart propre");
}

#[tokio::test(flavor = "multi_thread")]
async fn export_then_import_round_trips_an_hour_in_xml_and_m3u_resolves_paths() {
    let st = LibraryStation::programmed().await;
    let svc = st.service();
    st.generate(t0(), 1, &seeded(1)).await;
    let original = media_ids(&st.hour(t0()).await.entries);
    let export = async |format| svc.export_hour(st.id, t0(), format, MAIN).await.unwrap();
    let import = async |after: i64, content: &str| svc.import_hour(st.id, t0() + hours(after), content, MAIN, anonymous()).await;

    let xml = export("xml").await;
    assert!(xml.contains("<LogHour") && xml.contains("mediaItemId="));
    let m3u = export("m3u").await;
    assert!(m3u.starts_with("#EXTM3U") && m3u.contains("#EXT-X-RADIO-TIMING:Hard,0"));

    // Import XML dans une autre heure (non generee) : memes elements, meme ordre, heure fixe relative conservee.
    let imported = import(30, &xml).await.unwrap();
    assert_eq!(media_ids(&imported.entries), original);
    assert_eq!(imported.entries[0].timing, EntryTiming::Hard.value());
    assert_eq!(imported.entries[0].fixed_time_utc, Some(t0() + hours(30)));
    assert!(imported.is_manually_edited);
    assert_eq!(imported.clock_name.as_deref(), Some("import"));

    // Import M3U : resolution par chemin ; un chemin inconnu devient un element hors mediatheque, sans casser l'heure.
    let more = format!("{m3u}#EXTINF:120,Inconnu - Hors base\n/nulle/part.mp3\n");
    let from_m3u = import(31, &more).await.unwrap().entries;
    assert_eq!(from_m3u.len(), original.len() + 1);
    assert_eq!(media_ids(&from_m3u[..original.len()]), original);
    let last = from_m3u.last().unwrap();
    assert_eq!(last.media_item_id, None);
    assert!(last.note.as_ref().unwrap().contains("hors médiathèque"));

    invalid(core(import(32, "n'importe quoi").await));
}

#[test]
fn exchange_formats_are_pure_and_reject_newer_versions() {
    let cues = |cue_out_ms| CuePointsDto {
        cue_out_ms: Some(cue_out_ms),
        ..Default::default()
    };
    let top = LogEntryDto {
        id: 1,
        media_item_id: Some(10),
        kind: ItemKind::Jingle,
        title: "Top".into(),
        file_path: "/j/top.wav".into(),
        duration_ms: 5000,
        cues: cues(5000),
        timing: 1,
        fixed_time_utc: Some(t0()),
        scheduled_at_utc: t0(),
        source_label: Some("Jingle".into()),
        ..Default::default()
    };
    let song = LogEntryDto {
        id: 2,
        position: 1,
        media_item_id: Some(11),
        kind: ItemKind::Music,
        title: "Titre \"A\" & B".into(),
        artist: "Artiste <X>".into(),
        file_path: "/m/a.flac".into(),
        duration_ms: 200_000,
        cues: cues(200_000),
        scheduled_at_utc: t0() + chrono::TimeDelta::seconds(5),
        source_label: Some("Musique".into()),
        note: Some("note".into()),
        ..Default::default()
    };
    let hour = LogHourDto {
        station_id: 1,
        hour_start_utc: t0(),
        clock_name: Some("Test".into()),
        entries: vec![top, song],
        ..Default::default()
    };
    let back = log_hour_exchange::from_xml(&log_hour_exchange::to_xml(&hour).unwrap()).unwrap();
    assert_eq!(back.len(), 2);
    assert_eq!(
        (back[1].title.as_str(), back[1].artist.as_str()),
        ("Titre \"A\" & B", "Artiste <X>")
    );
    assert_eq!((back[0].timing, back[0].offset_ms), (EntryTiming::Hard, 0));
    let m3u = log_hour_exchange::from_m3u(&log_hour_exchange::to_m3u(&hour));
    assert_eq!(m3u.len(), 2);
    assert_eq!((m3u[1].artist.as_str(), m3u[1].duration_ms), ("Artiste <X>", 200_000));
    assert!(log_hour_exchange::from_xml("<LogHour version=\"9\" />").is_err());
}
