//! Retention des lignes jouees (retour staging du 2026-09-23 : « j'ai la playlist depuis minuit ; il faudrait juste l'heure ») : l'heure locale en cours seulement, plafond, jamais la ligne
//! a l'antenne ni la suite.

use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};

use radio_automation::playlist_retention::{DEFAULT_MAX_PLAYED, apply_now, hour_start_utc};
use radio_automation::*;
use radio_contracts::{DateTime, ItemKind, TimeZone};

use crate::common::{cues, ids, titles};

const PLUS_2: TimeZone = TimeZone::Etc__GMTMinus2;
const PLUS_530: TimeZone = TimeZone::Asia__Kolkata;

/// 15:00 a Paris, plus `seconds`.
fn hour_start(seconds: i64) -> DateTime {
    DateTime::utc(2026, 9, 23, 13, 0, 0).add_ms(seconds * 1000)
}

fn entry(title: impl Into<String>, status: EntryStatus) -> PlaylistEntry {
    let title = title.into();
    PlaylistEntry {
        kind: ItemKind::Music,
        artist: "A".to_owned(),
        file_path: format!("/m/{title}.wav"),
        title,
        duration_ms: 180_000,
        cues: cues(0, 180_000, 177_000),
        status,
        ..Default::default()
    }
}

fn ended(title: impl Into<String>, status: EntryStatus, at: DateTime) -> PlaylistEntry {
    PlaylistEntry {
        ended_at_utc: Some(at),
        started_at_utc: Some(at.add_ms(-180_000)),
        ..entry(title, status)
    }
}

fn apply(pl: &Playlist, now: DateTime, zone: TimeZone) -> usize {
    apply_now(pl, now, zone, DEFAULT_MAX_PLAYED)
}

#[test]
fn remove_played_removes_only_done_entries_and_bumps_the_version_once() {
    let pl = Playlist::new();
    let all = [
        EntryStatus::Played,
        EntryStatus::Skipped,
        EntryStatus::Error,
        EntryStatus::Playing,
        EntryStatus::Loaded,
        EntryStatus::Queued,
    ];
    for (title, status) in ["A", "B", "C", "D", "E", "F"].into_iter().zip(all) {
        pl.append(entry(title, status));
    }
    let version = pl.version();
    let changed = Arc::new(AtomicI32::new(0));
    let seen = changed.clone();
    pl.changed.subscribe(move |()| {
        seen.fetch_add(1, Ordering::SeqCst);
    });

    assert_eq!(pl.remove_played(|_| true), 3);

    assert_eq!(
        titles(&pl),
        ["D", "E", "F"],
        "la ligne a l'antenne, la prechargee et la suite restent"
    );
    assert_eq!(pl.version(), version + 1);
    assert_eq!(
        changed.load(Ordering::SeqCst),
        1,
        "une seule notification pour les abonnes (magasin, WebSocket)"
    );

    assert_eq!(pl.remove_played(|_| true), 0);
    assert_eq!(pl.version(), version + 1, "rien retire : pas de version, pas d'ecriture");
    assert_eq!(changed.load(Ordering::SeqCst), 1);
}

#[test]
fn remove_played_with_a_predicate_keeps_the_other_done_entries() {
    let pl = Playlist::new();
    let a = pl.append(entry("A", EntryStatus::Played)).id();
    let b = pl.append(entry("B", EntryStatus::Played)).id();
    let c = pl.append(entry("C", EntryStatus::Queued)).id();
    assert_eq!(pl.remove_played(|e| e.id() == a), 1);
    assert_eq!(ids(&pl), [b, c]);
    // Le predicat ne peut pas retirer une ligne en attente meme s'il le demande.
    assert_eq!(pl.remove_played(|_| true), 1);
    assert_eq!(titles(&pl), ["C"]);
}

#[test]
fn clear_pending_removes_queued_and_loaded_only() {
    let pl = Playlist::new();
    let all = [EntryStatus::Played, EntryStatus::Playing, EntryStatus::Loaded, EntryStatus::Queued];
    for (title, status) in ["A", "B", "C", "D"].into_iter().zip(all) {
        pl.append(entry(title, status));
    }
    let version = pl.version();
    assert_eq!(pl.clear_pending(), 2);
    assert_eq!(titles(&pl), ["A", "B"]);
    assert_eq!(pl.version(), version + 1);
    assert_eq!(pl.clear_pending(), 0);
    assert_eq!(pl.version(), version + 1);
}

