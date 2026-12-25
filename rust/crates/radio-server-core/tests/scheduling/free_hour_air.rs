//! Heure libre a l'antenne (`FreeHourAirTests`) : l'emission passe en entier, l'heure suivante reprend a sa fin sur la ligne prevue a cet instant, sans silence.

use chrono::TimeDelta;
use radio_automation::{EntryEventKind, EntryStatus, EntryTiming};
use radio_contracts::{DateTime, ItemKind, media_delete_rules, voice_track_conventions};
use radio_server_core::scheduling::scheduling_service::Author;
use radio_server_data::params;

use crate::air::AirSimulation;
use crate::free_hour_setup::{
    Day, REAL_SHOW_MS, Setup, assert_near, end_of, h, min, planned_at, planned_index, sec, span, synthetic, y, z,
};
use crate::station::{SHOW_OFFSET_MS, SHOW_TITLE};

const HOUR_MS: i64 = 3_600_000;

async fn prepare(show_ms: i64) -> Setup {
    let s = Setup::new(Day {
        show_ms,
        ..Default::default()
    })
    .await;
    s.load(h(), min(5)).await;
    s
}

/// L'heure H a l'antenne : son emission est partie a +04:05.
async fn on_air(show_ms: i64) -> Setup {
    let s = prepare(show_ms).await;
    s.show_on_air(h(), h().add_ms(SHOW_OFFSET_MS));
    s
}

/// Fin de l'emission du cas reel : 13:03:20.
fn resume_at() -> DateTime {
    y() + sec(200)
}

/// L'heure Y faite a la main elle aussi, libre, son emission de `minutes`.
async fn second_free_hour(minutes: i64) -> Setup {
    let s = Setup::new(Day::default()).await;
    let xml = s.st.show_hour_xml(minutes * 60_000, None, None);
    s.service
        .import_hour(s.st.station_id, y(), &xml, 0, Author::default())
        .await
        .unwrap();
    s.mark_free(y(), h()).await;
    s.load(h(), min(5)).await;
    s.show_on_air(h(), h().add_ms(SHOW_OFFSET_MS));
    s
}

/// « Vider » : retire ce qui est a venir et rend ses heures au chargement.
async fn clear(s: &Setup, now: DateTime) -> usize {
    let mut hours: Vec<DateTime> = s
        .store
        .list()
        .iter()
        .filter(|e| e.is_pending())
        .filter_map(|e| e.log_hour_utc)
        .collect();
    hours.dedup();
    s.store.shared().clear_pending();
    let port = s.port();
    s.loader.release_removed_hours(s.st.station_id, &port, hours, now).await.unwrap()
}

