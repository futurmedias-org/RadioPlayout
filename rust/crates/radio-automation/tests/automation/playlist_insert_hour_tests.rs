//! Insertion d'une heure de log a sa place dans la playlist (complement ADR-0011 du 2026-09-27), sans audio.

use radio_automation::*;
use radio_contracts::DateTime;

use crate::common::{at, cues, secs, titles};

/// 19 h UTC, plus `hours`.
fn hour(hours: i64) -> DateTime {
    DateTime::utc(2026, 9, 25, 19, 0, 0).add_ms(hours * 3_600_000)
}

fn minutes(at: DateTime, minutes: i32) -> DateTime {
    at.plus(secs(f64::from(minutes) * 60.0))
}

fn line(title: impl Into<String>) -> PlaylistEntry {
    PlaylistEntry {
        title: title.into(),
        file_path: "const:0.5:48000".to_owned(),
        duration_ms: 60_000,
        cues: cues(0, 60_000, 57_000),
        ..Default::default()
    }
}

fn status(title: &str, status: EntryStatus) -> PlaylistEntry {
    PlaylistEntry { status, ..line(title) }
}

fn hour_lines(h: DateTime, n: i32) -> Vec<PlaylistEntry> {
    let hh = h.hour();
    let top = PlaylistEntry {
        scheduled_at_utc: Some(h),
        ..at(line(format!("top {hh}")), EntryTiming::Hard, h)
    };
    let rest = (1..n).map(|i| PlaylistEntry {
        scheduled_at_utc: Some(minutes(h, i * 4)),
        ..line(format!("{hh} ligne {i}"))
    });
    std::iter::once(top).chain(rest).collect()
}

#[test]
fn the_hour_goes_right_after_the_previous_hour_and_before_a_later_one_already_there() {
    let p = Playlist::new();
    p.append(status("18 jouee", EntryStatus::Played));
    p.insert_hour(hour(-1), hour_lines(hour(-1), 3));
    p.insert_hour(hour(1), hour_lines(hour(1), 2)); // chargee en avance (bouton « Charger l'heure suivante » deux fois)
    let added = p.insert_hour(hour(0), hour_lines(hour(0), 3));
    assert_eq!(added.len(), 3);
    for e in &added {
        let e = e.snapshot();
        assert_eq!((e.log_hour_utc, e.origin), (Some(hour(0)), EntryOrigin::Log));
        assert!(e.id > 0);
    }
    let expected = [
        "18 jouee",
        "top 18",
        "18 ligne 1",
        "18 ligne 2",
        "top 19",
        "19 ligne 1",
        "19 ligne 2",
        "top 20",
        "20 ligne 1",
    ];
    assert_eq!(titles(&p), expected);
}

#[test]
fn loading_the_same_hour_twice_changes_nothing() {
    let p = Playlist::new();
    assert_eq!(p.insert_hour(hour(0), hour_lines(hour(0), 3)).len(), 3);
    let version = p.version();
    assert!(
        p.insert_hour(hour(0), hour_lines(hour(0), 3)).is_empty(),
        "heure deja presente : pas de doublon"
    );
    assert_eq!(p.version(), version);
    // Meme quand ses lignes sont deja jouees ou sautees
    p.with(|list| list.iter().for_each(|e| e.set_status(EntryStatus::Played)));
    assert!(p.insert_hour(hour(0), hour_lines(hour(0), 3)).is_empty());
    assert_eq!(p.snapshot().len(), 3);
}

#[test]
fn lines_without_planned_time_already_waiting_stay_in_front_of_the_new_hour() {
    let p = Playlist::new();
    p.insert_hour(hour(-1), hour_lines(hour(-1), 2));
    p.append(PlaylistEntry {
        origin: EntryOrigin::Manual,
        ..line("inséré par l'animateur")
    });
    p.append(line("secours"));
    p.insert_hour(hour(0), hour_lines(hour(0), 2));
    assert_eq!(
        titles(&p),
        ["top 18", "18 ligne 1", "inséré par l'animateur", "secours", "top 19", "19 ligne 1"]
    );
}

#[test]
fn a_fixed_time_line_inserted_early_inside_the_hour_is_placed_among_its_lines_by_time() {
    let p = Playlist::new();
    p.insert_hour(hour(-1), hour_lines(hour(-1), 2));
    p.append(at(line("flash 19:10"), EntryTiming::Hard, minutes(hour(0), 10))); // evenement insere avant le chargement de l'heure
    p.append(at(line("jingle 20:00"), EntryTiming::Hard, hour(1))); // prevu plus tard : l'heure passe devant
    p.insert_hour(hour(0), hour_lines(hour(0), 4)); // lignes a 19:00, 19:04, 19:08, 19:12
    let expected = [
        "top 18",
        "18 ligne 1",
        "top 19",
        "19 ligne 1",
        "19 ligne 2",
        "flash 19:10",
        "19 ligne 3",
        "jingle 20:00",
    ];
    assert_eq!(titles(&p), expected);
}

#[test]
fn never_inserted_in_front_of_what_is_on_air_or_already_played() {
    let p = Playlist::new();
    p.append(status("20 jouee", EntryStatus::Played));
    let later = p.append(status("20 a l'antenne", EntryStatus::Playing));
    later.update(|e| e.log_hour_utc = Some(hour(1)));
    p.insert_hour(hour(0), hour_lines(hour(0), 2));
    assert_eq!(titles(&p), ["20 jouee", "20 a l'antenne", "top 19", "19 ligne 1"]);
}
