use radio_audio::TimeSpan;
use radio_automation::backtiming::{BacktimingOptions, compute};
use radio_automation::*;
use radio_contracts::{DateTime, TimeZone};

use crate::common::{at, cues, ids, secs};

fn now() -> DateTime {
    DateTime::utc(2026, 9, 21, 10, 0, 0)
}

fn after(seconds: i64) -> DateTime {
    now().plus(TimeSpan::from_secs(seconds))
}

fn entry(id: i64, seconds: i32) -> PlaylistEntry {
    PlaylistEntry {
        id,
        title: format!("T{id}"),
        artist: "A".to_owned(),
        duration_ms: seconds * 1000,
        cues: cues(0, seconds * 1000, (seconds - 3) * 1000),
        ..Default::default()
    }
}

fn with_status(entry: PlaylistEntry, status: EntryStatus) -> PlaylistEntry {
    PlaylistEntry { status, ..entry }
}

fn run(list: &mut [PlaylistEntry], remaining: Option<TimeSpan>) -> BacktimingResult {
    compute(list, now(), remaining, &BacktimingOptions::default())
}

fn of(result: &BacktimingResult, kind: ConflictKind) -> Vec<&BacktimingConflict> {
    result.conflicts.iter().filter(|c| c.kind == kind).collect()
}

fn scheduled(list: &[PlaylistEntry]) -> Vec<Option<DateTime>> {
    list.iter().map(|e| e.scheduled_at_utc).collect()
}

fn order(list: &[PlaylistEntry]) -> Vec<i64> {
    list.iter().map(|e| e.id).collect()
}

#[test]
fn floating_entries_chain_from_now_using_segue_points() {
    let mut list = [entry(1, 180), entry(2, 200), entry(3, 60)];
    let r = run(&mut list, None);
    assert_eq!(scheduled(&list), [Some(now()), Some(after(177)), Some(after(177 + 197))]);
    assert_eq!(r.end_of_playlist_utc, Some(after(177 + 197 + 57)));
    assert!(r.conflicts.is_empty());
}

#[test]
fn chain_starts_after_the_remaining_time_of_the_playing_entry_and_reports_offset() {
    let playing = PlaylistEntry {
        scheduled_at_utc: Some(after(-100)),
        started_at_utc: Some(after(-88)), // demarre 12 s en retard
        ..with_status(entry(1, 180), EntryStatus::Playing)
    };
    let mut list = [playing, entry(2, 200)];
    let r = run(&mut list, Some(secs(89.0)));
    assert_eq!(list[1].scheduled_at_utc, Some(after(89)));
    assert_eq!(r.offset_from_schedule, secs(12.0));
}

#[test]
fn hard_time_in_the_future_pins_the_entry_and_reports_the_gap_without_pulling_items_from_after_it() {
    let mut list = [
        entry(1, 60),
        at(entry(2, 30), EntryTiming::Hard, after(200)),
        entry(3, 60),
        entry(4, 400),
    ];
    let r = run(&mut list, None);
    // Trou de 143 s avant l'heure fixe : il reste un trou (comble a l'antenne par un bouche-trou), l'element 3 qui la suit n'est plus avance devant elle (complement ADR-0011 du
    // 2026-09-27 : rien de ce qui suit une heure fixe ne passe avant elle).
    assert_eq!(order(&list), [1, 2, 3, 4]);
    assert_eq!(scheduled(&list)[..3], [Some(now()), Some(after(200)), Some(after(227))]);
    assert_eq!(r.conflicts.len(), 1);
    assert_eq!((r.conflicts[0].kind, r.conflicts[0].entry_id), (ConflictKind::Gap, 2));
    assert_eq!(r.conflicts[0].amount, secs(200.0 - 57.0));
}

#[test]
fn small_overrun_on_a_hard_time_is_reported_as_truncation_of_the_previous_entry() {
    // L'element 1 (177 s d'antenne) deborde de 7 s : moins de 50 %, on coupe.
    let mut list = [entry(1, 180), at(entry(2, 30), EntryTiming::Hard, after(170))];
    let r = run(&mut list, None);
    assert_eq!(scheduled(&list), [Some(now()), Some(after(170))]);
    let cut = of(&r, ConflictKind::Truncation);
    assert_eq!(cut.len(), 1);
    assert_eq!((cut[0].entry_id, cut[0].amount), (1, secs(7.0)));
}

