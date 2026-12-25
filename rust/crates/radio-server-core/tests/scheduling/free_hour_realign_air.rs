//! Heure libre (`FreeHourRealignAirTests`) : la fin reelle de l'heure libre change apres le chargement de l'heure suivante (H:45). Vrai moteur en temps simule, chargeur
//! toutes les 30 s et garde de recalage apres chaque changement de la playlist, comme la station. Fin plus tot (PLAY NEXT, ligne retiree), titre ajoute apres H:45, pause,
//! ecran pub insere par son evenement, reprise au milieu d'un ecran integre, changement d'heure : jamais de silence, rien de coupe, reprise sur la ligne prevue a la vraie
//! fin. Les heures ordinaires ne sont jamais touchees par la garde.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Duration;

use chrono::TimeDelta;
use radio_automation::{EntryEventKind, EntryTiming, PlaylistEntry};
use radio_contracts::{DateTime, ItemKind};
use radio_server_core::PlaylistStore;
use radio_server_core::scheduling::{LogLoader, scheduling_mapping};
use radio_server_data::{EventRow, LogEntryRow, LogHourRow, RadioDbContext, ReadOnlyCommandGuard, params};
use tokio::task::JoinHandle;

use crate::air::AirSimulation;
use crate::common::log::ThreadLines;
use crate::common::sql;
use crate::free_hour_setup::{Day, REAL_SHOW_MS, Setup, assert_near, end_of, h, min, planned_at, planned_index, sec, silent_outside, y, z};
use crate::station::{CLOSING_TITLE, SHOW_OFFSET_MS};

/// L'heure H en entier dans la playlist, l'antenne lancee a son top, jusqu'a `until`.
async fn aired(day: Day, until: DateTime) -> (Setup, AirSimulation) {
    aired_with(day, Duration::ZERO, until).await
}

async fn aired_with(day: Day, slow_filler: Duration, until: DateTime) -> (Setup, AirSimulation) {
    let start = day.hour;
    let mut s = Setup::new(day).await;
    let mut sim = air_from(&s, start, slow_filler).await;
    s.run(&mut sim, until).await;
    (s, sim)
}

async fn air_from(s: &Setup, start: DateTime, slow_filler: Duration) -> AirSimulation {
    s.load(start, min(5)).await;
    let sim = s.air_with(start, slow_filler);
    sim.engine.play_next();
    sim
}

/// Coupe l'antenne en pause pendant trois minutes, de H:50 a H:53.
async fn pause_three_minutes(s: &mut Setup, sim: &mut AirSimulation) {
    sim.engine.pause();
    s.run(sim, h() + min(53)).await;
    sim.engine.resume_paused();
}

/// La ligne prevue a `resume_at` est partie a cet instant.
async fn assert_resumed(s: &Setup, sim: &AirSimulation, hour: DateTime, resume_at: DateTime, ms: i64) {
    let rows = s.rows(hour).await;
    let started = s.start_of_row(sim, planned_at(&rows, resume_at).id).await;
    let started = started.expect("la ligne prevue a la vraie fin passe");
    assert_near(started, resume_at, ms, "reprise sur la ligne prevue a la vraie fin");
}

fn starts_before(rows: &[LogEntryRow], at: DateTime) -> &[LogEntryRow] {
    &rows[..planned_index(rows, at)]
}

async fn play_next_during_the_show(slow_filler: Duration) {
    let (mut s, mut sim) = aired_with(Day::default(), slow_filler, h() + min(50)).await;
    assert_eq!(
        s.coming(y())[0].timing,
        EntryTiming::Normal,
        "a H:45, l'heure suivante est calee sur la fin projetee"
    );
    sim.engine.play_next(); // l'operateur arrete l'emission a H:50
    s.run(&mut sim, z() + sec(30)).await;

    let rows = s.rows(y()).await;
    let top = s.start_of_row(&sim, rows[0].id).await.unwrap();
    assert_near(top, y(), 50, "le top de l'heure revient et part a son heure");
    assert!(
        sim.silent_blocks.iter().all(|t| *t < h() + min(50)),
        "jamais de silence : bouche-trou devant le top, aucun repère souple qui attend"
    );
    assert!(
        rows.iter().all(|r| r.state == 1 && r.playlist_entry_id.is_some()),
        "toutes les lignes de l'heure passent, aucune ne reste sautée"
    );
    assert_near(sim.start_of(s.lines(z())[0].id).unwrap(), z(), 50, "le top suivant");
    assert!(s.messages().iter().any(|m| m.starts_with("Heure libre finie plus tôt, à 12:50:00")));
}

