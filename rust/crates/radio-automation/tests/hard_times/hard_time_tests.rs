//! Heures fixes (complement ADR-0011 du 2026-09-27) sur le moteur reel : depart a l'heure exacte, prechargement avec liberation d'un player, rien de ce qui suit le top avant lui,
//! bouche-trou coupe a l'heure, restes de l'heure precedente sautes (insertions a la main conservees), heures souples jamais en avance, ASSIST inchange, et trois heures de suite simulees.

use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex};

use radio_automation::EntryEventKind::{Cut, Skipped, Started};
use radio_automation::*;
use radio_contracts::{DateTime, TimeZone};

use crate::common::{ShiftedClock, at, ids, item, ms, secs, sleep_ms, wait_until};
use crate::{Fixture, ON_THE_HOUR, assert_near, fast, fill_with, filled, from_hour, hard, hour};

fn of(origin: EntryOrigin, entry: PlaylistEntry) -> PlaylistEntry {
    PlaylistEntry { origin, ..entry }
}

fn holds(engine: &AutomationEngine, id: i64) -> bool {
    engine.snapshot().slot_entries.unwrap().contains(&Some(id))
}

#[test]
fn top_is_preloaded_and_starts_within_20_ms_of_the_hour() {
    let f = Fixture::new();
    let clock = ShiftedClock::new(from_hour(-1.5));
    let song = f.append("titre qui deborde", 4.0);
    let top = f.top("TOP HORAIRE", 0.5);
    let engine = f.auto(&clock, fast(3));
    engine.start().unwrap();
    engine.play_next();
    wait_until(|| clock.utc_now() >= from_hour(-0.3), 3.0, "300 ms avant l'heure");
    assert!(holds(&engine, top), "le top est deja dans un player avant l'heure");
    wait_until(|| engine.start_of(top).is_some(), 3.0, "le top part");
    assert_near(engine.start_of(top), hour(), ON_THE_HOUR, "");
    wait_until(|| engine.has(Cut, song), 2.0, "le titre en cours est coupe en fondu");
}

#[test]
fn a_preloaded_player_is_released_for_the_top_and_its_entry_waits_again_without_being_lost() {
    let f = Fixture::new();
    let clock = ShiftedClock::new(from_hour(-2.5));
    f.append("long", 5.0);
    let next = f.append("suivant precharge", 1.0);
    let top = f.top("TOP HORAIRE", 0.5);
    let after = f.append("apres le top", 1.0);
    let options = AutomationOptions {
        hard_preload: secs(1.0),
        ..fast(2)
    };
    let engine = f.auto(&clock, options);
    engine.start().unwrap();
    engine.play_next();
    wait_until(|| holds(&engine, next), 2.0, "le suivant est precharge dans l'autre player");
    wait_until(|| holds(&engine, top), 3.0, "le top prend ce player 1 s avant l'heure");
    assert!(clock.utc_now() < hour());
    assert!(clock.utc_now() >= from_hour(-1.05), "pas avant l'avance de prechargement");
    assert_eq!(f.status(next), EntryStatus::Queued, "l'element libere redevient en attente");
    wait_until(|| engine.start_of(top).is_some(), 3.0, "le top part");
    assert_near(engine.start_of(top), hour(), ON_THE_HOUR, "");
    let next = f.get(next);
    assert_eq!(next.status, EntryStatus::Skipped, "reste de l'heure precedente");
    assert_eq!(
        next.note.as_deref(),
        Some("sauté : heure fixe 21:00"),
        "rien n'est perdu : la ligne reste visible avec sa note"
    );
    assert!(engine.incidents().iter().all(|i| !i.message.contains("dépassée")));
    wait_until(|| engine.start_of(after).is_some(), 3.0, "la suite apres le top");
}

#[test]
fn a_top_inserted_at_the_last_moment_starts_even_when_every_player_is_busy() {
    let f = Fixture::new();
    let clock = ShiftedClock::new(from_hour(-1.2));
    f.append("long", 5.0);
    let rest = f.append("reste 1", 1.0);
    let engine = f.auto(&clock, fast(2));
    engine.start().unwrap();
    engine.play_next();
    wait_until(|| holds(&engine, rest), 2.0, "les deux players sont occupes");
    wait_until(|| clock.utc_now() >= from_hour(-0.06), 2.0, "juste avant l'heure");
    let top = f.top("TOP inséré au dernier moment", 0.5);
    let gone = || engine.start_of(top).is_some() || f.status(top) == EntryStatus::Skipped;
    wait_until(gone, 3.0, "le top part");
    assert_ne!(
        f.status(top),
        EntryStatus::Skipped,
        "« pas de player » ne mene plus jamais a « heure fixe dépassée »"
    );
    let why = "ouverture du fichier comprise, faute de prechargement";
    assert_near(engine.start_of(top), hour(), ms(150), why);
    assert_eq!(f.status(rest), EntryStatus::Skipped);
}

