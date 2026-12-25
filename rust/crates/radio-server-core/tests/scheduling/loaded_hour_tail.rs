//! « Régénérer la suite » sans base (complement ADR-0011 du 2026-11-08) : reprise du generateur au milieu d'une heure, lecture de la playlist (ce qui est garde, ce
//! qui est remplace), remplacement dans la playlist (rangs, ecrans, antenne qui a bouge).

use std::collections::HashSet;

use chrono::TimeDelta;
use radio_automation::{EntryOrigin, EntryStatus, EntryTiming, PlaylistEntry};
use radio_contracts::{ConflictSeverity, DateTime, ItemKind, loaded_hour_regeneration as rules};
use radio_server_core::scheduling::catalog::Candidate;
use radio_server_core::scheduling::loaded_hour_tail::{LoadedHourTail, longest_increasing};
use radio_server_core::scheduling::log_generator::{HourPlan, HourRequest, LogGenerator, ResumePoint};
use radio_server_core::scheduling::separation_index::SeparationIndex;
use radio_server_data::{Clock, ClockSlot, LogEntryRow};

use super::data::{
    cand, clock, context, fill, fill_until, item_slot, kind, library, marker, rules as rotation, src, standard_clock, t0, with,
};
use super::loaded_hour::{ids, log_line, log_row, mins, secs, t1};

pub const JINGLE: i64 = 9000;

/// Trois cents titres et le jingle [`JINGLE`].
pub fn with_jingle() -> Vec<Candidate> {
    with(library(300, 40), |lib| {
        let jingle = with(cand(JINGLE, "", "Jingle station", 8), |c| {
            c.category_id = Some(3);
            kind(c, ItemKind::Jingle);
        });
        lib.push(jingle);
    })
}

fn resume(generator: &mut LogGenerator, clock: std::sync::Arc<Clock>, resume: ResumePoint<'_>) -> HourPlan {
    generator.generate_hour(HourRequest {
        hour_start_utc: t0(),
        clock: Some(clock),
        resume: Some(resume),
        ..Default::default()
    })
}

fn at(minute: i32) -> ResumePoint<'static> {
    ResumePoint {
        at_ms: minute * 60_000,
        ..Default::default()
    }
}

// ------------------------------------------------------------------ generateur : reprise

#[test]
fn the_generator_resumes_at_the_given_instant_and_still_lands_on_the_clock_markers() {
    let mut generator = LogGenerator::new(context(with_jingle(), rotation()));
    let plan = resume(&mut generator, standard_clock(JINGLE, &src(1)), at(10));

    assert_eq!(
        plan.entries[0].scheduled_at_utc,
        t0() + mins(10),
        "la suite part au point de reprise"
    );
    let top = |e: &_| matches!(e, (EntryTiming::Hard, Some(at)) if *at == t0());
    let times = plan.entries.iter().map(|e| (e.timing, e.fixed_time_utc));
    assert!(!times.clone().any(|e| top(&e)), "le top de l'heure est deja passe");
    let soft: Vec<_> = times.filter(|e| e.0 == EntryTiming::Soft).map(|e| e.1.unwrap()).collect();
    assert_eq!(soft, [t0() + mins(20), t0() + mins(40)]);
    // Le remplissage en cours vise toujours son repere : le jingle de :20 tombe dans la fenetre (pas de trou, au plus un leger debordement).
    let at20 = plan.entries.iter().find(|e| e.fixed_time_utc == Some(t0() + mins(20))).unwrap();
    let late = at20.scheduled_at_utc - t0() - mins(20);
    assert!((secs(0)..=secs(10)).contains(&late), "{late}");
    assert!(plan.entries.is_sorted_by_key(|e| e.scheduled_at_utc));
    // L'heure se mesure toujours depuis son debut : 60:00 a la fin de la suite.
    assert!((-30_000..=240_000).contains(&plan.delta_ms), "{}", plan.delta_ms);
    assert!(
        plan.conflicts.iter().all(|c| c.severity != ConflictSeverity::Error),
        "{:?}",
        plan.conflicts
    );
}