#[tokio::test]
async fn real_case_the_show_passes_whole_and_the_next_hour_resumes_at_the_end_on_the_line_planned_then_without_silence() {
    let s = Setup::new(Day::default()).await;
    // Un spot juste apres le top de l'heure suivante : il tombe avant la reprise, il ne passera pas et l'incident le nomme.
    let spot = s.media("`Kind` = 4").await[0].id;
    s.service
        .insert_entry(s.st.station_id, y(), 1, spot, 0, Author::new("test", None), None)
        .await
        .unwrap();
    s.load(h(), min(5)).await;

    let mut sim = AirSimulation::on(s.store.shared(), h());
    sim.engine.play_next();
    sim.run_until(h() + min(45) + sec(10));
    s.load(sim.now(), min(15)).await;

    let rows = s.rows(y()).await;
    let k = planned_index(&rows, resume_at());
    let planned = &rows[k];
    assert!(k > 1, "le top et le spot sont prevus avant la reprise");
    let not_aired = "non diffusé : heure libre de 12 h jusqu'à 13:03:20";
    assert!(
        rows[..k]
            .iter()
            .all(|r| r.state == 3 && r.playlist_entry_id.is_none() && r.note.as_ref().unwrap().starts_with(not_aired)),
        "ce qui etait prevu avant la reprise ne passe pas : etat 3, note, jamais insere"
    );
    assert!(rows[k..].iter().all(|r| r.state == 1 && r.playlist_entry_id.is_some()));
    let lines = s.lines(y());
    assert_eq!(lines.len(), rows.len() - k);
    assert_eq!(lines[0].title, planned.title);
    assert_eq!(
        lines[0].timing,
        EntryTiming::Normal,
        "la ligne de reprise part a la suite de l'heure libre, sans attendre"
    );
    let markers: Vec<_> = lines[1..].iter().filter(|e| e.timing != EntryTiming::Normal).collect();
    assert!(
        markers.iter().all(|e| e.fixed_time_utc > Some(resume_at())),
        "les reperes plus loin restent"
    );
    assert_eq!(markers.len(), rows[k + 1..].iter().filter(|r| r.timing != 0).count());
    let incidents = s.incidents();
    assert_eq!(incidents.len(), 1);
    assert_eq!(incidents[0].kind, "programmation");
    let label = media_delete_rules::label(Some(&planned.artist), Some(&planned.title));
    for part in [
        "Heure libre de 12 h jusqu'à 13:03:20",
        &format!("reprend à 13:03:20 sur « {label} »"),
        "spot « Annonceur — Spot 0 »",
        "« Jingle",
    ] {
        assert!(incidents[0].message.contains(part), "{part} : {}", incidents[0].message);
    }
    assert_eq!(s.st.hour_state(y()).await, 1);

    sim.run_until(y() + min(45) + sec(10));
    s.load(sim.now(), min(15)).await;
    let next_top = s.lines(z())[0].clone();
    assert_eq!(
        next_top.timing,
        EntryTiming::Hard,
        "l'heure d'apres est ordinaire : son top garde son heure fixe"
    );
    sim.run_until(z() + sec(30));

    let show = s.show();
    assert_near(sim.start_of(show.id).unwrap(), h().add_ms(SHOW_OFFSET_MS), 100, "partie a +04:05");
    let end = end_of(&sim, show.id);
    assert_eq!(end.kind, EntryEventKind::Ended, "jamais coupee");
    assert!(
        (end.played.total_milliseconds() - span(REAL_SHOW_MS).total_milliseconds()).abs() < 100.0,
        "passee en entier"
    );
    let events = sim.events();
    assert!(
        !events
            .iter()
            .any(|e| e.entry.log_hour_utc == Some(h()) && matches!(e.kind, EntryEventKind::Skipped | EntryEventKind::Cut)),
        "rien n'est saute ni coupe dans l'heure libre"
    );
    assert!(s.lines(h()).iter().all(|e| e.status == EntryStatus::Played));

    assert_near(sim.start_of(lines[0].id).unwrap(), resume_at(), 50, "la ligne prevue a 13:03:20");
    assert!(
        !events
            .iter()
            .any(|e| e.kind == EntryEventKind::Started && e.at_utc >= y() && e.at_utc < resume_at().add_ms(-50)),
        "rien ne part entre le top et la reprise : l'emission continue"
    );
    assert_eq!(sim.silent_blocks, [], "jamais de silence, ni a la reprise ni ailleurs");
    assert_near(sim.start_of(next_top.id).unwrap(), z(), 50, "le top d'apres part a l'heure");
    assert!(!sim.incidents().iter().any(|i| i.message.contains("dépassée")));
}

#[tokio::test]
async fn a_free_hour_of_58_minutes_ends_before_the_top_the_next_hour_keeps_its_top_on_time_and_nothing_is_skipped() {
    let s = prepare(58 * 60_000 - SHOW_OFFSET_MS).await;
    let mut sim = AirSimulation::on(s.store.shared(), h());
    sim.engine.play_next();
    sim.run_until(h() + min(45) + sec(10));
    s.load(sim.now(), min(15)).await;
    assert!(
        s.rows(y()).await.iter().all(|r| r.state == 1),
        "l'heure libre finit avant le top : l'heure suivante arrive entiere, comme avant"
    );
    let top = s.lines(y())[0].clone();
    assert_eq!((top.timing, top.fixed_time_utc), (EntryTiming::Hard, Some(y())));
    assert!(s.incidents().is_empty());
    sim.run_until(y() + sec(30));
    assert_eq!(end_of(&sim, s.show().id).kind, EntryEventKind::Ended);
    assert_near(sim.start_of(top.id).unwrap(), y(), 50, "le top part a son heure");
}