#[tokio::test]
async fn play_next_during_the_show_before_the_hour_never_leaves_silence_and_the_next_top_leaves_at_its_hour() {
    play_next_during_the_show(Duration::ZERO).await;
}

/// Meme cas avec un bouche-trou qui repond en 300 ms reelles : le rejeu ne depend pas de l'ordonnancement des threads.
#[tokio::test]
async fn play_next_during_the_show_never_leaves_silence_even_when_the_gap_filler_answers_slowly() {
    play_next_during_the_show(Duration::from_millis(300)).await;
}

#[tokio::test]
async fn removing_the_closing_line_resumes_the_next_hour_at_the_line_planned_at_the_real_end() {
    let day = Day {
        closing_ms: Some(300_000),
        ..Default::default()
    };
    let (mut s, mut sim) = aired(day, h() + min(50)).await;
    let rows = s.rows(y()).await;
    assert_eq!(
        s.coming(y())[0].title,
        planned_at(&rows, y() + sec(500)).title,
        "calee a H:45 sur la fin avec le titre de clôture (+68:20)"
    );
    let closing = s.store.list().iter().find(|e| e.title == CLOSING_TITLE).unwrap().id;
    s.store.shared().remove(closing);
    s.run(&mut sim, y() + min(10)).await;

    let resume_at = y() + sec(200);
    assert_resumed(&s, &sim, y(), resume_at, 50).await;
    assert_eq!(sim.silent_blocks, []);
    assert!(starts_before(&s.rows(y()).await, resume_at).iter().all(|r| r.state == 3));
    assert!(
        s.messages()
            .iter()
            .any(|m| m.contains("elle finit plus tôt, à 13:03:20") && m.contains("passe"))
    );
}

#[tokio::test]
async fn a_title_added_after_h45_to_a_58_minute_free_hour_is_not_cut_the_next_hour_becomes_aligned() {
    let day = Day {
        show_ms: 58 * 60_000 - SHOW_OFFSET_MS,
        ..Default::default()
    };
    let (mut s, mut sim) = aired(day, h() + min(50)).await;
    let top = s.lines(y())[0].clone();
    assert_eq!(
        top.timing,
        EntryTiming::Hard,
        "a H:45 l'heure libre finissait a 58:00 : l'heure suivante gardait son top"
    );
    let media = &s.media("`Kind` = 0 AND `DurationMs` = 200000").await[0];
    let after_show = s.index_of(s.show().id) + 1;
    let added = PlaylistStore::from_media(media, EntryTiming::Normal, None);
    let added = s.store.shared().insert(after_show, added).id();
    s.run(&mut sim, y() + min(5)).await;

    let kinds: Vec<_> = sim.events().iter().filter(|e| e.entry.id == added).map(|e| e.kind).collect();
    assert_eq!(kinds, [EntryEventKind::Started, EntryEventKind::Ended]);
    assert_eq!(
        sim.start_of(top.id),
        None,
        "le top est passé pendant le titre ajouté : il ne coupe rien"
    );
    let end = (h() + min(58)).add_ms(196_000); // segue du titre ajoute, 4 s avant sa fin
    assert_resumed(&s, &sim, y(), end, 100).await;
    assert_eq!(sim.silent_blocks, []);
}

#[tokio::test]
async fn a_pause_during_the_show_after_h45_shifts_the_resume_to_the_real_end() {
    let (mut s, mut sim) = aired(Day::default(), h() + min(50)).await;
    pause_three_minutes(&mut s, &mut sim).await;
    s.run(&mut sim, y() + min(10)).await;

    let end = end_of(&sim, s.show().id);
    assert_eq!(end.kind, EntryEventKind::Ended, "jamais coupée");
    assert_near(end.at_utc, y() + sec(200 + 180), 1000, "trois minutes de pause");
    assert_resumed(&s, &sim, y(), end.at_utc, 100).await;
    assert_eq!(
        silent_outside(&sim, h() + min(50), h() + min(53) + sec(1)),
        [],
        "seule la pause voulue est muette"
    );
}

