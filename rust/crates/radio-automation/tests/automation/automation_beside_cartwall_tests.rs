//! Studio local : l'automation et le cartwall tournent sur le meme moteur audio. Quand ils se partageaient une seule file d'evenements, le cartwall en prenait la plupart : STOP coupait
//! le son, mais la ligne restait « a l'antenne » faute d'evenement de fin. Horloge logicielle, decodeur synthetique.

use radio_automation::cartwall::CartwallEngine;
use radio_automation::*;

use crate::common::{Observed, Studio, ms, null_output, options, wait_until};

fn studio_with_carts() -> (Studio, CartwallEngine) {
    let studio = Studio::new();
    let carts = studio.audio.create_bus("carts").unwrap();
    studio.audio.open_output(&carts, &null_output(10)).unwrap();
    let cartwall = CartwallEngine::new(studio.audio.clone(), carts);
    (studio, cartwall)
}

fn engine(studio: &Studio, mode: PlayoutMode) -> Observed {
    let options = AutomationOptions {
        hard_fade: ms(100),
        ..options(3)
    };
    studio.engine(mode, options)
}

#[test]
fn every_stop_ends_its_line_with_the_cartwall_running() {
    let (studio, _cartwall) = studio_with_carts();
    let engine = engine(&studio, PlayoutMode::Live);
    engine.start().unwrap();
    for i in 0..15 {
        let id = studio.add(30.0).id();
        engine.play_next();
        wait_until(
            || studio.status(id) == EntryStatus::Playing,
            5.0,
            &format!("depart de la ligne {i}"),
        );
        engine.stop_all();
        let what = format!("STOP de la ligne {i} : le son est coupe, la ligne doit finir");
        wait_until(|| studio.status(id) == EntryStatus::Played, 5.0, &what);
        // L'instantane suit au tour de boucle d'apres : c'est lui que l'ecran lit.
        let what = format!("la ligne {i} ne doit plus etre la ligne en cours");
        wait_until(|| engine.snapshot().current.is_none(), 5.0, &what);
    }
}

#[test]
fn auto_chains_to_the_end_with_the_cartwall_running() {
    let (studio, _cartwall) = studio_with_carts();
    for _ in 0..6 {
        studio.add(0.5);
    }
    let engine = engine(&studio, PlayoutMode::Auto);
    engine.start().unwrap();
    engine.play_next();

    let played = || studio.playlist.snapshot().iter().all(|e| e.status == EntryStatus::Played);
    wait_until(played, 15.0, "les six elements doivent s'enchainer jusqu'au bout");
}