#[test]
fn remains_before_the_top_are_skipped_with_a_note_and_manual_inserts_play_right_after_it() {
    let f = Fixture::new();
    let clock = ShiftedClock::new(from_hour(-1.5));
    f.append("titre en cours", 4.0);
    let add = |origin, title| f.playlist.append(of(origin, item(title, 1.0))).id();
    let r1 = add(EntryOrigin::Log, "reste log 1");
    let manual = add(EntryOrigin::Manual, "inséré par l'animateur");
    let filler = add(EntryOrigin::Filler, "bouche-trou");
    let r2 = add(EntryOrigin::Other, "reste secours");
    let top = f.top("TOP HORAIRE", 0.5);
    let a1 = f.append("heure suivante 1", 1.0);
    let options = AutomationOptions {
        time_zone: TimeZone::Etc__GMTMinus2, // UTC+2
        ..fast(3)
    };
    let engine = f.auto(&clock, options);
    engine.start().unwrap();
    engine.play_next();
    wait_until(|| engine.start_of(top).is_some(), 4.0, "le top part");
    assert_near(engine.start_of(top), hour(), ON_THE_HOUR, "");
    wait_until(|| f.status(r2) == EntryStatus::Skipped, 1.0, "restes traites");
    for r in [r1, r2] {
        let line = f.get(r);
        assert_eq!(line.status, EntryStatus::Skipped);
        assert_eq!(
            line.note.as_deref(),
            Some("sauté : heure fixe 23:00"),
            "heure locale de la station (UTC+2)"
        );
        assert!(engine.has(Skipped, r), "visible dans l'historique");
    }
    let order = ids(&f.playlist);
    assert!(!order.contains(&filler), "un bouche-trou qui n'a pas servi est retire");
    let place = order.iter().position(|id| *id == top).unwrap();
    assert_eq!(
        order[place + 1..place + 3],
        [manual, a1],
        "l'insertion a la main passe juste apres le top"
    );
    let told = |i: &AutomationIncident| i.message.starts_with("Heure fixe 23:00 : 2 élément(s)");
    assert!(engine.incidents().iter().any(told));
    wait_until(|| engine.start_of(manual).is_some(), 3.0, "l'insertion a la main joue apres le top");
    assert!(engine.start_of(manual) > engine.start_of(top));
}

#[test]
fn a_gap_before_the_top_is_filled_by_a_filler_that_the_top_cuts_on_the_hour() {
    let f = Fixture::new();
    let clock = ShiftedClock::new(from_hour(-2.8));
    let last = f.append("fin de l'heure", 0.6);
    let top = f.top("TOP HORAIRE", 0.5);
    let a1 = f.append("heure suivante", 1.0);
    let options = AutomationOptions {
        gap_fill_min: secs(1.0),
        ..fast(3)
    };
    let engine = f.auto(&clock, options);
    let asked = Arc::new(Mutex::new(Vec::new()));
    let into = asked.clone();
    fill_with(&engine, move |ask| {
        into.lock().unwrap().push(ask.gap);
        filled(item("bouche-trou de secours", 5.0))
    });
    engine.start().unwrap();
    engine.play_next();
    wait_until(|| engine.start_of(top).is_some(), 5.0, "le top part");
    assert_near(engine.start_of(top), hour(), ON_THE_HOUR, "");
    let [filler] = &f.fillers()[..] else {
        panic!("un seul bouche-trou")
    };
    assert_eq!(filler.note.as_deref(), Some("bouche-trou avant l'heure fixe 21:00"));
    let start = engine.start_of(filler.id).expect("le trou est comble");
    assert!(start > engine.start_of(last).unwrap() && start < hour());
    wait_until(|| engine.has(Cut, filler.id), 2.0, "le bouche-trou est coupe en fondu par le top");
    let asked = asked.lock().unwrap().clone();
    assert_eq!(
        asked.len(),
        1,
        "un bouche-trou de 5 s couvre le trou : une seule demande, meme pendant l'enchainement"
    );
    let gap = asked[0].total_milliseconds();
    assert_close!(gap, 2800.0 - 450.0, 250.0, "duree du trou prevu");
    wait_until(|| engine.start_of(a1).is_some(), 3.0, "la suite apres le top");
}