#[tokio::test]
async fn a_screen_its_event_will_insert_during_the_show_is_counted_from_h45_and_plays_whole_before_the_resume() {
    let mut s = Setup::new(Day::default()).await;
    let list_id = s.add_screen().await;
    let mut event = EventRow {
        station_id: s.st.station_id,
        name: "Écran PUB50".into(),
        schedule_kind: 1,
        hours_mask: 0xFF_FFFF,
        minutes: "50".into(),
        actions_xml: "<ActionList version=\"1\" name=\"Écran PUB50\"><InsertList list=\"PUB50\" position=\"Top\" /></ActionList>".into(),
        ..Default::default()
    };
    s.st.context().add(&mut event).await.unwrap();
    let mut sim = air_from(&s, h(), Duration::ZERO).await;
    s.run(&mut sim, h() + min(46)).await;
    let resume_at = y() + sec(200 + 4 * 30);
    assert_eq!(
        s.coming(y())[0].title,
        planned_at(&s.rows(y()).await, resume_at).title,
        "a H:45, l'écran de :50 compte dans la fin de l'heure libre"
    );

    // :50 : l'evenement insere l'ecran apres la ligne a l'antenne (InsertList, position Top), comme le ferait l'action.
    s.run(&mut sim, h() + min(50)).await;
    let mut db = s.st.context();
    let screen = db.query::<LogHourRow>().filter("`LogListId` = ?", params![list_id]).include();
    let screen = screen.first().await.unwrap().unwrap();
    let next = s.store.list().iter().position(PlaylistEntry::is_pending).unwrap();
    for (i, row) in screen.entries.iter().enumerate() {
        let line = PlaylistEntry {
            screen: Some("Écran pub H50".into()),
            note: Some("PUB50".into()),
            ..scheduling_mapping::to_playlist_entry(row)
        };
        s.store.shared().insert(next + i, line);
    }
    let one = db.query::<LogHourRow>().filter("`Id` = ?", params![screen.id]);
    one.update("`State` = 1", params![]).await.unwrap();
    s.run(&mut sim, y() + min(8)).await;

    let spots: Vec<DateTime> = sim
        .events()
        .iter()
        .filter(|e| e.kind == EntryEventKind::Started && e.entry.screen.as_deref() == Some("Écran pub H50"))
        .map(|e| e.at_utc)
        .collect();
    assert_eq!(spots.len(), 4);
    assert_near(spots[0], y() + sec(200), 100, "l'écran passe après l'émission, en entier");
    assert_resumed(&s, &sim, y(), resume_at, 100).await;
    assert!(sim.events().iter().all(|e| e.kind != EntryEventKind::Cut));
    assert_eq!(sim.silent_blocks, []);
}

/// Marque trois lignes de Y autour du rang `k` comme les copies d'un ecran integre.
async fn integrate_screen(s: &Setup, rows: &[LogEntryRow]) -> i32 {
    let list_id = s.add_list("PUB00", "Écran pub H00", 0).await;
    for r in rows {
        let screen = "`ScreenListId` = ?, `ScreenName` = 'Écran pub H00'";
        s.update_row(r.id, screen, params![list_id]).await;
    }
    list_id
}

#[tokio::test]
async fn a_resume_falling_inside_an_integrated_screen_plays_the_whole_screen_from_its_opening() {
    // Emission de 64:15 : fin a +68:20, au milieu de l'heure suivante, la ou l'ecran integre est pose.
    let mut s = Setup::new(Day {
        show_ms: REAL_SHOW_MS + 300_000,
        ..Default::default()
    })
    .await;
    let resume_at = y() + sec(500);
    let rows = s.rows(y()).await;
    let k = planned_index(&rows, resume_at);
    assert!(k > 1);
    // L'ecran integre couvre la ligne d'avant la reprise, la ligne prevue a la reprise et la suivante.
    integrate_screen(&s, &rows[k - 1..=k + 1]).await;
    let mut sim = air_from(&s, h(), Duration::ZERO).await;
    s.run(&mut sim, y() + min(20)).await;

    let opening = s.start_of_row(&sim, rows[k - 1].id).await.unwrap();
    assert_near(opening, resume_at, 100, "l'écran repasse depuis son ouverture");
    assert!(s.start_of_row(&sim, rows[k].id).await.is_some());
    assert!(s.start_of_row(&sim, rows[k + 1].id).await.is_some());
    assert!(s.rows(y()).await[..k - 1].iter().all(|r| r.state == 3));
    assert_eq!(sim.silent_blocks, []);
}

