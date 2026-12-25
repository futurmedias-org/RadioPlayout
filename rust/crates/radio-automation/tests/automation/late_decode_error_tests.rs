//! Un player rendu puis recharge pendant que l'erreur de son fichier precedent est en route : l'erreur concerne la ligne d'avant. En C#, elle etait mise sur la ligne chargee a la
//! place : un bon fichier (ici une heure fixe) etait saute comme illisible.

use radio_automation::*;

use crate::common::{OverlaySimulation, assert_contains, at, options, secs, sim_t0, sleep_ms};

#[test]
fn a_late_decode_error_stays_on_the_line_it_belongs_to() {
    let mut sim = OverlaySimulation::with(PlayoutMode::Auto, options(2));
    let first = sim.add(OverlaySimulation::item("un", 1.0, 0.5)).id();
    let broken = sim.add(PlaylistEntry {
        file_path: "absent".to_owned(),
        ..OverlaySimulation::item("illisible", 1.0, 0.5)
    });
    let hard = OverlaySimulation::item("top", 1.0, 0.25);
    let hard = sim.add(at(hard, EntryTiming::Hard, sim_t0().plus(secs(3.0)))).id();
    // Le premier tour precharge l'illisible, puis lui reprend son player pour l'heure fixe : le thread du decodeur a le temps d'echouer entre les deux.
    sim.playlist.changed.subscribe(|()| sleep_ms(20));
    sim.engine.play_next();
    sim.run(0.5);
    assert_eq!(sim.engine.incidents(), []);
    assert_eq!(
        (sim.get(first).status, sim.get(hard).status),
        (EntryStatus::Playing, EntryStatus::Loaded)
    );

    sim.run(3.0);
    assert_eq!(
        sim.get(broken.id()).status,
        EntryStatus::Error,
        "son tour venu, il echoue pour lui-meme"
    );
    assert_contains(broken.note().as_deref(), "fichier illisible");
    assert_eq!(sim.engine.current_id(), Some(hard), "l'heure fixe part a son heure");
}