#[test]
fn hour_start_utc_follows_the_station_time_zone() {
    let now = DateTime::utc(2026, 9, 23, 13, 20, 0);
    assert_eq!(hour_start_utc(now, TimeZone::UTC), hour_start(0));
    assert_eq!(
        hour_start_utc(now, PLUS_2),
        hour_start(0),
        "15:20 a Paris : l'heure locale a commence a 15:00, soit 13:00 UTC"
    );
    assert_eq!(
        hour_start_utc(now, PLUS_530),
        DateTime::utc(2026, 9, 23, 12, 30, 0),
        "18:50 en Inde : l'heure locale a commence a 18:00, soit 12:30 UTC"
    );
    assert_eq!(
        hour_start_utc(hour_start(0), PLUS_2),
        hour_start(0),
        "pile a l'heure : rien d'ecoule"
    );
    assert_eq!(
        hour_start_utc(DateTime::utc(2026, 9, 23, 22, 59, 59), PLUS_2),
        DateTime::utc(2026, 9, 23, 22, 0, 0),
        "00:59:59 local le lendemain : l'heure locale a commence a minuit, 22:00 UTC"
    );
}

#[test]
fn apply_removes_played_lines_of_previous_hours_and_keeps_the_current_hour() {
    let pl = Playlist::new();
    pl.append(ended("A", EntryStatus::Played, hour_start(-120)));
    pl.append(ended("B", EntryStatus::Skipped, hour_start(-1)));
    pl.append(entry("N", EntryStatus::Skipped));
    pl.append(PlaylistEntry {
        scheduled_at_utc: Some(hour_start(-1200)),
        ..entry("S", EntryStatus::Skipped)
    });
    pl.append(ended("C", EntryStatus::Played, hour_start(0)));
    pl.append(ended("D", EntryStatus::Error, hour_start(300)));
    pl.append(entry("E", EntryStatus::Playing));
    pl.append(entry("F", EntryStatus::Queued));

    assert_eq!(apply(&pl, hour_start(1200), PLUS_2), 4);

    assert_eq!(
        titles(&pl),
        ["C", "D", "E", "F"],
        "une fin pile au debut de l'heure reste ; une ligne terminee sans aucun horodatage est ancienne ; l'heure planifiee sert de repli"
    );
    // Passage a l'heure suivante : l'heure precedente disparait d'un coup, la ligne a l'antenne et la suite restent.
    assert_eq!(apply(&pl, hour_start(3601), PLUS_2), 2);
    assert_eq!(titles(&pl), ["E", "F"]);
}

#[test]
fn apply_caps_the_number_of_played_lines_kept_in_the_hour() {
    let pl = Playlist::new();
    for i in 0..50 {
        pl.append(ended(format!("P{i}"), EntryStatus::Played, hour_start(60 * (1 + i))));
    }
    pl.append(entry("E", EntryStatus::Playing));
    pl.append(entry("F", EntryStatus::Queued));

    assert_eq!(apply(&pl, hour_start(55 * 60), PLUS_2), 10, "plafond par defaut : 40 lignes jouees");

    let kept = titles(&pl);
    let expected: Vec<String> = (10..50).map(|i| format!("P{i}")).collect();
    assert_eq!(kept[..40], expected, "les plus anciennes partent, l'ordre reste");
    assert_eq!(kept[40..], ["E", "F"]);

    assert_eq!(apply_now(&pl, hour_start(55 * 60), PLUS_2, 0), 40);
    assert_eq!(titles(&pl), ["E", "F"]);
    assert_eq!(
        apply(&pl, hour_start(56 * 60), PLUS_2),
        0,
        "rien a faire : pas de version, pas d'ecriture"
    );
}

#[test]
fn apply_never_touches_playing_loaded_or_queued_lines_even_when_they_look_old() {
    let pl = Playlist::new();
    let yesterday = Some(hour_start(-86_400));
    pl.append(PlaylistEntry {
        started_at_utc: yesterday,
        ..entry("E", EntryStatus::Playing)
    });
    pl.append(PlaylistEntry {
        scheduled_at_utc: yesterday,
        ..entry("L", EntryStatus::Loaded)
    });
    pl.append(PlaylistEntry {
        fixed_time_utc: yesterday,
        ..entry("Q", EntryStatus::Queued)
    });
    let version = pl.version();

    assert_eq!(apply_now(&pl, hour_start(1800), TimeZone::UTC, 0), 0);

    assert_eq!(pl.snapshot().len(), 3);
    assert_eq!(pl.version(), version);
}