#[test]
fn entries_that_cannot_start_before_a_hard_time_are_announced_never_moved() {
    // 1 (97 s) part avant l'heure fixe et deborde de 0 s ; 2 (177 s) demarrerait a +97 s et 5 (inseree a la main) a +274 s : 2 est coupe apres 3 s ; 5 ne demarrera pas avant l'heure
    // fixe, elle passera juste apres. Rien ne bouge dans la liste.
    let manual = PlaylistEntry {
        origin: EntryOrigin::Manual,
        ..entry(5, 60)
    };
    let hard = at(entry(3, 30), EntryTiming::Hard, after(100));
    let mut list = [entry(1, 100), entry(2, 180), manual, entry(6, 60), hard, entry(4, 60)];
    let options = BacktimingOptions {
        time_zone: TimeZone::Etc__GMTMinus2, // UTC+2
        ..Default::default()
    };
    let r = compute(&mut list, now(), None, &options);
    assert_eq!(order(&list), [1, 2, 5, 6, 3, 4]);
    assert_eq!(list[4].scheduled_at_utc, Some(after(100)));
    assert_eq!(list[5].scheduled_at_utc, Some(after(127)));
    let cut = of(&r, ConflictKind::Truncation);
    assert_eq!(cut.len(), 1);
    assert_eq!((cut[0].entry_id, cut[0].amount), (2, secs(97.0 + 177.0 - 100.0)));
    let overflow = of(&r, ConflictKind::Overflow);
    assert_eq!(overflow.iter().map(|c| c.entry_id).collect::<Vec<_>>(), [5, 6]);
    assert!(overflow[0].message.contains("inséré à la main"));
    assert!(overflow[0].message.contains("12:01:40"), "heure locale de la station (UTC+2)");
    assert!(overflow[1].message.contains("sauté"));
    assert!(of(&r, ConflictKind::Gap).is_empty());
}

#[test]
fn soft_time_waits_for_the_previous_entry_and_never_starts_early() {
    let soft = || at(entry(2, 30), EntryTiming::Soft, after(300));
    let mut late = [entry(1, 400), soft()];
    run(&mut late, None);
    assert_eq!(
        late[1].scheduled_at_utc,
        Some(after(397)),
        "l'heure souple attend la fin de l'element en cours"
    );

    let mut early = [entry(1, 60), soft()];
    let r = run(&mut early, None);
    assert_eq!(early[1].scheduled_at_utc, Some(after(300)), "jamais avant l'heure");
    assert_eq!(of(&r, ConflictKind::Gap).len(), 1);
}

#[test]
fn done_entries_are_ignored_and_never_moved() {
    let playing = PlaylistEntry {
        scheduled_at_utc: Some(after(-50)),
        started_at_utc: Some(after(-50)),
        ..with_status(entry(2, 100), EntryStatus::Playing)
    };
    let hard = at(entry(3, 30), EntryTiming::Hard, after(10));
    let mut list = [with_status(entry(1, 100), EntryStatus::Played), playing, hard];
    let r = run(&mut list, Some(secs(47.0)));
    assert_eq!(order(&list), [1, 2, 3]);
    assert_eq!(list[0].scheduled_at_utc, None);
    let cut = of(&r, ConflictKind::Truncation);
    assert_eq!(cut.iter().map(|c| c.entry_id).collect::<Vec<_>>(), [2]);
}

#[test]
fn playlist_edits_keep_pending_order_rules() {
    let pl = Playlist::new();
    let [a, b, c] = [(); 3].map(|()| pl.append(entry(0, 10)).id());
    assert!(a < b);
    assert!(pl.make_next(c));
    assert_eq!(ids(&pl), [c, a, b]);
    pl.with(|list| list[0].set_status(EntryStatus::Playing));
    assert!(pl.move_to(b, 0));
    assert_eq!(ids(&pl), [c, b, a]);
    assert!(!pl.remove(c), "l'element en cours ne se retire pas");
    assert!(pl.remove(a));
    assert!(pl.version() > 3);
}

#[test]
fn move_is_bounded_to_the_pending_zone_and_lands_at_the_requested_index() {
    let pl = Playlist::new();
    let played = pl.append(with_status(entry(0, 10), EntryStatus::Played)).id();
    let on_air = pl.append(with_status(entry(0, 10), EntryStatus::Playing)).id();
    let [a, b, c, d] = [(); 4].map(|()| pl.append(entry(0, 10)).id());
    assert!(!pl.move_to(played, 4), "une ligne passee ne bouge plus");
    assert!(!pl.move_to(on_air, 4), "la ligne a l'antenne ne bouge pas");
    assert!(pl.move_to(d, 0), "borne au premier en attente");
    assert_eq!(ids(&pl), [played, on_air, d, a, b, c]);
    assert!(pl.move_to(d, 4), "vers le bas : l'index final est celui demande");
    assert_eq!(ids(&pl), [played, on_air, a, b, d, c]);
    assert!(pl.move_to(a, 99), "au-dela de la fin : derniere position");
    assert_eq!(ids(&pl), [played, on_air, b, d, c, a]);
    assert!(!pl.move_to(12345, 2), "inconnu");
}