#[test]
fn a_short_gap_waits_in_silence_and_asks_for_no_filler() {
    let f = Fixture::new();
    let clock = ShiftedClock::new(from_hour(-2.2));
    f.append("fin de l'heure", 0.6);
    let top = f.top("TOP HORAIRE", 0.5);
    let engine = f.auto(&clock, fast(3)); // trou d'environ 1,75 s : sous le minimum de 3 s
    let calls = Arc::new(AtomicI32::new(0));
    let count = calls.clone();
    fill_with(&engine, move |_| {
        count.fetch_add(1, Ordering::SeqCst);
        filled(item("bouche-trou", 5.0))
    });
    engine.start().unwrap();
    engine.play_next();
    wait_until(|| engine.start_of(top).is_some(), 4.0, "le top part");
    assert_near(engine.start_of(top), hour(), ON_THE_HOUR, "");
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(f.fillers().is_empty());
}

#[test]
fn play_next_in_auto_cuts_the_current_title_but_never_starts_the_top_early() {
    let f = Fixture::new();
    let clock = ShiftedClock::new(from_hour(-2.0));
    let a = f.append("titre en cours", 5.0);
    let top = f.top("TOP HORAIRE", 0.5);
    let engine = f.auto(&clock, fast(3));
    engine.start().unwrap();
    engine.play_next();
    wait_until(|| engine.current_id() == Some(a), 2.0, "a l'antenne");
    engine.play_next(); // l'animateur (ou la securite d'antenne) passe au suivant : c'est le top, pas encore du
    wait_until(|| engine.has(Cut, a), 2.0, "le titre en cours est coupe");
    assert!(clock.utc_now() < hour());
    assert!(matches!(f.status(top), EntryStatus::Queued | EntryStatus::Loaded));
    wait_until(|| engine.start_of(top).is_some(), 3.0, "le top part a son heure");
    assert_near(engine.start_of(top), hour(), ON_THE_HOUR, "");
}

#[test]
fn a_fixed_time_command_runs_on_time_without_moving_the_air_and_is_not_a_barrier() {
    let f = Fixture::new();
    let clock = ShiftedClock::new(from_hour(-1.0));
    let a = f.append("titre en cours", 2.5);
    let command = PlaylistEntry::command_entry("Log level=Info message=ecran", Some("Écran à 21:00"));
    let cmd = f.playlist.append(at(command, EntryTiming::Hard, hour())).id();
    let b = f.append("suite", 1.0);
    let engine = f.auto(&clock, fast(3));
    let ran = Arc::new(Mutex::new(Vec::new()));
    let (into, now) = (ran.clone(), clock.clone());
    engine.set_command_runner(Some(Arc::new(move |_| {
        into.lock().unwrap().push(now.utc_now());
        Ok(())
    })));
    engine.start().unwrap();
    engine.play_next();
    let why = "ce qui suit la commande est precharge : elle n'est pas une barriere";
    wait_until(|| holds(&engine, b), 2.0, why);
    wait_until(|| !ran.lock().unwrap().is_empty(), 3.0, "la commande s'execute a son heure");
    let times = ran.lock().unwrap().clone();
    assert_eq!(times.len(), 1);
    assert_near(times.first().copied(), hour(), ms(100), "");
    assert_eq!(
        f.status(cmd),
        EntryStatus::Played,
        "une commande (0 ms) n'est jamais « heure fixe dépassée » pour un tick de retard"
    );
    assert_eq!(engine.current_id(), Some(a), "l'antenne ne bouge pas");
    wait_until(|| engine.start_of(b).is_some(), 3.0, "la suite enchaine au segue");
    assert!(engine.incidents().iter().all(|i| !i.message.contains("dépassée")));
}

#[test]
fn assist_play_next_still_starts_a_waiting_top_immediately() {
    let f = Fixture::new();
    let clock = ShiftedClock::new(from_hour(-30.0));
    let top = f.top("TOP HORAIRE", 0.5);
    let engine = f.engine_on(clock.clone(), PlayoutMode::Assist, fast(3));
    engine.start().unwrap();
    let pressed = clock.utc_now();
    engine.play_next();
    wait_until(|| engine.start_of(top).is_some(), 2.0, "en ASSIST, PLAY NEXT prime");
    assert_near(engine.start_of(top), pressed, ms(300), "");
}

#[test]
fn mid_hour_soft_time_never_starts_before_its_time_on_play_next_or_resume() {
    let f = Fixture::new();
    let soft_at = from_hour(1200.0);
    let clock = ShiftedClock::new(soft_at.plus(secs(-1.5)));
    let a = f.append("titre", 5.0);
    let soft = |title, time| f.playlist.append(at(item(title, 0.5), EntryTiming::Soft, time)).id();
    let first = soft("repere souple", soft_at);
    let engine = f.auto(&clock, fast(3));
    engine.start().unwrap();
    engine.play_next();
    wait_until(|| engine.current_id() == Some(a), 2.0, "a l'antenne");
    engine.play_next(); // en AUTO : l'element coupe, le repere souple attend son heure
    sleep_ms(300);
    assert!(matches!(f.status(first), EntryStatus::Queued | EntryStatus::Loaded));
    wait_until(|| engine.start_of(first).is_some(), 3.0, "le repere souple part a son heure");
    assert!(engine.start_of(first).unwrap() >= soft_at.plus(ms(-1)));
    assert_near(engine.start_of(first), soft_at, ms(100), "");

    // Reprise a l'heure courante devant un repere souple a venir : il attend aussi.
    let second_at = clock.utc_now().plus(secs(1.2));
    let second = soft("repere souple 2", second_at);
    engine.resume_at_current_time(Some(ms(100)), false);
    wait_until(|| engine.start_of(second).is_some(), 3.0, "le second repere part a son heure");
    assert!(engine.start_of(second).unwrap() >= second_at.plus(ms(-1)));
}