#[test]
fn lines_before_the_resume_point_leave_no_trace_in_the_rotation() {
    let mut generator = LogGenerator::new(context(with_jingle(), rotation()));
    let plan = resume(&mut generator, standard_clock(JINGLE, &src(1)), at(35));
    let mut expected = SeparationIndex::new();
    for e in &plan.entries {
        if let Some(c) = &e.candidate {
            expected.record(c, e.scheduled_at_utc);
        }
    }
    assert_eq!(
        generator.ctx.history.count(),
        expected.count(),
        "seules les lignes de la suite comptent dans les separations"
    );
}

#[test]
fn a_spot_not_aired_yet_is_never_left_in_the_past_it_opens_the_tail_without_its_time() {
    const SPOT: i64 = 8000;
    let generator = || {
        let mut lib = with_jingle();
        lib.push(with(cand(SPOT, "", "Spot Garage", 30), |c| {
            c.category_id = Some(4);
            kind(c, ItemKind::Ad);
        }));
        LogGenerator::new(context(lib, rotation()))
    };
    let spot = ClockSlot {
        timing: 1,
        offset_ms: 15 * 60_000,
        ..item_slot(3, SPOT, Some("Pub"))
    };
    let slots = vec![
        marker(0, 0, 1),
        item_slot(1, JINGLE, Some("Jingle")),
        fill_until(2, src(1), 15 * 60_000),
        spot,
        fill(4, src(1)),
    ];
    let clock = clock("PUB", slots);
    let must_keep = ResumePoint {
        must_keep: Some(Box::new(|e| e.kind == ItemKind::Ad)),
        ..at(20)
    };
    let plan = resume(&mut generator(), clock.clone(), must_keep);
    let first = &plan.entries[0];
    assert_eq!(first.media_item_id, Some(SPOT));
    assert_eq!(
        first.timing,
        EntryTiming::Normal,
        "son heure est passee : il part a son tour, sans couper"
    );
    assert_eq!(first.scheduled_at_utc, t0() + mins(20));
    assert_eq!(plan.entries.iter().filter(|e| e.media_item_id == Some(SPOT)).count(), 1);

    let without = resume(&mut generator(), clock, at(20));
    assert!(
        without.entries.iter().all(|e| e.media_item_id != Some(SPOT)),
        "sans consigne, une ligne d'avant la reprise est du passe"
    );
}

// ------------------------------------------------------------------ lecture de la playlist

fn now() -> DateTime {
    t0() + mins(12)
}

fn line(id: i64) -> PlaylistEntry {
    log_line(id, t0(), 180)
}

/// A l'antenne depuis une minute.
fn on_air(e: PlaylistEntry) -> PlaylistEntry {
    PlaylistEntry {
        status: EntryStatus::Playing,
        started_at_utc: Some(now() - secs(60)),
        ..e
    }
}

fn played(e: PlaylistEntry) -> PlaylistEntry {
    PlaylistEntry {
        status: EntryStatus::Played,
        ..e
    }
}

/// Ligne de trente secondes ajoutee a la main.
fn by_hand(id: i64) -> PlaylistEntry {
    PlaylistEntry {
        origin: EntryOrigin::Manual,
        log_hour_utc: None,
        ..log_line(id, t0(), 30)
    }
}

fn spot(id: i64, screen: &str) -> PlaylistEntry {
    PlaylistEntry {
        kind: ItemKind::Ad,
        screen: Some(screen.into()),
        ..log_line(id, t0(), 30)
    }
}

fn spot_row(position: i32, id: i64, screen: i32) -> LogEntryRow {
    LogEntryRow {
        screen_list_id: Some(screen),
        ..log_row(position, id, 30)
    }
}

/// Lignes de log d'identifiants donnes, a partir de la position `first`.
fn rows(first: i32, ids: &[i64]) -> Vec<LogEntryRow> {
    (first..).zip(ids).map(|(position, id)| log_row(position, *id, 180)).collect()
}

fn classify_at(list: &[PlaylistEntry], rows: &[LogEntryRow], now: DateTime, guard: TimeDelta) -> LoadedHourTail {
    LoadedHourTail::classify(list, t0(), rows, now, guard, 0, None)
}

fn classify(list: &[PlaylistEntry], rows: &[LogEntryRow]) -> LoadedHourTail {
    classify_at(list, rows, now(), secs(20))
}

