//! Les trois pannes du staging du 25/09 (heures fixes Hard en position 0, heure chargee a H:55 derriere les restes de l'heure en cours), rejouees sur le moteur reel. Elles echouaient toutes
//! les trois avant le complement ADR-0011 du 2026-09-27.

use radio_automation::EntryEventKind::Cut;
use radio_automation::*;

use crate::common::{ShiftedClock, ids, ms, sleep_ms, wait_until};
use crate::{Fixture, ON_THE_HOUR, assert_near, fast, from_hour, hour};

/// 20:54:37 « Musa Mawela - Durban » (367 s) deborde de l'heure, le player B tient deja l'element suivant : a 21:00:00 rien ne se passe, a 21:00:12 « heure fixe 19:00:00 depassee », le
/// top est saute. Cause : le top n'etait jamais precharge, et a l'heure aucun slot n'etait libre (A a l'antenne, B et C precharges) ; le moteur recommencait a chaque tick jusqu'a
/// depasser sa duree.
#[test]
fn top_plays_on_the_hour_when_the_current_title_overruns_and_the_other_players_are_preloaded() {
    let f = Fixture::new();
    let clock = ShiftedClock::new(from_hour(-2.5));
    let durban = f.append("Durban", 6.0); // deborde de l'heure de 3,5 s
    let rests = [1, 2, 3].map(|i| f.append(&format!("reste {i}"), 1.0));
    let top = f.top("TOP HORAIRE", 0.6);
    let after = f.append("apres le top", 1.0);
    let engine = f.auto(&clock, fast(3));
    engine.start().unwrap();
    engine.play_next();
    let gone = || !matches!(f.status(top), EntryStatus::Queued | EntryStatus::Loaded);
    wait_until(gone, 6.0, "le top doit partir (ou etre saute)");
    let late = |i: &AutomationIncident| i.message.contains("depass") || i.message.contains("dépass");
    assert!(
        !engine.incidents().iter().any(late),
        "le top ne doit jamais etre saute faute de player"
    );
    wait_until(|| engine.start_of(top).is_some(), 2.0, "evenement de depart du top");
    assert_near(engine.start_of(top), hour(), ON_THE_HOUR, "le top part a 21:00:00 pile");
    wait_until(|| engine.has(Cut, durban), 2.0, "le titre qui deborde est coupe en fondu");
    for rest in rests {
        assert_eq!(
            f.status(rest),
            EntryStatus::Skipped,
            "restes de l'heure precedente, sautes a l'heure fixe"
        );
    }
    wait_until(|| engine.start_of(after).is_some(), 3.0, "l'heure enchaine apres son top");
}

/// 19:58:52 a 19:59:24 : huit jingles de l'heure suivante (positions 2+, apres son top) joues avant le top, l'element de fin de l'heure (« Better Days ») jamais joue. Cause : l'auto
/// float du backtiming comblait le trou avant l'heure fixe avec les elements courts qui la suivaient, et deplacait apres elle l'element qui aurait deborde.
#[test]
fn lines_of_the_next_hour_never_play_before_its_top_when_the_hour_runs_dry() {
    let f = Fixture::new();
    let clock = ShiftedClock::new(from_hour(-2.6));
    let better_days = f.append("Better Days", 1.0); // fin de l'heure : 0,85 s d'antenne, puis un trou de 1,75 s avant le top
    let top = f.top("TOP HORAIRE", 0.6);
    let mut next_hour: Vec<i64> = (1..=4).map(|i| f.append(&format!("Sweeper {i}"), 0.4)).collect();
    next_hour.push(f.append("Une seule vie", 3.0));
    let engine = f.auto(&clock, fast(3));
    engine.start().unwrap();
    engine.play_next();
    wait_until(|| engine.start_of(top).is_some(), 6.0, "le top doit partir");
    let chained = || engine.start_of(next_hour[0]).is_some();
    wait_until(chained, 3.0, "l'heure suivante enchaine apres son top");
    let top_start = engine.start_of(top).unwrap();
    for id in &next_hour {
        let early = engine.start_of(*id).is_some_and(|s| s <= top_start);
        assert!(!early, "la ligne {id} est apres le top dans la playlist : jamais avant lui");
    }
    let expected = [&[better_days, top], &next_hour[..]].concat();
    assert_eq!(ids(&f.playlist), expected, "l'ordre de la playlist fait foi");
    let first = engine
        .start_of(better_days)
        .expect("la fin de l'heure est jouee, pas deplacee apres le top");
    assert!(first < top_start);
    assert_near(Some(top_start), hour(), ON_THE_HOUR, "");
}

/// 19:59:46 « SILENCE », 19:59:53 « Reprise d'antenne sur TopHoraireReseaux » : la reprise de secours de la securite d'antenne prenait l'heure fixe comme element « theoriquement a
/// l'antenne » et la lancait 7 s trop tot.
#[test]
fn rescue_resume_after_a_silence_never_starts_the_top_before_its_time() {
    let f = Fixture::new();
    let clock = ShiftedClock::new(from_hour(-3.0));
    let last = f.append("fin de l'heure", 0.5);
    let top = f.top("TopHoraireReseaux", 0.6);
    let next = f.append("Angèle - Une seule vie", 4.0); // plus long que le trou : rien a avancer devant le top
    let engine = f.auto(&clock, fast(3));
    engine.start().unwrap();
    engine.play_next();
    wait_until(|| f.status(last) == EntryStatus::Played, 3.0, "fin de l'heure jouee, puis silence");
    sleep_ms(300);
    engine.resume_at_current_time(Some(ms(500)), false); // palier de la securite d'antenne, environ 2 s avant l'heure
    wait_until(|| engine.start_of(top).is_some(), 5.0, "le top doit partir");
    let why = "la reprise de secours ne lance jamais une heure fixe en avance";
    assert_near(engine.start_of(top), hour(), ON_THE_HOUR, why);
    wait_until(|| engine.start_of(next).is_some(), 3.0, "la suite apres le top");
    assert!(engine.start_of(next) > engine.start_of(top));
}
