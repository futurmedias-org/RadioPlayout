//! Porte de `ScreensInHourServiceTests.Air.cs` : les deux gestes du LOG (retirer un spot, deplacer un ecran) rejoues a l'antenne.

use radio_automation::EntryEventKind;
use radio_contracts::ScreenMoveTiming;

use super::edits::before;
use super::*;
use crate::air::AirSimulation;
use crate::common::sql;
use crate::support::MemoryStore;

#[tokio::test(flavor = "multi_thread")]
async fn on_air_a_removed_spot_never_plays_and_a_moved_screen_plays_whole_at_its_new_place_linked_for_billing() {
    let s = Station::new().await;
    // Fichiers synthetiques du simulateur pour toute la mediatheque.
    sql(s.st.db(), "UPDATE MediaItems SET FilePath = 'sim:' || DurationMs || '/' || Id").await;
    s.st.generate(t0(), 2, &all_lists(5)).await;

    // Retrait du deuxieme rang de l'ecran de :15, deplacement de l'ecran de :45 trois lignes plus haut.
    let copies = s.copies(s.pub15, t0()).await;
    let removal = s.take_out(t0(), s.pub15, copies[1].id).await.hour;
    let (start, end) = block_of(&removal.entries, s.pub45);
    let (to, heir) = (start as i32 - 3, &removal.entries[end]);
    // Choix par defaut du poste quand le repere couperait : l'heure devient souple, rien n'est coupe.
    let preview = s.svc.preview_screen_move(s.id, t0(), s.pub45, to, before()).await.unwrap();
    assert!(preview.cut_ms > 0, "en heure fixe, la ligne d'avant serait coupee");
    let (version, soft) = (Some(removal.version), ScreenMoveTiming::MakeSoft);
    let moved = s
        .svc
        .move_screen_in_hour(s.id, t0(), s.pub45, to, version, before(), anonymous(), soft);
    let moved = moved.await.unwrap().entries;
    let line = moved.iter().find(|e| e.id == heir.id).unwrap();
    let quarter_to = t0() + minutes(45);
    assert_eq!((line.timing, line.fixed_time_utc), (2, Some(quarter_to)), "heure souple");
    let (screen15, screen45) = (s.st.rows_of(s.pub15, t0()).await, s.st.rows_of(s.pub45, t0()).await);
    assert_eq!(screen15.len(), copies.len() - 1);

    let memory = MemoryStore::new(s.id, s.st.db());
    let playlist = memory.shared();
    let store: Arc<dyn LoaderPlaylist> = Arc::new(memory);
    s.st.load_due(&s.st.loader(), &store, t0() - minutes(1), minutes(5)).await;
    let mut sim = AirSimulation::on(playlist, t0());
    sim.engine.play_next();
    sim.run_until(t0() + minutes(49));

    let mut all = snapshot(&store);
    all.retain(|e| e.log_hour_utc == Some(t0()));
    // Chaque ecran : exactement ses lignes restantes, dans l'ordre, toutes jouees, chacune reliee a sa ligne de l'ecran.
    for (note, list, rows) in [("PUB15", s.pub15, &screen15), ("PUB45", s.pub45, &screen45)] {
        let lines: Vec<&PlaylistEntry> = all.iter().filter(|e| e.note.as_deref() == Some(note)).collect();
        let media: Vec<Option<i64>> = lines.iter().map(|e| e.media_item_id).collect();
        assert_eq!(media, row_media(rows), "{note} : le spot retire n'est pas a l'antenne");
        assert!(
            lines
                .iter()
                .all(|e| e.status == EntryStatus::Played && sim.start_of(e.id).is_some()),
            "{note} est passe"
        );
        s.assert_links(&store, list, t0()).await;
    }
    let events = sim.events();
    let started = events
        .iter()
        .filter(|e| e.kind == EntryEventKind::Started && e.entry.note.as_deref() == Some("PUB15"));
    let started: Vec<Option<i64>> = started.map(|e| e.entry.media_item_id).collect();
    assert_eq!(
        started,
        row_media(&screen15),
        "le moteur a lance chaque ligne de l'ecran une fois, dans l'ordre"
    );
    let first15 = all.iter().find(|e| e.note.as_deref() == Some("PUB15")).unwrap().id;
    let late = sim.start_of(first15).unwrap() - (t0() + minutes(15));
    assert!(late.num_milliseconds().abs() < 100, "l'ecran garde son heure fixe : {late}");

    // Ecran de :45 deplace : en entier, avant la ligne qui a herite de son heure, laquelle part a :45 au plus tot.
    let inherits = |e: &PlaylistEntry| e.title == heir.title && e.timing == EntryTiming::Soft && e.fixed_time_utc == Some(quarter_to);
    let h = all.iter().position(inherits).unwrap();
    let ends = [EntryEventKind::Ended, EntryEventKind::Cut];
    let previous: Vec<_> = events
        .iter()
        .filter(|e| e.entry.id == all[h - 1].id && ends.contains(&e.kind))
        .map(|e| e.kind)
        .collect();
    assert_eq!(
        previous,
        [EntryEventKind::Ended],
        "heure souple : la ligne d'avant va au bout, rien n'est coupe"
    );
    assert!(sim.start_of(all[h].id).unwrap() >= quarter_to, "jamais avant son heure");
    let around = t0() + minutes(40)..t0() + minutes(48);
    let mut cuts = events
        .iter()
        .filter(|e| e.kind == EntryEventKind::Cut && around.contains(&e.at_utc));
    assert!(
        cuts.all(|e| e.entry.log_hour_utc != Some(t0())),
        "aucune coupure avec le choix par defaut"
    );
    let last45 = all.iter().rfind(|e| e.note.as_deref() == Some("PUB45")).unwrap().id;
    assert!(
        sim.start_of(last45).unwrap() < quarter_to,
        "l'ecran passe a sa nouvelle place, avant :45"
    );
    assert!(sim.silent_blocks.is_empty(), "jamais de silence");
}