fn kept(tail: &LoadedHourTail) -> Vec<(i64, &'static str)> {
    tail.kept.iter().map(|(e, why)| (e.id, *why)).collect()
}

#[test]
fn reading_the_playlist_keeps_what_aired_what_is_on_air_and_what_the_host_did_and_stops_the_rest_at_the_first_kept_line() {
    let list = [
        played(line(1)),
        on_air(line(2)),
        line(3),
        line(8),
        line(6), // deplacee
        line(4),
        by_hand(99),
        line(5),
        line(7),
        log_line(50, t1(), 180),
    ];
    let tail = classify(&list, &rows(0, &[1, 2, 3, 8, 4, 5, 6, 7]));

    assert_eq!(tail.done, 2);
    assert!(tail.hour_started);
    assert_eq!(ids(&tail.replaceable), [3, 8]);
    assert_eq!(
        tail.stop_entry.as_ref().unwrap().id,
        6,
        "la suite s'arrête à la ligne déplacée : elle et ce qui suit gardent leur place et leur heure"
    );
    assert_eq!(tail.until_utc, Some(now() + secs(120 + 360)));
    assert_eq!(tail.untouched, 4);
    let expected = [
        (6, rules::KEPT_MOVED),
        (4, rules::KEPT_AFTER_STOP),
        (5, rules::KEPT_AFTER_STOP),
        (7, rules::KEPT_AFTER_STOP),
    ];
    assert_eq!(kept(&tail), expected);
    assert_eq!(
        tail.resume_utc,
        now() + secs(120),
        "fin de l'element a l'antenne (parti il y a 60 s, 180 s d'antenne)"
    );
    assert_eq!(tail.previous_media_id, Some(2));
    let aired: HashSet<i64> = tail.aired.iter().map(|a| a.0).collect();
    assert!([1, 2, 6, 4, 99, 5, 7].iter().all(|id| aired.contains(id)), "{aired:?}");
    assert!([3, 8, 50].iter().all(|id| !aired.contains(id)), "{aired:?}");
}

#[test]
fn a_line_added_by_hand_right_after_the_rest_is_its_stop_and_another_hour_lets_it_go_to_the_end() {
    let rows = rows(1, &[2, 3, 4]);
    let tail = classify(&[on_air(line(2)), line(3), by_hand(99), line(4)], &rows);
    assert_eq!(ids(&tail.replaceable), [3]);
    assert_eq!(tail.stop_entry.as_ref().unwrap().id, 99);
    assert!(kept(&tail).contains(&(99, rules::KEPT_MANUAL)));

    let full = classify(&[on_air(line(2)), line(3), line(4), log_line(50, t1(), 180)], &rows);
    assert_eq!(ids(&full.replaceable), [3, 4]);
    assert!(full.stop_entry.is_none());
    assert_eq!(full.until_utc, None, "jusqu'à la fin de l'heure");
}

#[test]
fn lines_already_preloaded_and_fixed_times_close_by_are_never_replaced() {
    let hard_at = Some(now() + secs(150)); // a 30 s apres la fin de la ligne suivante
    let hard = PlaylistEntry {
        timing: EntryTiming::Hard,
        fixed_time_utc: hard_at,
        ..line(4)
    };
    let list = vec![on_air(line(2)), line(3), hard, line(5)];
    let mut rows = rows(1, &[2, 3, 4, 5]);
    rows[2].timing = EntryTiming::Hard.value();
    rows[2].fixed_time_utc = hard_at;

    let tail = classify(&list, &rows);
    assert_eq!(ids(&tail.replaceable), [3, 4, 5], "à 2:30 de son heure");
    let close = classify_at(&list, &rows, now() + secs(120), secs(20));
    let hard_line: Vec<_> = kept(&close).into_iter().filter(|k| *k == (4, rules::KEPT_IMMINENT)).collect();
    assert_eq!(hard_line.len(), 1, "à 30 s de son heure fixe");

    // Prechargee dans un player (l'automation precharge les suivantes plusieurs minutes a l'avance) : elle part telle quelle, la suite commence apres.
    let mut loaded = list.clone();
    loaded[1].status = EntryStatus::Loaded;
    let after = classify(&loaded, &rows);
    assert!(kept(&after).contains(&(3, rules::KEPT_PRELOADED)));
    assert_eq!(ids(&after.replaceable), [4, 5]);

    let mut preloaded = list;
    preloaded[2].status = EntryStatus::Loaded;
    assert!(
        !tail.splice(&mut preloaded, vec![line(101)], now()),
        "l'heure fixe vient d'être préchargée : son player ne se rend pas"
    );
}