#[tokio::test]
async fn an_ordinary_hour_is_never_touched_by_the_guard() {
    let day = Day {
        free: false,
        ..Default::default()
    };
    let (mut s, mut sim) = aired(day, h() + min(50)).await;
    sim.engine.play_next();
    s.run(&mut sim, y() + min(2)).await;
    assert_eq!(s.guard_changes, 0, "aucune heure libre : la garde ne fait rien");
    let top = &s.lines(y())[0];
    assert_eq!(top.timing, EntryTiming::Hard);
    assert_near(sim.start_of(top.id).unwrap(), y(), 50, "le top");
    assert!(s.rows(y()).await.iter().all(|r| r.state == 1));
}

/// Lignes en attente de l'heure suivante et la ligne ajoutee a la main, dans l'ordre de la playlist.
fn next_hour_order(s: &Setup, manual: i64) -> Vec<i64> {
    let list = s.store.list();
    let mine = list
        .iter()
        .filter(|e| e.is_pending() && (e.log_hour_utc == Some(y()) || e.id == manual));
    mine.map(|e| e.id).collect()
}

#[tokio::test]
async fn operator_edits_of_the_next_hour_survive_the_guard_and_a_later_realign() {
    let (mut s, mut sim) = aired(Day::default(), h() + min(50)).await;
    let coming = s.coming(y());
    assert!(coming.len() > 8);
    let rows_before = s.rows(y()).await;
    let playlist = s.store.shared();

    // Pendant l'emission, l'operateur retire une ligne de l'heure suivante, en deplace une autre plus haut et insere un jingle entre deux lignes.
    let removed = coming[2..]
        .iter()
        .find(|e| coming.iter().filter(|x| x.title == e.title).count() == 1)
        .unwrap();
    playlist.remove(removed.id);
    s.run(&mut sim, h() + min(51)).await;
    let moved = coming[6].id;
    playlist.move_to(moved, s.index_of(coming[1].id));
    s.run(&mut sim, h() + min(52)).await;
    let media = &s.media("`Kind` = 1 AND `Title` <> 'Jingle 0'").await[0];
    let jingle = PlaylistStore::from_media(media, EntryTiming::Normal, None);
    let jingle = playlist.insert(s.index_of(coming[4].id), jingle).id();
    s.run(&mut sim, h() + min(53)).await;

    let mut expected: Vec<i64> = coming.iter().map(|e| e.id).filter(|id| *id != removed.id && *id != moved).collect();
    let mut insert_before = |anchor: i64, id: i64| {
        let place = expected.iter().position(|e| *e == anchor).unwrap();
        expected.insert(place, id);
    };
    insert_before(coming[1].id, moved);
    insert_before(coming[4].id, jingle);
    assert_eq!(
        next_hour_order(&s, jingle),
        expected,
        "la garde ne défait rien : ligne retirée absente, ligne déplacée et jingle ajouté à leur place"
    );

    // Puis la fin de l'heure libre recule (trois minutes de pause) : la garde recale l'heure, sans reprendre ce que l'operateur a fait.
    sim.engine.pause();
    s.run(&mut sim, h() + min(56)).await;
    sim.engine.resume_paused();
    s.run(&mut sim, h() + min(57)).await;
    let after = next_hour_order(&s, jingle);
    let (kept, gone): (Vec<i64>, Vec<i64>) = expected.iter().partition(|id| after.contains(id));
    assert_eq!(
        after, kept,
        "même ordre, seules des lignes prévues avant la nouvelle reprise sont retirées"
    );
    assert!(after.contains(&jingle) && after.contains(&moved) && !after.contains(&removed.id));
    assert!(
        !gone.is_empty(),
        "la reprise a reculé : des lignes de début d'heure ne passent plus"
    );
    assert!(
        s.lines(y()).iter().all(|e| e.title != removed.title),
        "une ligne retirée par l'opérateur ne revient jamais"
    );
    let rows = s.rows(y()).await;
    let row_of = |id: i64| {
        let before = rows_before.iter().find(|r| r.playlist_entry_id == Some(id)).unwrap();
        rows.iter().find(|r| r.id == before.id).unwrap()
    };
    let skipped = |r: &LogEntryRow| r.note.as_ref().is_some_and(|n| n.starts_with("non diffusé : heure libre"));
    assert!(!skipped(row_of(removed.id)), "elle n'a pas été sautée par l'heure libre");
    for id in gone {
        assert!(row_of(id).state == 3 && skipped(row_of(id)));
    }

    // L'antenne reprend sur la premiere ligne restante, a la fin reelle, sans silence.
    s.run(&mut sim, y() + min(20)).await;
    let end = end_of(&sim, s.show().id);
    assert_eq!(end.kind, EntryEventKind::Ended);
    assert_near(sim.start_of(after[0]).unwrap(), end.at_utc, 100, "la première ligne restante");
    assert!(sim.start_of(jingle).is_some());
    assert_eq!(
        silent_outside(&sim, h() + min(53), h() + min(56) + sec(1)),
        [],
        "seule la pause voulue est muette"
    );
}

