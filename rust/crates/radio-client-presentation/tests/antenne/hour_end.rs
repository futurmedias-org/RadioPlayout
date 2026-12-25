//! Fin de l'heure a l'antenne : colonne « Fin » et ligne de synthese sous la derniere ligne de l'heure, avec le trou comble par le bouche-trou ou le
//! debordement coupe en fondu.

use chrono::{NaiveDate, NaiveDateTime, TimeDelta};
use radio_audio::TimeSpan;
use radio_client_presentation::{
    local_time::to_local,
    view_models::{hour_end_summary, time_text},
};
use radio_contracts::{CuePointsDto, DateTime, ItemKind, PlaylistEntryDto, StationStateDto, UserRole};

use super::{
    harness::seconds,
    support::{Line, Linked, server_state},
};

/// Top de 02:00 a Paris (mercredi 30/09).
fn top() -> DateTime {
    DateTime::utc(2026, 9, 30, 0, 0, 0)
}

fn line(id: i64, kind: ItemKind, artist: &str, title: &str, duration_ms: i32, log_hour: DateTime) -> PlaylistEntryDto {
    PlaylistEntryDto {
        id,
        media_item_id: Some(100 + id),
        kind,
        title: title.to_owned(),
        artist: artist.to_owned(),
        file_path: format!("/media/{id}.mp3"),
        duration_ms,
        cues: CuePointsDto {
            cue_out_ms: Some(duration_ms),
            ..CuePointsDto::default()
        },
        origin: 1,
        log_hour_utc: Some(log_hour),
        ..PlaylistEntryDto::default()
    }
}

/// 01:40:00 : « Houdini » a l'antenne (reste 5:00), « Alors on danse » 6:55, un jingle de 5 s, « Freeze » a 01:52:00, puis le top de 02:00:00 (heure fixe) et
/// deux titres de l'heure suivante.
fn on_air(freeze_ms: i32, mode: i32) -> Linked {
    let linked = Linked::new(UserRole::Host);
    linked.bench.clock.advance_to(TimeSpan::ZERO, to_local(top().add_ms(-20 * 60_000)));
    let hour = top().add_ms(-3_600_000);
    let started = |minutes: i64, status| (status, Some(top().add_ms(-minutes * 60_000)));
    let mut list = vec![
        line(1, ItemKind::Music, "Zaho de Sagazan", "La symphonie des éclairs", 231_000, hour),
        line(2, ItemKind::Music, "Dua Lipa", "Houdini", 185_000, hour),
        line(3, ItemKind::Music, "Stromae", "Alors on danse", 415_000, hour),
        line(4, ItemKind::Jingle, "", "Ma Radio — Jingle court", 5_000, hour),
        line(5, ItemKind::Music, "Kygo", "Freeze", freeze_ms, hour),
        line(6, ItemKind::Id, "", "Ma Radio — Top horaire", 8_000, top()),
        line(7, ItemKind::Music, "Angèle", "Bruxelles je t'aime", 194_000, top()),
        line(8, ItemKind::Music, "The Weeknd", "Blinding Lights", 200_000, top()),
    ];
    (list[0].status, list[0].started_at_utc) = started(28, 3);
    (list[1].status, list[1].started_at_utc) = started(23, 2);
    (list[5].timing, list[5].fixed_time_utc) = (1, Some(top()));
    linked.apply(StationStateDto {
        mode,
        playlist: list,
        current_entry_id: Some(2),
        current_remaining_ms: 300_000,
        current_position_ms: 3_000,
        offset_ms: 4000,
        ..server_state()
    });
    linked
}

fn titled(linked: &Linked, title: &str) -> Line {
    linked.bench.vm.playlist.to_vec().into_iter().find(|p| p.title == title).unwrap()
}

/// Heure du poste, a tant de secondes du top.
fn at(from_top: i64) -> String {
    time_text::time_of_day(to_local(top().add_ms(from_top * 1000)))
}

#[test]
fn end_column_projects_each_line_like_the_engine_and_the_last_line_of_the_hour_says_where_the_hour_ends() {
    let linked = on_air(474_000, 0);
    let vm = &linked.bench.vm;
    let (lines, freeze) = (vm.playlist.to_vec(), titled(&linked, "Freeze"));
    assert_eq!(lines[0].end_text(), "", "ligne passee : pas de fin projetee");
    assert_eq!(lines[1].end_text(), at(-15 * 60), "a l'antenne : maintenant + reste");
    assert_eq!(lines[2].end_text(), at(-8 * 60 - 5));
    assert_eq!(freeze.time_text(), at(-8 * 60), "« Freeze » part a 01:52:00…");
    assert_eq!(freeze.end_text(), at(-6), "… et finit a 01:59:54 : l'heure ne s'arrete pas a 52");
    assert_eq!(
        freeze.hour_end_text.get(),
        Some(format!(
            "Fin de l'heure {} · top {} · trou de 0:06 comblé par le bouche-trou",
            at(-6),
            at(0)
        ))
    );
    assert!(freeze.has_hour_end());
    assert!(freeze.is_hour_end_alert.get(), "plus de 5 s de trou : hors de la fenetre du top");
    assert!(
        lines.iter().filter(|p| **p != freeze).all(|p| p.hour_end_text.get().is_none()),
        "une seule fin d'heure"
    );
    assert_eq!(titled(&linked, "Ma Radio — Top horaire").end_text(), at(8));
    assert_eq!(
        vm.hour_balance.get(),
        Some(seconds(-6)),
        "meme mesure que le badge ÉCART de l'en-tete"
    );
}

#[test]
fn hour_end_line_tells_the_gap_or_the_overflow() {
    for (freeze_ms, tail, alert) in [
        (492_000, Some("déborde de 0:12, coupé en fondu"), true),  // 8:12 : finit a 02:00:12
        (481_000, Some("déborde de 0:01, coupé en fondu"), false), // 8:01 : dans la fenetre (+10 s)
        (478_000, None, false),                                    // 7:58 : sous le seuil du bouche-trou
        (430_000, Some("trou de 0:50 comblé par le bouche-trou"), true),
    ] {
        let freeze = titled(&on_air(freeze_ms, 0), "Freeze");
        let end = at(i64::from(freeze_ms) / 1000 - 8 * 60);
        let tail = tail.map(|tail| format!(" · {tail}")).unwrap_or_default();
        assert_eq!(
            freeze.hour_end_text.get(),
            Some(format!("Fin de l'heure {end} · top {}{tail}", at(0)))
        );
        assert_eq!(freeze.is_hour_end_alert.get(), alert, "{freeze_ms}");
    }
}

#[test]
fn without_the_server_gap_filler_the_hour_end_line_says_there_is_a_hole() {
    // ASSIST : le moteur ne comble pas.
    let text = titled(&on_air(474_000, 1), "Freeze").hour_end_text.get().unwrap();
    assert!(text.ends_with("· trou de 0:06 avant le top"), "{text}");
    let top: NaiveDateTime = NaiveDate::from_ymd_opt(2026, 9, 30).unwrap().and_hms_opt(2, 0, 0).unwrap();
    let before = |seconds| top - TimeDelta::seconds(seconds);
    assert_eq!(
        hour_end_summary(before(45), top, before(2), false),
        (
            "Fin de l'heure 01:59:15 · top 02:00:00 · trou de 0:43 avant le top".to_owned(),
            true
        ),
        "le top part a son ancre (1:59:58) : le trou se mesure jusqu'a son depart reel"
    );
    assert_eq!(
        hour_end_summary(before(2), top, top, true),
        ("Fin de l'heure 01:59:58 · top 02:00:00".to_owned(), false)
    );
}
