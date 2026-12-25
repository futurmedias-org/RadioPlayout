//! Caracterisation de l'heure libre (`FreeHourCharacterizationTests`) : une heure ORDINAIRE suit exactement le chemin d'avant. L'heure faite a la main du cas reel, sans le
//! geste « Heure libre » : l'heure suivante arrive entiere a H:45 avec son top en heure fixe, le top part a l'heure et coupe l'emission.

use radio_automation::{EntryEventKind, EntryStatus, EntryTiming};

use crate::air::AirSimulation;
use crate::free_hour_setup::{Day, Setup, assert_near, h, min, sec, y};
use crate::station::SHOW_OFFSET_MS;

#[tokio::test]
async fn an_ordinary_hour_that_overruns_is_cut_by_the_next_top_and_the_next_hour_arrives_whole_with_its_top() {
    let s = Setup::new(Day {
        free: false,
        after: 3,
        ..Default::default()
    })
    .await;
    s.load(h(), min(5)).await;
    let mut sim = AirSimulation::on(s.store.shared(), h());
    sim.engine.play_next();
    sim.run_until(h() + min(45) + sec(10));
    s.load(sim.now(), min(15)).await;

    // L'heure suivante arrive entiere, telle que le log la donne, son top en heure fixe a l'heure.
    let rows = s.rows(y()).await;
    let lines = s.lines(y());
    let titles: Vec<&str> = rows.iter().map(|r| r.title.as_str()).collect();
    assert_eq!(lines.iter().map(|e| e.title.as_str()).collect::<Vec<_>>(), titles);
    assert!(rows.iter().all(|r| r.state == 1 && r.playlist_entry_id.is_some()));
    assert_eq!((lines[0].timing, lines[0].fixed_time_utc), (EntryTiming::Hard, Some(y())));
    for (e, r) in lines.iter().zip(&rows).skip(1) {
        assert_eq!(
            (e.timing.value(), e.fixed_time_utc),
            (r.timing, r.fixed_time_utc),
            "les heures du log, telles quelles"
        );
    }
    assert!(lines.iter().all(|e| matches!(e.status, EntryStatus::Queued | EntryStatus::Loaded)));
    assert!(s.incidents().is_empty());

    sim.run_until(y() + min(1));
    let show = s.show();
    assert_near(sim.start_of(show.id).unwrap(), h().add_ms(SHOW_OFFSET_MS), 100, "l'emission");
    assert_near(sim.start_of(lines[0].id).unwrap(), y(), 50, "le top part a l'heure");
    assert!(
        sim.events().iter().any(|e| e.entry.id == show.id && e.kind == EntryEventKind::Cut),
        "une heure ordinaire est coupee par le top suivant"
    );
}