#[tokio::test]
async fn a_two_hour_show_covers_the_next_hour_entirely_then_the_hour_after_resumes_at_its_end() {
    let s = on_air(2 * HOUR_MS - SHOW_OFFSET_MS + 200_000).await; // fin a Z+03:20
    assert_eq!(s.load_at_45(h()).await, 0, "rien de l'heure couverte n'entre dans la playlist");
    assert!(
        s.rows(y())
            .await
            .iter()
            .all(|r| r.state == 3 && r.playlist_entry_id.is_none() && r.note.as_ref().unwrap().contains("jusqu'à 14:03:20"))
    );
    assert_eq!(
        s.st.hour_state(y()).await,
        1,
        "l'heure couverte est traitee : elle n'est pas rechargee"
    );
    let messages = s.messages();
    assert_eq!(messages.len(), 1);
    assert!(messages[0].contains("elle couvre toute l'heure de 13 h"));
    assert!(s.lines(y()).is_empty());

    s.load_at_45(y()).await;
    let rows = s.rows(z()).await;
    let first = s.lines(z())[0].clone();
    assert_eq!(
        first.title,
        planned_at(&rows, z() + sec(200)).title,
        "l'heure d'apres reprend a la fin de l'emission, sur la ligne prevue a cet instant"
    );
    assert_eq!(first.timing, EntryTiming::Normal);
    assert_eq!(s.index_of(first.id), s.index_of(s.show().id) + 1, "juste apres l'emission");
}

#[tokio::test]
async fn two_free_hours_in_a_row_the_second_follows_whole_without_its_top_and_the_third_resumes_at_its_end() {
    let s = second_free_hour(50).await;
    s.load_at_45(h()).await;
    let (second, rows) = (s.lines(y()), s.rows(y()).await);
    assert_eq!(second.len(), rows.len(), "une heure libre a la suite arrive entiere, rien n'expire");
    assert!(
        second.iter().all(|e| e.timing == EntryTiming::Normal),
        "sa premiere ligne part sans attendre son top"
    );
    assert!(rows.iter().all(|r| r.state == 1));
    assert!(s.incidents().is_empty());

    s.show_on_air(y(), (y() + sec(200)).add_ms(SHOW_OFFSET_MS)); // emission de la seconde a l'antenne
    // Fin prevue de la seconde : 13:03:20 + 04:05 + 50:00 = 13:57:25 (heure locale), avant le top de 14 h : l'heure d'apres garde son top.
    s.load_at_45(y()).await;
    let third = &s.lines(z())[0];
    assert_eq!((third.timing, third.fixed_time_utc), (EntryTiming::Hard, Some(z())));
}

#[tokio::test]
async fn two_free_hours_in_a_row_that_overrun_the_third_hour_resumes_at_the_end_of_the_second() {
    let s = second_free_hour(58).await;
    s.load_at_45(h()).await;
    s.show_on_air(y(), (y() + sec(200)).add_ms(SHOW_OFFSET_MS));
    // Fin prevue de la seconde : Y+03:20 + 04:05 + 58:00 = Z+05:25.
    s.load_at_45(y()).await;
    let first = &s.lines(z())[0];
    assert_eq!(first.title, planned_at(&s.rows(z()).await, z() + sec(325)).title);
    assert_eq!(first.timing, EntryTiming::Normal);
    let messages = s.messages();
    assert_eq!(messages.len(), 1);
    assert!(messages[0].starts_with("Heure libre de 13 h jusqu'à 14:05:25"));
}

#[tokio::test]
async fn the_resume_line_loses_an_imposed_time_already_passed_and_later_markers_stay() {
    let s = on_air(REAL_SHOW_MS).await;
    // Heure fixe posee a la main sur la ligne prevue a la reprise, plus tot qu'elle : son heure est passee quand l'heure reprend.
    let rows = s.rows(y()).await;
    let planned = planned_at(&rows, resume_at());
    s.update_row(planned.id, "`Timing` = 1, `FixedTimeUtc` = `ScheduledAtUtc`", params![])
        .await;
    s.load_at_45(h()).await;
    let lines = s.lines(y());
    assert_eq!(lines[0].title, planned.title);
    assert_eq!(
        lines[0].timing,
        EntryTiming::Normal,
        "une heure fixe deja passee a la reprise ferait couper ou sauter"
    );
    let soft: Vec<_> = lines
        .iter()
        .filter(|e| e.timing == EntryTiming::Soft)
        .map(|e| e.fixed_time_utc.unwrap())
        .collect();
    assert_eq!(soft, [y() + min(20), y() + min(40)]);
}