/// « Extraits à venir » (ADR-0029) : tant que le moteur n'a pas commence le montage, la ligne et les titres qui la suivent se regenerent (le montage prendra les nouveaux
/// titres) ; une fois le montage lance (note « extraits : … »), la ligne et les titres qu'elle annonce passent tels quels.
#[test]
fn titles_announced_by_a_hook_montage_already_started_are_kept_with_the_hook() {
    let hooked = |id| {
        with(line(id), |e| {
            e.cues.hook_in_ms = Some(60_000);
            e.cues.hook_out_ms = Some(70_000);
        })
    };
    let hook = PlaylistEntry {
        kind: ItemKind::Hook,
        file_path: format!("{}2", PlaylistEntry::HOOK_SCHEME),
        ..log_line(3, t0(), 25)
    };
    let hook_row = LogEntryRow {
        kind: ItemKind::Hook,
        file_path: hook.file_path.clone(),
        media_item_id: None,
        ..log_row(2, 3, 25)
    };
    let list = vec![on_air(line(2)), hook, hooked(4), hooked(5), hooked(6)];
    let rows: Vec<LogEntryRow> = [rows(1, &[2]), vec![hook_row], rows(3, &[4, 5, 6])].concat();

    let before = classify(&list, &rows);
    assert_eq!(ids(&before.replaceable), [3, 4, 5, 6], "montage pas commencé");

    let mut mounting = list;
    mounting[1].note = Some("extraits : a · b".into());
    assert!(
        !before.splice(&mut mounting.clone(), vec![line(101)], now()),
        "le montage a commencé pendant le tirage"
    );
    let tail = classify(&mounting, &rows);
    let expected = [(3, rules::KEPT_PRELOADED), (4, rules::KEPT_ANNOUNCED), (5, rules::KEPT_ANNOUNCED)];
    assert_eq!(kept(&tail), expected);
    assert_eq!(ids(&tail.replaceable), [6], "la suite reprend après les deux titres annoncés");

    // Extraits a l'antenne (montage fini : chemin du rendu, note posee) : les titres annonces restent ; le premier deja joue compte dans le nombre.
    let rendered = PlaylistEntry {
        status: EntryStatus::Playing,
        started_at_utc: Some(now() - secs(5)),
        file_path: "/tmp/extraits.wav".into(),
        ..mounting[1].clone()
    };
    let air = [played(line(1)), rendered, hooked(4), hooked(5), hooked(6)];
    let air_rows = [vec![log_row(0, 1, 180), log_row(2, 3, 25)], rows[2..].to_vec()].concat();
    assert_eq!(ids(&classify(&air, &air_rows).replaceable), [6]);
    mounting[1].status = EntryStatus::Skipped;
    assert_eq!(
        ids(&classify(&mounting, &rows).replaceable),
        [4, 5, 6],
        "extraits sautés : rien n'a été annoncé"
    );
}

#[test]
fn the_moved_line_is_the_one_out_of_the_log_order_wherever_it_went() {
    let cases: [(&[i32], &[usize], &str); 4] = [
        (&[3, 4, 9, 5, 6, 7, 8], &[0, 1, 3, 4, 5, 6], "9 remonte"),
        (&[3, 5, 6, 7, 4, 8, 9], &[0, 1, 2, 3, 5, 6], "4 descend"),
        (&[8, 3, 4, 5], &[1, 2, 3], "« en suivant »"),
        (&[], &[], "vide"),
    ];
    for (values, expected, why) in cases {
        assert_eq!(longest_increasing(values), expected.iter().copied().collect(), "{why}");
    }
}

