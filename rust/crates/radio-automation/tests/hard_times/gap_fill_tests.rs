//! Bouche-trou en plusieurs titres (complement ADR-0011 du 2026-09-29) sur le moteur reel : une suite rendue par la source est enchainee dans l'ordre avant l'heure fixe et seul le dernier
//! titre est coupe par le top ; une suite qui ne couvre pas le trou est completee par une nouvelle demande quand le premier titre se termine ; le journal dit la source et le nombre de
//! titres.

use std::sync::{Arc, Mutex};

use radio_automation::EntryEventKind::Cut;
use radio_automation::*;

use crate::common::{ShiftedClock, ids, item, ms, secs, wait_until};
use crate::{Fixture, ON_THE_HOUR, assert_near, fast, fill_with, from_hour, hour};

#[test]
fn a_long_gap_is_filled_by_several_titles_in_order_and_only_the_last_one_is_cut_on_the_hour() {
    let f = Fixture::new();
    let clock = ShiftedClock::new(from_hour(-6.0));
    let last = f.append("fin de l'heure", 0.6);
    let top = f.top("TOP HORAIRE", 0.5);
    let after = f.append("heure suivante", 1.0);
    let engine = f.auto(&clock, fast(3));
    let asked = Arc::new(Mutex::new(Vec::new()));
    let into = asked.clone();
    fill_with(&engine, move |ask| {
        into.lock().unwrap().push(*ask);
        GapFill {
            entries: vec![item("titre 1", 2.0), item("titre 2", 2.0), item("titre 3", 3.0)],
            source: Some("musique de l'heure : Nouveautés".to_owned()),
        }
    });
    engine.start().unwrap();
    engine.play_next();
    wait_until(|| engine.start_of(top).is_some(), 8.0, "le top part");
    let why = "le top part a l'heure, bouche-trou ou pas";
    assert_near(engine.start_of(top), hour(), ON_THE_HOUR, why);

    let fillers = f.fillers();
    assert_eq!(
        fillers.iter().map(|e| e.title.as_str()).collect::<Vec<_>>(),
        ["titre 1", "titre 2", "titre 3"]
    );
    let order = ids(&f.playlist);
    let place = order.iter().position(|id| *id == top).unwrap();
    assert_eq!(
        order[place - 1],
        fillers[2].id,
        "la suite est inseree juste avant l'heure fixe, dans son ordre"
    );
    let starts: Vec<_> = [last, fillers[0].id, fillers[1].id, fillers[2].id]
        .iter()
        .map(|id| engine.start_of(*id).expect("un depart"))
        .collect();
    assert!(starts.is_sorted_by(|a, b| a < b), "{starts:?}");
    assert!(starts[3] < hour());
    let why = "le dernier titre est coupe en fondu par le top";
    wait_until(|| engine.has(Cut, fillers[2].id), 2.0, why);
    assert!(
        !engine.has(Cut, fillers[0].id) && !engine.has(Cut, fillers[1].id),
        "les premiers passent en entier"
    );
    let asked = asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 1, "la suite couvre le trou : une seule demande");
    assert_close!(asked[0].gap.total_milliseconds(), 6000.0 - 450.0, 250.0, "");
    assert_eq!(asked[0].hard_time_utc, hour());
    assert_near(Some(asked[0].gap_start_utc), from_hour(-5.55), ms(250), "");
    let told = "Bouche-trou (musique de l'heure : Nouveautés, 3 titres) avant l'heure fixe 21:00 : trou de 0:05 (« titre 1 », « titre 2 », « titre 3 »)";
    assert!(engine.incidents().iter().any(|i| i.message.starts_with(told)));
    wait_until(|| engine.start_of(after).is_some(), 3.0, "la suite apres le top");
}

#[test]
fn a_fill_that_does_not_cover_the_gap_is_completed_by_a_new_request_when_its_title_ends() {
    let f = Fixture::new();
    let clock = ShiftedClock::new(from_hour(-6.0));
    f.append("fin de l'heure", 0.6);
    let top = f.top("TOP HORAIRE", 0.5);
    let options = AutomationOptions {
        hard_preload: secs(1.5),
        gap_fill_min: secs(1.0),
        ..fast(3)
    };
    let engine = f.auto(&clock, options);
    let asked = Arc::new(Mutex::new(Vec::new()));
    let (into, now) = (asked.clone(), clock.clone());
    fill_with(&engine, move |ask| {
        let mut asked = into.lock().unwrap();
        asked.push((*ask, now.utc_now()));
        // Premiere demande : la source n'a qu'un titre court (rotation epuisee) ; la suivante couvre le reste.
        let (entry, source) = match asked.len() {
            1 => (item("titre court", 2.5), "catégorie A"),
            _ => (item("complément", 5.0), "catégorie B"),
        };
        GapFill {
            entries: vec![entry],
            source: Some(source.to_owned()),
        }
    });
    engine.start().unwrap();
    engine.play_next();
    wait_until(|| engine.start_of(top).is_some(), 8.0, "le top part");
    assert_near(engine.start_of(top), hour(), ON_THE_HOUR, "");

    let fillers = f.fillers();
    assert_eq!(
        fillers.iter().map(|e| e.title.as_str()).collect::<Vec<_>>(),
        ["titre court", "complément"]
    );
    let first = engine.start_of(fillers[0].id).unwrap();
    let why = "le complement enchaine au segue du premier";
    assert_near(engine.start_of(fillers[1].id), first.plus(secs(2.35)), ms(100), why);
    wait_until(|| engine.has(Cut, fillers[1].id), 2.0, "le complement est coupe par le top");
    let asked = asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 2);
    assert!(
        asked[1].1 > first,
        "la seconde demande vient pendant le premier titre, a l'approche de sa fin"
    );
    assert_close!(asked[1].0.gap.total_milliseconds(), 5550.0 - 2350.0, 300.0, "le reste du trou");
    let told = engine.incidents().iter().filter(|i| i.message.starts_with("Bouche-trou (")).count();
    assert_eq!(told, 2);
}