#[tokio::test]
async fn a_resume_inside_the_top_takes_the_top_without_its_fixed_time() {
    // Emission finie 4 s apres l'heure : le top (8 s) est la ligne prevue a cet instant ; il part a la suite, sans son heure fixe.
    let s = on_air(HOUR_MS - SHOW_OFFSET_MS + 4000).await;
    s.load_at_45(h()).await;
    let (rows, lines) = (s.rows(y()).await, s.lines(y()));
    assert!(
        rows.iter().all(|r| r.state == 1),
        "rien n'expire : le top est la ligne prevue a 13:00:04"
    );
    assert_eq!(lines.len(), rows.len());
    assert_eq!(lines[0].title, rows[0].title);
    assert_eq!(
        (lines[0].timing, lines[0].fixed_time_utc),
        (EntryTiming::Normal, None),
        "le top implicite de la position 0 est passe a la reprise"
    );
    assert!(s.incidents().is_empty());
}

#[tokio::test]
async fn a_resume_on_an_empty_voice_slot_goes_to_the_next_line_without_the_time_carried_from_the_slot() {
    let s = on_air(REAL_SHOW_MS).await;
    // La ligne prevue a la reprise devient un emplacement voice track vide, a heure fixe : il est retire au chargement et son heure passerait a la suivante.
    let rows = s.rows(y()).await;
    let k = planned_index(&rows, resume_at());
    let empty = "`Kind` = ?, `MediaItemId` = NULL, `FilePath` = '', `Title` = 'Voix', `Artist` = ?, `VoiceSlotMs` = `DurationMs`, `Timing` = 1, `FixedTimeUtc` = `ScheduledAtUtc`";
    s.update_row(
        rows[k].id,
        empty,
        params![ItemKind::Voicetrack.value(), voice_track_conventions::ARTIST],
    )
    .await;
    s.load_at_45(h()).await;
    let first = &s.lines(y())[0];
    assert_eq!(
        first.title,
        rows[k + 1].title,
        "l'emplacement vide n'est jamais diffuse : la ligne d'apres reprend"
    );
    assert_eq!(
        first.timing,
        EntryTiming::Normal,
        "l'heure reportee de l'emplacement est passee a la reprise"
    );
    assert!(s.incidents().iter().any(|i| i.kind == "voicetrack"));
    assert_eq!(s.rows(y()).await[k].state, 3);
}

#[tokio::test]
async fn with_a_long_horizon_the_hours_loaded_in_the_same_pass_follow_the_rule_and_the_hour_after_keeps_its_top() {
    let s = Setup::new(Day::default()).await;
    s.load(h(), min(125)).await;
    let next = &s.lines(y())[0];
    assert_eq!(
        next.title,
        planned_at(&s.rows(y()).await, resume_at()).title,
        "projection depuis le top de l'heure libre, chargee dans la meme passe"
    );
    assert_eq!(next.timing, EntryTiming::Normal);
    let after = &s.lines(z())[0];
    assert_eq!(
        (after.timing, after.fixed_time_utc),
        (EntryTiming::Hard, Some(z())),
        "l'heure libre finit avant 14 h : l'heure d'apres reste ordinaire, meme si l'heure calee deborde"
    );
    let timings: Vec<_> = s.lines(h()).iter().map(|e| e.timing.value()).collect();
    assert_eq!(timings, [1, 0, 0, 0, 0]);
}

#[tokio::test]
async fn load_next_hour_aligns_the_next_hour_and_after_clearing_it_is_aligned_again() {
    let s = on_air(REAL_SHOW_MS).await;
    let rows = s.rows(y()).await;
    let planned = planned_at(&rows, resume_at());
    // Le top porte deja une note : elle reste derriere celle de l'heure libre, sans doublon apres un second chargement.
    s.update_row(rows[0].id, "`Note` = 'remplacé à la main'", params![]).await;

    // « Charger l'heure suivante » a 12:30 (heure locale) : meme porte, meme regle.
    let now = h() + min(30);
    let load_next = async |now: DateTime| s.loader.load_next_hour(s.st.station_id, &s.port(), now).await.unwrap();
    assert_eq!(load_next(now).await.hour_start_utc, Some(y()));
    let first = &s.lines(y())[0];
    assert_eq!((&first.title, first.timing), (&planned.title, EntryTiming::Normal));

    // « Vider » : l'heure a venir est rendue au chargement, puis rechargee : calee de nouveau, une seule fois.
    assert_eq!(clear(&s, now).await, 1);
    assert_eq!(s.st.hour_state(y()).await, 0);
    s.load(now + sec(5), min(15)).await;
    load_next(now + sec(10)).await;
    let again = s.coming(y());
    assert_eq!((&again[0].title, again[0].timing), (&planned.title, EntryTiming::Normal));
    assert_eq!(s.lines(y()).len(), again.len(), "une seule fois dans la playlist");
    let rows = s.rows(y()).await;
    assert_eq!(rows.iter().filter(|r| r.state == 1).count(), again.len());
    assert_eq!(
        rows[0].note.as_deref(),
        Some("non diffusé : heure libre de 12 h jusqu'à 13:03:20 · remplacé à la main"),
        "la note de la ligne reste, celle de l'heure libre n'est pas doublée"
    );
    for r in rows.iter().filter(|r| r.state == 3) {
        assert_eq!(r.note.as_ref().unwrap().matches("heure libre").count(), 1);
    }
}