#[test]
fn a_screen_already_started_keeps_its_remaining_spots_a_whole_screen_to_come_is_copied_again() {
    let list = [
        on_air(spot(1, "Écran H15")),
        spot(2, "Écran H15"),
        line(3),
        spot(4, "Écran H45"),
        line(5),
    ];
    let rows = [
        spot_row(0, 1, 15),
        spot_row(1, 2, 15),
        log_row(2, 3, 180),
        spot_row(3, 4, 45),
        log_row(4, 5, 180),
    ];
    let tail = classify_at(&list, &rows, now() - mins(2), secs(1));
    assert_eq!(kept(&tail).iter().filter(|k| **k == (2, rules::KEPT_SCREEN_STARTED)).count(), 1);
    assert!(tail.integrable_screens.iter().eq(&[45]));
    assert_eq!(ids(&tail.replaceable), [3, 4, 5]);
    assert!(
        tail.obligations.is_empty(),
        "les lignes d'ecran suivent leur ecran, pas les spots isoles"
    );
    // Si la nouvelle horloge ne recopie plus l'ecran H45, rien n'est remplace (LogLoader : refus, l'ecran ne retrouve pas sa place).
}

#[test]
fn a_screen_cut_by_a_kept_spot_stays_whole_and_the_rest_stops_before_it() {
    let retouched = with(spot(5, "Écran H45"), |e| e.cues.cue_in_ms = 500); // spot retouche dans l'editeur de mix
    let list = [on_air(line(2)), line(3), spot(4, "Écran H45"), retouched, line(6)];
    let rows = [
        log_row(1, 2, 180),
        log_row(2, 3, 180),
        spot_row(3, 4, 45),
        spot_row(4, 5, 45),
        log_row(5, 6, 180),
    ];
    let tail = classify(&list, &rows);
    assert!(kept(&tail).contains(&(5, rules::KEPT_CUES)));
    assert!(kept(&tail).contains(&(4, rules::KEPT_SCREEN_SPLIT)));
    assert_eq!(ids(&tail.replaceable), [3]);
    assert_eq!(tail.stop_entry.as_ref().unwrap().id, 4);
}

// ------------------------------------------------------------------ remplacement dans la playlist

#[test]
fn splicing_replaces_the_rest_up_to_its_stop_and_everything_after_keeps_its_place() {
    let list = [on_air(line(2)), line(3), line(4), by_hand(99), line(5), log_line(50, t1(), 180)];
    let tail = classify(&list, &rows(1, &[2, 3, 4, 5]));

    let mut more = list.to_vec();
    assert!(tail.splice(&mut more, vec![line(101), line(102), line(103)], now()));
    assert_eq!(ids(&more), [2, 101, 102, 103, 99, 5, 50]);

    let mut fewer = list.to_vec();
    assert!(tail.splice(&mut fewer, vec![line(101)], now()));
    assert_eq!(ids(&fewer), [2, 101, 99, 5, 50]);
}

#[test]
fn nothing_is_spliced_when_the_air_moved_since_the_reading() {
    let list = vec![on_air(line(2)), line(3), line(4)];
    let tail = classify(&list, &rows(1, &[2, 3, 4]));
    type Change = fn(&mut Vec<PlaylistEntry>);
    let moved: [(&str, Change); 5] = [
        ("une ligne a remplacer est partie", |l| l[1].status = EntryStatus::Playing),
        ("la playlist a change depuis la lecture", |l| l.insert(2, by_hand(77))),
        ("une ligne gardée s'est posée juste après la suite", |l| l.push(by_hand(78))),
        ("la suite partirait 10 s plus tard que prévu", |l| {
            l[0].started_at_utc = Some(now() - secs(50));
        }),
        ("un autre élément est à l'antenne", |l| {
            l[0].status = EntryStatus::Played;
            l.insert(1, on_air(by_hand(79)));
        }),
    ];
    for (why, change) in moved {
        let mut other = list.clone();
        change(&mut other);
        let before = ids(&other);
        assert!(!tail.splice(&mut other, vec![line(101)], now()), "{why}");
        assert_eq!(ids(&other), before, "{why}");
    }

    let mut same = list;
    assert!(
        tail.splice(&mut same, vec![line(101)], now() + secs(5)),
        "rien n'a bougé : la suite part toujours à la fin de ce qui joue"
    );
    assert_eq!(ids(&same), [2, 101]);
}
