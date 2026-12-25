//! « Recharger l'heure » (contrat 1.34) avec le vrai moteur d'antenne ([`AirSimulation`]) sur la playlist du serveur et son as-run (evenements du moteur) : heure qui joue,
//! ecran pub integre, juste avant une heure fixe, apres une heure libre, coupure entre la playlist et le log, deux rechargements de suite. Ce qui joue, ce qui est precharge
//! et ce qui part bientot passent tels quels ; ce qui sort du log ne part jamais ; ce qui y entre part a sa place ; jamais de silence ; le top suivant part a l'heure. Sans
//! geste de l'operateur, rien ne change. Programmation par defaut : voir [`default_station`](super::loaded_hour::default_station).

use std::collections::HashSet;

use chrono::TimeDelta;
use radio_automation::{EntryEventKind, EntryStatus, EntryTiming};
use radio_contracts::{DateTime, ItemKind, LoadedHourReloadDto};
use radio_server_core::scheduling::loaded_hour_tail::project_starts;
use radio_server_core::scheduling::log_loader::ReloadRequest;
use radio_server_core::scheduling::scheduling_service::Author;
use radio_server_data::{LogEntryRow, params};

use super::air::AirSimulation;
use super::data::t0;
use super::loaded_hour::{
    OnAir, add_screen, close, confirm_reload, cut_log, default_station, edit_refused, fill, ids, item, line_ids, marker, mins, refused,
    restore_log, row_ids, screen_slot, secs, t1, use_clock,
};
use super::station::FreeHourStation;

const TOP: TimeDelta = TimeDelta::milliseconds(50);

async fn loaded() -> OnAir {
    OnAir::load(default_station().await, 3, 3, false).await
}

/// Lignes de log de musique liees a une ligne de playlist encore en attente, non prechargee, qui part dans plus de deux minutes.
async fn movable(s: &OnAir, now: DateTime) -> Vec<LogEntryRow> {
    let list = s.list();
    let starts = project_starts(&list, now);
    let late = |id| starts.get(&id).is_some_and(|at| *at > now + mins(2));
    let queued: HashSet<i64> = list
        .iter()
        .filter(|e| e.status == EntryStatus::Queued && late(e.id))
        .map(|e| e.id)
        .collect();
    let mut rows = s.rows(t0()).await;
    rows.retain(|r| {
        r.state == 1 && r.screen_list_id.is_none() && r.kind == ItemKind::Music && r.playlist_entry_id.is_some_and(|p| queued.contains(&p))
    });
    rows
}

/// Remplace dans le log la ligne `row` par un titre absent du log de meme duree (retrait puis insertion a sa place, deux gestes) : la duree des blocs ne change pas, un
/// silence ou une coupure a l'antenne serait un defaut du rechargement, pas du geste.
async fn swap(s: &OnAir, hour: DateTime, row: &LogEntryRow, now: DateTime) {
    let id = s.fresh_music(0, Some(row.duration_ms)).await;
    s.remove_row(row.id, now).await.unwrap();
    s.insert_row(hour, row.position, id, now).await.unwrap();
}

/// Quatre lignes de musique consecutives du log, toutes deplacables (aucune heure imposee entre elles).
fn window(movable: &[LogEntryRow]) -> &[LogEntryRow] {
    let mut four = movable.windows(4);
    four.find(|w| w[3].position - w[0].position == 3 && w[1..].iter().all(|r| r.timing == 0))
        .expect("pas de fenetre de quatre titres consecutifs")
}

/// Apercu puis confirmation.
async fn reload(s: &OnAir, hour: DateTime, now: DateTime) -> LoadedHourReloadDto {
    let shown = s.reload_preview(hour, now).await;
    s.reloaded(hour, now, confirm_reload(&shown)).await
}

fn never_silent(sim: &AirSimulation) {
    assert_eq!(sim.silent_blocks, [], "jamais de silence ; incidents : {:?}", sim.incidents());
}

fn on_time(sim: &AirSimulation, id: i64, at: DateTime) {
    close(sim.start_of(id).unwrap(), at, TOP, "la ligne part a son heure");
}