// ------------------------------------------------------------------ ecriture du log refusee

/// Tant qu'il est la, la base refuse d'ecrire le log.
async fn refuse_writes(s: &Setup) {
    for table in ["LogHours", "LogEntries"] {
        let trigger =
            format!("CREATE TRIGGER refuse_{table} BEFORE UPDATE ON {table} BEGIN SELECT RAISE(ABORT, 'écriture refusée (test)'); END");
        sql(s.st.db(), &trigger).await;
    }
}

async fn accept_writes(s: &Setup) {
    for table in ["LogHours", "LogEntries"] {
        sql(s.st.db(), &format!("DROP TRIGGER refuse_{table}")).await;
    }
}

/// Essais refuses, d'apres le journal.
fn failed_attempts(journal: &ThreadLines) -> usize {
    journal.lines().iter().filter(|l| l.contains("nouvel essai dans 30 s")).count()
}

#[tokio::test]
async fn a_failed_log_write_leaves_the_playlist_unchanged_is_not_retried_in_a_loop_and_succeeds_later() {
    let (mut s, mut sim) = aired(Day::default(), h() + min(50)).await;
    let before = s.times(y());

    // La base refuse d'ecrire : la pause decale la fin, la garde voudrait recaler l'heure.
    let journal = ThreadLines::start();
    refuse_writes(&s).await;
    pause_three_minutes(&mut s, &mut sim).await;
    s.run(&mut sim, h() + min(54)).await;
    assert_eq!(
        s.times(y()),
        before,
        "base d'abord : une écriture qui échoue ne touche pas à la playlist"
    );
    let attempts = failed_attempts(&journal);
    assert!(
        (1..=3).contains(&attempts),
        "un essai, puis pas avant 30 s : jamais à chaque tour ({attempts})"
    );

    // La base revient : le recalage passe, l'heure reprend a la fin reelle sur la ligne prevue, sans doublon.
    accept_writes(&s).await;
    s.run(&mut sim, y() + min(10)).await;
    let end = end_of(&sim, s.show().id);
    assert_eq!(end.kind, EntryEventKind::Ended);
    assert_resumed(&s, &sim, y(), end.at_utc, 100).await;
    let rows = s.rows(y()).await;
    assert!(starts_before(&rows, end.at_utc).iter().all(|r| r.state == 3));
    let linked: Vec<i64> = rows.iter().filter(|r| r.state == 1).map(|r| r.playlist_entry_id.unwrap()).collect();
    let lines: HashSet<i64> = s.lines(y()).iter().map(|e| e.id).collect();
    assert_eq!(linked.iter().copied().collect::<HashSet<_>>(), lines);
    assert_eq!(linked.len(), s.lines(y()).len(), "aucune ligne en double dans la playlist");
    assert_eq!(silent_outside(&sim, h() + min(50), h() + min(53) + sec(1)), []);
}

