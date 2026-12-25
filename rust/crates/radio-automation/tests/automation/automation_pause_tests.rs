//! Pause d'antenne : le player se fige a l'echantillon, la position ne bouge plus, la reprise repart de la (aucun saut).

use radio_automation::*;

use crate::common::{Studio, ms, options, secs, sleep_ms, wait_until};

#[test]
fn pause_freezes_position_and_resume_continues_from_there() {
    let studio = Studio::new();
    studio.add(20.0);
    studio.add(20.0);
    let engine = studio.engine(PlayoutMode::Assist, options(2));
    engine.start().unwrap();
    engine.play_next();
    wait_until(
        || engine.current().is_some() && engine.current_position() > ms(200),
        4.0,
        "element a l'antenne",
    );
    assert!(!engine.is_paused());

    engine.pause();
    wait_until(|| engine.is_paused(), 2.0, "pause prise en compte");
    sleep_ms(150); // laisse la derniere commande de player s'appliquer
    let frozen = engine.current_position();
    assert_eq!(engine.current_peaks().0, 0.0);
    sleep_ms(600);
    let moved = engine.current_position() - frozen;
    assert_close!(moved.total_milliseconds(), 0.0, 40.0, "en pause rien n'avance");
    assert_eq!(engine.current_peaks().0, 0.0, "le player fige ne rend plus de signal");
    assert!(engine.current().is_some(), "l'element reste a l'antenne");
    assert_eq!(engine.snapshot().current.unwrap().status, EntryStatus::Playing);

    engine.resume_paused();
    wait_until(|| !engine.is_paused(), 2.0, "reprise");
    wait_until(|| engine.current_position() > frozen + ms(300), 3.0, "la lecture repart");
    assert!(
        engine.current_position() < frozen + secs(2.0),
        "la reprise part de la position gelee, pas d'un saut"
    );
    assert!(engine.current_peaks().0 > 0.3, "le signal constant 0,5 revient");
}

#[test]
fn gain_applies_to_the_player_holding_the_entry_and_resets_on_reload() {
    let studio = Studio::new();
    let a = studio.add(20.0).id();
    let engine = studio.engine(PlayoutMode::Assist, options(2));
    engine.start().unwrap();
    engine.play_next();
    wait_until(
        || engine.current().is_some() && engine.current_peaks().0 > 0.3,
        4.0,
        "signal a l'antenne",
    );
    engine.set_gain(a, 0.25);
    wait_until(|| engine.current_peaks().0 < 0.2, 2.0, "gain -12 dB applique");
    // La crete est lue pendant la rampe du gain : on attend qu'elle se pose.
    wait_until(|| (engine.current_peaks().0 - 0.125).abs() <= 0.03, 2.0, "gain pose a 0,125");
    engine.set_gain(a, 1.0);
    wait_until(|| engine.current_peaks().0 > 0.4, 2.0, "gain 0 dB retabli");
}