#[tokio::test]
async fn a_line_out_of_the_log_at_a_fixed_time_before_the_resume_no_longer_cuts_the_free_hour() {
    // Relecture (remarque 3) : un evenement a insere a l'avance une ligne a 13:01:00 (heure fixe) ; l'heure libre finit a 13:03:20 : elle passe a la reprise.
    let s = on_air(REAL_SHOW_MS).await;
    let mut line = synthetic("Annonce de l'événement", "annonce", 8000);
    (line.timing, line.fixed_time_utc) = (EntryTiming::Hard, Some(y() + min(1)));
    let line = s.store.shared().append(line);
    s.load_at_45(h()).await;
    assert_eq!(
        (line.timing(), line.fixed_time_utc()),
        (EntryTiming::Normal, None),
        "elle couperait l'heure libre à 13:01"
    );
}

#[tokio::test]
async fn after_clearing_an_hour_reloaded_the_ordinary_way_keeps_no_free_hour_note_and_no_new_incident() {
    // Relecture (remarque 2) : l'heure calee est videe puis revient alors que l'heure libre n'est plus a l'antenne : chemin ordinaire, sans la note.
    let s = on_air(REAL_SHOW_MS).await;
    s.load_at_45(h()).await;
    assert!(s.rows(y()).await.iter().any(|r| r.state == 3));
    let incidents = s.incidents().len();
    let now = h() + min(50);
    // L'emission est arretee (jouee), puis « Vider » : l'heure suivante revient par le chemin ordinaire.
    s.store.edit(|list| {
        let show = list.iter().find(|e| e.title() == SHOW_TITLE).unwrap();
        show.update(|e| (e.status, e.ended_at_utc) = (EntryStatus::Played, Some(now)));
    });
    assert_eq!(clear(&s, now).await, 1);
    let port = s.port();
    let next = s.loader.load_next_hour(s.st.station_id, &port, now + sec(5));
    next.await.unwrap();
    assert!(
        s.rows(y())
            .await
            .iter()
            .all(|r| r.state == 1 && !r.note.as_ref().is_some_and(|n| n.starts_with("non diffusé"))),
        "chemin ordinaire : l'heure entière, sans la note de l'heure libre"
    );
    assert_eq!(s.lines(y())[0].timing, EntryTiming::Hard);
    assert_eq!(s.incidents().len(), incidents, "aucun incident de plus");
}

#[tokio::test]
async fn a_free_hour_loaded_at_its_time_keeps_its_top_and_loses_imported_inner_fixed_times() {
    // Heure importee avec une heure fixe interne (titre a +00:38) : marquee libre, elle la perd au marquage, et au chargement par securite.
    let s = Setup::new(Day {
        hard_at_ms: Some(38_000),
        ..Default::default()
    })
    .await;
    let rows = s.rows(h()).await;
    assert!(rows[1..].iter().all(|r| r.timing == 0), "retirees au marquage");
    // Une heure fixe interne revenue en base (import d'une image plus ancienne) : retiree au chargement.
    let at = h() + TimeDelta::seconds(38);
    s.update_row(rows[2].id, "`Timing` = 1, `FixedTimeUtc` = ?", params![at]).await;
    s.load(h(), min(5)).await;
    let lines = s.lines(h());
    assert_eq!(
        (lines[0].timing, lines[0].fixed_time_utc),
        (EntryTiming::Hard, Some(h())),
        "l'heure libre part a son top"
    );
    assert!(
        lines[1..].iter().all(|e| e.timing == EntryTiming::Normal),
        "rien ne la coupe ensuite"
    );
}