#[tokio::test]
async fn a_failed_log_write_after_an_early_start_brings_nothing_back_until_the_base_writes_again() {
    let (mut s, mut sim) = aired(Day::default(), h() + min(50)).await;
    let lines = s.lines(y()).len();
    let journal = ThreadLines::start();
    refuse_writes(&s).await;
    sim.engine.play_next(); // l'emission s'arrete a H:50 : l'heure suivante part tot, ses lignes sautees devraient revenir
    s.run(&mut sim, h() + min(51)).await;
    assert_eq!(s.lines(y()).len(), lines, "rien n'est remis tant que le log n'est pas écrit");
    let attempts = failed_attempts(&journal);
    assert!((1..=3).contains(&attempts), "{attempts} essais");

    accept_writes(&s).await;
    s.run(&mut sim, z() + sec(30)).await;
    let rows = s.rows(y()).await;
    let top = s.start_of_row(&sim, rows[0].id).await.unwrap();
    assert_near(top, y(), 50, "le top revient une fois le log écrit");
    let linked: HashSet<i64> = rows.iter().filter(|r| r.state == 1).filter_map(|r| r.playlist_entry_id).collect();
    assert_eq!(linked.len(), rows.len(), "toutes les lignes, chacune une fois");
    assert!(sim.silent_blocks.iter().all(|t| *t < h() + min(50)));
}

// ------------------------------------------------------------------ porte du chargeur

/// Tient le verrou d'ecriture de la base jusqu'a ce qu'il soit rendu.
async fn hold_writes(s: &Setup) -> RadioDbContext {
    let mut db = s.st.context();
    db.begin_transaction().await.unwrap();
    db
}

/// Un chargement qui garde la porte : il attend d'ecrire l'heure Z.
fn blocked_load(s: &Setup, now: DateTime) -> JoinHandle<usize> {
    let (loader, port, station) = (s.loader.clone(), s.port(), s.st.station_id);
    tokio::spawn(async move { loader.load_due_hours(station, &port, now, min(80)).await.unwrap() })
}

/// La garde rend la main tout de suite.
async fn realign_at_once(s: &Setup, now: DateTime) -> Option<usize> {
    tokio::time::timeout(Duration::from_secs(5), s.realign(now))
        .await
        .expect("la garde attend")
}

#[tokio::test]
async fn without_a_free_hour_the_guard_takes_no_lock_and_sends_no_query() {
    let mut s = Setup::new(Day {
        free: false,
        ..Default::default()
    })
    .await;
    s.load(h() + min(46), min(15)).await;
    assert!(!s.lines(y()).is_empty());

    // Verrou tenu par un chargement : la garde rend la main tout de suite, sans attendre ni rien faire.
    let now = h() + min(50);
    let mut lock = hold_writes(&s).await;
    let load = blocked_load(&s, now);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        realign_at_once(&s, now).await,
        Some(0),
        "sans heure libre : rien, pas même le verrou"
    );
    assert!(!load.is_finished());
    lock.rollback().await;
    load.await.unwrap();

    // Les heures sont lues une fois, puis connues en memoire : aucune requete sans heure libre.
    let commands = Arc::new(AtomicI32::new(0));
    let seen = commands.clone();
    let guard = ReadOnlyCommandGuard::with_observer(move |_| {
        seen.fetch_add(1, Ordering::Relaxed);
    });
    s.loader = LogLoader::new(s.st.db().guarded(guard));
    for _ in 0..20 {
        assert_eq!(s.realign(now).await, Some(0));
    }
    assert_eq!(commands.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn with_a_free_hour_the_guard_never_waits_for_the_loader_lock() {
    let s = Setup::new(Day::default()).await;
    s.load(h(), min(5)).await;
    s.show_on_air(h(), h() + sec(245));
    s.load(h() + min(46), min(15)).await;
    assert!(!s.lines(y()).is_empty());

    let now = h() + min(47);
    let mut lock = hold_writes(&s).await;
    let load = blocked_load(&s, now);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        realign_at_once(&s, now).await,
        None,
        "verrou tenu : la garde repassera, elle n'attend pas depuis la boucle de la station"
    );
    lock.rollback().await;
    load.await.unwrap();
    assert!(s.realign(now).await.is_some(), "verrou rendu : la garde passe");
}