#[tokio::test]
async fn on_air_the_reloaded_hour_follows_the_log_frozen_lines_pass_as_they_were_and_a_second_reload_changes_nothing() {
    for minute in [12, 33] {
        let s = loaded().await.and_next(10).await;
        let top = s.of(t1())[0].id;
        let mut sim = s.simulation();
        sim.run_until(t0() + mins(minute));

        let on_players = |e: &EntryStatus| matches!(e, EntryStatus::Playing | EntryStatus::Loaded);
        let frozen = ids(s.of(t0()).iter().filter(|e| on_players(&e.status)));
        let movable = movable(&s, sim.now()).await;
        let w = window(&movable);
        let gone = w[0].playlist_entry_id.unwrap();
        swap(&s, t0(), &w[0], sim.now()).await;
        let to = s.rows(t0()).await.iter().find(|r| r.id == w[1].id).unwrap().position;
        s.move_row(w[3].id, to, sim.now()).await.unwrap();

        // Sans geste : la playlist ne bouge pas.
        sim.run_until(sim.now() + secs(5));
        assert!(s.ids().contains(&gone));

        let res = reload(&s, t0(), sim.now()).await;
        assert_eq!(res.added.len(), 1, ":{minute}");
        assert_eq!(line_ids(&res.removed), [gone], ":{minute}");
        let again = s.reload(t0(), sim.now(), ReloadRequest::default()).await;
        assert!(
            again.refusal.unwrap().starts_with("rien à recharger"),
            ":{minute} recharger deux fois de suite ne change rien"
        );

        let rows = s.rows(t0()).await;
        let mut expected = row_ids(rows.iter().filter(|r| r.state == 1));
        sim.run_until(t1() + secs(30));
        let mut started = sim.started();
        assert!(!started.contains(&gone), ":{minute} la ligne retiree du log ne part jamais");
        assert!(started.contains(&line_ids(&res.added)[0]), ":{minute} la ligne ajoutee au log part");
        assert!(
            frozen.iter().all(|id| started.contains(id)),
            ":{minute} ce qui jouait ou etait precharge passe tel quel"
        );
        expected.retain(|id| started.contains(id));
        started.retain(|id| expected.contains(id));
        assert_eq!(started, expected, ":{minute} l'heure passe dans l'ordre du log");
        never_silent(&sim);
        on_time(&sim, top, t1());
    }
}

/// Station dont l'ecran PUB15 (jingle, spots, jingle) est integre a l'heure par un creneau Ecran en heure fixe a 15:00, musique autour ; et la liste de l'ecran.
async fn with_screen() -> (OnAir, i32) {
    let st = FreeHourStation::new().await;
    let screen = add_screen(&st, st.ads, 15, 76_000).await;
    let slots = vec![
        item("TOP", st.top_id),
        fill(st.music, Some(870_000)),
        screen_slot(15, screen),
        fill(st.music, None),
        marker(60, 1),
    ];
    use_clock(&st, "FLUX", 0, slots).await;
    (OnAir::load(st, 3, 3, true).await, screen)
}

#[tokio::test]
async fn with_a_screen_in_the_hour_the_screen_lines_are_reused_keep_their_billing_link_and_the_screen_starts_on_time() {
    let (s, screen) = with_screen().await;
    let screen_rows = async || {
        let mut rows = s.rows(t0()).await;
        rows.retain(|r| r.screen_list_id == Some(screen));
        rows
    };
    let copies = screen_rows().await;
    let lines = row_ids(&copies);
    assert!(!lines.is_empty());
    let billing = async || {
        let of_screen = "`LogHourId` = (SELECT `Id` FROM `LogHours` WHERE `LogListId` = ? AND `HourStartUtc` = ?)";
        let mut db = s.st.context();
        let own = db.query::<LogEntryRow>().filter(of_screen, params![screen, t0()]);
        row_ids(&own.order_by("`Position`").to_list().await.unwrap())
    };
    assert_eq!(
        billing().await,
        lines,
        "chaque ligne de l'ecran est reliee a sa copie dans la playlist"
    );

    let mut sim = s.simulation();
    sim.run_until(t0() + mins(4));
    let movable = movable(&s, sim.now()).await;
    let before = movable.iter().find(|r| r.position < copies[0].position).unwrap();
    let after = movable.iter().find(|r| r.position > copies[0].position).unwrap();
    swap(&s, t0(), before, sim.now()).await;
    let after = s.rows(t0()).await.into_iter().find(|r| r.id == after.id).unwrap();
    swap(&s, t0(), &after, sim.now()).await;
    // Les lignes d'un ecran ne se modifient pas d'ici.
    edit_refused(s.remove_row(copies[1].id, sim.now()).await, &["écran"]);

    let res = reload(&s, t0(), sim.now()).await;
    assert!(line_ids(&res.removed).iter().all(|id| !lines.contains(id)));
    assert_eq!(billing().await, lines, "le lien de facturation des ecrans ne change pas");
    assert_eq!(row_ids(&screen_rows().await), lines);

    sim.run_until(t0() + mins(25));
    let mut started = sim.started();
    assert!(!started.contains(&before.playlist_entry_id.unwrap()));
    assert_eq!(res.added.len(), 2);
    assert!(line_ids(&res.added).iter().all(|id| started.contains(id)));
    started.retain(|id| lines.contains(id));
    assert_eq!(started, lines, "l'ecran passe en entier, dans son ordre");
    on_time(&sim, lines[0], t0() + mins(15));
    never_silent(&sim);
}

