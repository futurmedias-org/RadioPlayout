//! Un tapis en boucle repris apres un redemarrage boucle toujours : il n'a pas de fin, c'est l'operateur ou une heure fixe qui enchaine (ADR-0019). En C#, la reprise chargeait
//! l'element sans sa boucle : le tapis s'arretait au bout du fichier.

use std::sync::Arc;

use radio_automation::*;
use radio_contracts::{CuePointsDto, ItemKind};

use crate::common::{OverlaySimulation, cues, options, secs, sim_t0};

/// Tapis de 6 s, boucle entre 1 s et 5 s, a l'antenne depuis 2 s quand le processus precedent s'est arrete.
fn interrupted_bed() -> Arc<Playlist> {
    let p = Playlist::new();
    p.append(PlaylistEntry {
        kind: ItemKind::Bed,
        cues: CuePointsDto {
            loop_in_ms: Some(1000),
            loop_out_ms: Some(5000),
            ..cues(0, 6000, None)
        },
        status: EntryStatus::Playing,
        started_at_utc: Some(sim_t0().minus(secs(2.0))),
        air_anchor_utc: Some(sim_t0().minus(secs(2.0))),
        air_stopped_at_utc: Some(sim_t0().minus(secs(0.5))),
        ..OverlaySimulation::item("tapis", 6.0, 0.5)
    });
    p.append(OverlaySimulation::item("suivant", 5.0, 0.25));
    Arc::new(p)
}

#[test]
fn a_looped_bed_resumed_after_a_restart_keeps_looping() {
    let mut sim = OverlaySimulation::on(interrupted_bed(), sim_t0(), PlayoutMode::Auto, options(3));
    sim.engine.resume_after_restart(None, None, false);
    sim.run(12.0);
    let lines = sim.playlist.snapshot();
    assert_eq!(lines[0].status, EntryStatus::Playing, "{:?}", sim.engine.incidents());
    assert!(lines[1].is_pending(), "rien n'enchaine tout seul derriere une boucle");
    assert_eq!(sim.at(11.9), 0.5);
}