/// La playlist bouge pendant que le recalage ecrit le log : il remet tout comme avant, les heures des ecrans integres comprises (le C# laissait leurs lignes « sautées »
/// alors que leurs copies passaient).
#[tokio::test]
async fn a_realign_given_up_puts_the_rows_of_the_integrated_screens_back() {
    let s = Setup::new(Day::default()).await;
    s.load(h(), min(5)).await;
    s.show_on_air(h(), h().add_ms(SHOW_OFFSET_MS));
    let rows = s.rows(y()).await;
    let k = planned_index(&rows, y() + sec(200));
    let list_id = integrate_screen(&s, &rows[k..k + 1]).await;
    let mut screen = LogHourRow {
        station_id: s.st.station_id,
        log_list_id: list_id,
        hour_start_utc: y(),
        entries: vec![LogEntryRow {
            id: 0,
            log_hour_id: 0,
            kind: ItemKind::Ad,
            position: 0,
            ..rows[k].clone()
        }],
        ..Default::default()
    };
    s.st.context().add(&mut screen).await.unwrap();
    s.load_at_45(h()).await;
    let state = async || {
        let mut db = s.st.context();
        let rows = db.query::<LogEntryRow>().filter("`StationId` = ?", params![s.st.station_id]);
        let rows = rows
            .order_by("`Id`")
            .columns::<(i64, i32, Option<i64>)>("`Id`, `State`, `PlaylistEntryId`");
        rows.await.unwrap()
    };
    let of_screen = async || {
        let id = screen.entries[0].id;
        state().await.into_iter().find(|r| r.0 == id).unwrap()
    };
    let before = state().await;
    let linked = of_screen().await;
    assert!(linked.1 == 1 && linked.2.is_some(), "l'écran est chargé avec l'heure");

    // L'emission finira cinq minutes plus tard : l'ecran ne passe plus. Le recalage attend d'ecrire quand l'operateur retire une ligne.
    s.show_on_air(h(), h().add_ms(SHOW_OFFSET_MS + 300_000));
    let now = h() + min(50);
    let mut lock = hold_writes(&s).await;
    let (loader, port, station) = (s.loader.clone(), s.port(), s.st.station_id);
    let realign = tokio::spawn(async move { loader.realign_after_free_hours(station, &port, now).await.unwrap() });
    tokio::time::sleep(Duration::from_secs(1)).await;
    let last = s.coming(y()).last().unwrap().id;
    s.store.shared().remove(last);
    lock.rollback().await;
    assert_eq!(realign.await.unwrap(), Some(0));
    assert_eq!(state().await, before, "le log est remis comme avant");

    assert!(s.realign(now + sec(1)).await.unwrap() > 0, "la garde repasse");
    assert_eq!(of_screen().await.1, 3, "l'écran ne passe plus");
}

#[tokio::test]
async fn on_the_night_of_the_autumn_clock_change_the_resume_and_its_words_are_right() {
    // 25/10/2026 00:00 UTC = 02:00 heure d'ete ; l'heure suivante, 01:00 UTC, est 02:00 heure d'hiver.
    let hour = DateTime::utc(2026, 10, 25, 0, 0, 0);
    let next = hour + TimeDelta::hours(1);
    let day = Day {
        hour,
        ..Default::default()
    };
    let (s, sim) = aired(day, next + min(8)).await;
    let resume_at = next + sec(200);
    assert_resumed(&s, &sim, next, resume_at, 50).await;
    let note = "non diffusé : heure libre de 02 h jusqu'à 02:03:20";
    assert!(
        starts_before(&s.rows(next).await, resume_at)
            .iter()
            .all(|r| r.state == 3 && r.note.as_ref().unwrap().starts_with(note))
    );
    let message = "Heure libre de 02 h jusqu'à 02:03:20 : l'heure de 02 h reprend à 02:03:20";
    assert!(s.messages().iter().any(|m| m.starts_with(message)));
    assert_eq!(sim.silent_blocks, []);
}