#[tokio::test]
async fn just_before_the_hard_top_of_the_next_hour_the_top_is_untouched_and_leaves_on_time() {
    let s = loaded().await;
    let mut sim = s.simulation();
    sim.run_until(t0() + mins(45) + secs(10));
    s.load_due(sim.now(), mins(15)).await;
    let top = s.of(t1()).remove(0);
    assert_eq!(top.timing, EntryTiming::Hard);
    let gone = s.rows(t1()).await.swap_remove(3);
    swap(&s, t1(), &gone, sim.now()).await;

    sim.run_until(t1() - secs(25));
    let res = reload(&s, t1(), sim.now()).await;
    assert!(res.frozen >= 1, "le top a moins de 45 s, deja precharge, ne bouge pas");
    assert!(!line_ids(&res.removed).contains(&top.id));
    sim.run_until(t1() + mins(25));
    on_time(&sim, top.id, t1());
    let started = sim.started();
    assert!(!started.contains(&gone.playlist_entry_id.unwrap()));
    assert_eq!(res.added.len(), 1);
    assert!(started.contains(&line_ids(&res.added)[0]));
    never_silent(&sim);
}

#[tokio::test]
async fn after_a_free_hour_the_next_hour_reloads_only_once_the_free_hour_is_over_and_the_lines_skipped_by_it_never_return() {
    let s = OnAir::generate(default_station().await, 3, 3, false).await;
    let station = s.st.station_id;
    let show = s.st.show_hour_xml(3_555_000, None, None); // 59:15, fin a +63:20
    s.svc.import_hour(station, t0(), &show, 0, Author::default()).await.unwrap();
    let test = Author::new("test", None);
    s.svc.set_hour_free(station, t0(), true, t0() - mins(60), test).await.unwrap();
    s.load_due(t0(), mins(5)).await;
    let mut sim = s.simulation();
    sim.run_until(t0() + mins(45) + secs(10));
    s.load_due(sim.now(), mins(15)).await;
    let (skipped, rows): (Vec<_>, Vec<_>) = s.rows(t1()).await.into_iter().partition(|r| r.state == 3);
    assert!(
        !skipped.is_empty(),
        "l'heure libre deborde : le debut de l'heure suivante ne passe pas"
    );

    // Tant que l'heure libre est a l'antenne : ni edition du log de l'heure suivante (la garde de recalage lit ses heures prevues), ni rechargement.
    let gone = &rows[4];
    edit_refused(s.remove_row(gone.id, sim.now()).await, &["heure libre"]);
    let early = s.reload(t1(), sim.now(), ReloadRequest::default()).await;
    refused(&early.refusal, &["heure libre"]);

    sim.run_until(t1() + mins(6));
    swap(&s, t1(), gone, sim.now()).await;
    let res = reload(&s, t1(), sim.now()).await;
    assert_eq!(res.added.len(), 1);
    let rows = s.rows(t1()).await;
    assert!(
        skipped.iter().all(|old| rows.iter().any(|r| r.id == old.id && r.state == 3)),
        "les lignes que l'heure libre a sautees ne reviennent pas"
    );
    sim.run_until(t1() + mins(45) + secs(10));
    s.load_due(sim.now(), mins(15)).await;
    sim.run_until(t1() + mins(60) + secs(30));
    let started = sim.started();
    assert!(!started.contains(&gone.playlist_entry_id.unwrap()));
    assert!(started.contains(&line_ids(&res.added)[0]));
    never_silent(&sim);
}

#[tokio::test]
async fn a_cut_during_the_reload_never_airs_a_line_twice_and_the_next_reload_catches_the_log_up() {
    let s = loaded().await;
    let mut sim = s.simulation();
    sim.run_until(t0() + mins(8));
    let second = movable(&s, sim.now()).await.swap_remove(1);
    let added = s.fresh_music(4, None).await;
    s.insert_row(t0(), second.position, added, sim.now()).await.unwrap();
    // Coupure de la base apres le dernier controle : pendant l'ecriture du log.
    cut_log(s.st.db()).await;
    let res = reload(&s, t0(), sim.now()).await;
    restore_log(s.st.db()).await;
    assert!(res.message.unwrap().contains("n'a pas pu être enregistré"));
    sim.run_until(sim.now() + mins(1));

    let caught = reload(&s, t0(), sim.now()).await;
    assert_eq!(caught.added.len(), 0, "la ligne est deja dans la playlist : adoptee");
    assert_eq!(s.row_of(t0(), added).await.state, 1);
    sim.run_until(t1() + secs(30));
    let events = sim.events();
    let started = events
        .iter()
        .filter(|e| e.kind == EntryEventKind::Started && e.entry.media_item_id == Some(added));
    assert_eq!(started.count(), 1, "jamais deux fois");
    never_silent(&sim);
}