/// Trois heures de suite, compressees : chaque heure dure 2,5 s de temps reel (l'horloge saute le reste). Heure 0 qui deborde, heure 1 trop longue, heure 2 trop courte (bouche-trou),
/// heure 3 trop longue. Chaque heure est inseree comme le chargeur le fait (`insert_hour`, pendant l'heure precedente). Trois tops a HH:00:00 a 20 ms pres, aucune ligne d'une heure
/// avant son top.
#[test]
fn three_hours_in_a_row_start_their_tops_on_the_hour_and_never_play_a_line_before_its_top() {
    let f = Fixture::new();
    let hours = [18, 19, 20].map(|h| DateTime::utc(2026, 9, 25, h, 0, 0));
    let clock = ShiftedClock::new(hours[0].plus(secs(-1.2)));
    let shapes = [(4, 1.2), (1, 0.8), (4, 1.2)]; // heure 1 trop longue, heure 2 trop courte, heure 3 trop longue
    let insert = |k: usize| -> Vec<i64> {
        let hh = hours[k].hour();
        let (items, seconds) = shapes[k];
        let top = hard(&format!("TOP {hh}"), 0.4, hours[k]);
        let rest = (1..=items).map(|i| item(&format!("{hh} titre {i}"), seconds));
        let added = f.playlist.insert_hour(hours[k], std::iter::once(top).chain(rest));
        added.iter().map(EntryRef::id).collect()
    };

    let previous = f.playlist.append(of(EntryOrigin::Log, item("17 fin d'heure", 2.5))).id(); // deborde de 1,15 s sur 18:00
    let mut loaded = vec![insert(0)];
    let options = AutomationOptions {
        gap_fill_min: secs(0.8),
        ..fast(3)
    };
    let engine = f.auto(&clock, options);
    fill_with(&engine, |_| filled(item("bouche-trou", 3.0)));
    engine.start().unwrap();
    engine.play_next();
    for k in 0..3 {
        let top = loaded[k][0];
        wait_until(|| engine.start_of(top).is_some(), 5.0, &format!("top de {}", hours[k]));
        if k + 1 < 3 {
            loaded.push(insert(k + 1));
            wait_until(|| clock.utc_now() >= hours[k].plus(ms(300)), 2.0, "debut d'heure joue");
            clock.jump(secs(3600.0 - 2.5)); // le prochain top est 2,2 s plus loin
        }
    }
    wait_until(|| engine.start_of(loaded[2][1]).is_some(), 3.0, "l'heure 3 enchaine apres son top");

    let events = engine.events();
    for k in 0..3 {
        let top = engine.start_of(loaded[k][0]).unwrap();
        assert_near(Some(top), hours[k], ON_THE_HOUR, &format!("top de {}", hours[k]));
        let of_hour = events
            .iter()
            .filter(|e| e.kind == Started && e.entry.log_hour_utc == Some(hours[k]));
        let early: Vec<_> = of_hour
            .filter(|e| e.entry.started_at_utc < Some(top))
            .map(|e| &e.entry.title)
            .collect();
        assert!(early.is_empty(), "aucune ligne de {} avant son top : {early:?}", hours[k]);
    }
    assert_eq!(
        f.status(previous),
        EntryStatus::Played,
        "la fin de l'heure 17 est jouee puis coupee par le top de 18:00"
    );
    assert!(engine.has(Cut, previous));
    let left = |e: &PlaylistEntry| e.log_hour_utc == Some(hours[0]) && e.status == EntryStatus::Skipped;
    let left: Vec<_> = f.playlist.snapshot().into_iter().filter(left).collect();
    assert!(!left.is_empty(), "l'heure 18 trop longue : ses restes sont sautes a 19:00");
    assert!(left.iter().all(|e| e.note.as_deref() == Some("sauté : heure fixe 19:00")));
    let cut_filler = |e: &EntryEvent| e.kind == Cut && e.entry.origin == EntryOrigin::Filler;
    assert!(events.iter().any(cut_filler), "l'heure 19 trop courte : bouche-trou coupe a 20:00");
    assert!(engine.incidents().iter().all(|i| !i.message.contains("dépassée")));
}
