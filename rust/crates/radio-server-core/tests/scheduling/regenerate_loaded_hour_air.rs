//! « Régénérer la suite » avec le vrai moteur d'antenne ([`AirSimulation`](super::air::AirSimulation)) sur la playlist du serveur : l'heure part a son top, la suite est
//! regeneree en cours d'heure pendant que le moteur a deja precharge les lignes suivantes ; ces lignes prechargees et l'element a l'antenne passent tels quels, le moteur
//! enchaine sur la suite tiree, aucune ligne remplacee ne part, le top suivant part a l'heure.

use std::collections::HashSet;

use chrono::TimeDelta;
use radio_automation::{EntryEventKind, EntryStatus};
use radio_contracts::loaded_hour_regeneration as rules;

use super::data::t0;
use super::loaded_hour::{OnAir, close, confirm_preview, ids, line_ids, mins, secs, t1};

#[tokio::test]
async fn on_air_the_preloaded_lines_pass_as_they_were_the_engine_chains_into_the_new_rest_and_the_next_top_leaves_on_time() {
    for minute in [12, 33] {
        let s = OnAir::two_hours(3).await;
        let top = s.of(t1())[0].id;
        let mut sim = s.simulation();
        sim.run_until(t0() + mins(minute));

        let before = s.of(t0());
        let playing = before.iter().rfind(|e| e.status == EntryStatus::Playing).unwrap().id;
        let preloaded = ids(before.iter().filter(|e| e.status == EntryStatus::Loaded));

        let shown = s.regen_preview(t0(), sim.now()).await;
        let mut untouched = preloaded.iter().chain([&playing]);
        let to_replace = line_ids(&shown.replaced);
        assert!(
            untouched.all(|id| !to_replace.contains(id)),
            ":{minute} ni l'element a l'antenne ni ce que le moteur a deja precharge"
        );
        let kept = shown.kept.iter().filter(|k| k.reason.as_deref() == Some(rules::KEPT_PRELOADED));
        assert_eq!(line_ids(kept), preloaded, ":{minute}");
        let res = s.regenerated(t0(), sim.now(), confirm_preview(&shown, None)).await;
        let (replaced, added) = (line_ids(&res.replaced), line_ids(&res.added));

        sim.run_until(t1() + secs(30));

        let started: HashSet<i64> = sim.started().into_iter().collect();
        assert!(
            replaced.iter().all(|id| !started.contains(id)),
            ":{minute} aucune ligne remplacee ne part"
        );
        assert!(
            preloaded.iter().chain([&playing]).all(|id| started.contains(id)),
            ":{minute} l'element a l'antenne et les lignes prechargees passent tels quels"
        );
        assert!(
            !sim.events()
                .iter()
                .any(|e| e.entry.id == playing && e.kind == EntryEventKind::Skipped)
        );
        let starts: Vec<_> = added
            .iter()
            .map(|id| sim.start_of(*id).expect("le moteur enchaine sur toute la suite tiree"))
            .collect();
        assert!(starts.is_sorted(), ":{minute} dans l'ordre de la suite");
        close(
            starts[0],
            res.from_utc.unwrap(),
            secs(1),
            "la suite part la ou l'apercu l'annoncait",
        );
        close(
            sim.start_of(top).unwrap(),
            t1(),
            TimeDelta::milliseconds(50),
            "le top suivant part a HH:00:00",
        );
        assert!(!sim.incidents().iter().any(|i| i.message.contains("depassee")), ":{minute}");
    }
}
