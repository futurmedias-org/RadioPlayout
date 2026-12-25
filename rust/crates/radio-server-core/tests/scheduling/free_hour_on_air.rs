//! Heure libre deja chargee (`FreeHourOnAirTests`, contrat 1.31), sur le vrai moteur en temps simule :
//! - marquee libre avant son top : l'emission passe en entier, son heure fixe interne ne la coupe plus, l'heure suivante reprend a sa fin ; un redemarrage pendant le
//!   debordement reprend l'emission la ou elle en etait ;
//! - les refus : heure qui part dans moins de 20 s, commencee, heure suivante chargee ; rien ne change.

use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Duration;

use radio_automation::playlist_edit_rules::PlaylistEditContext;
use radio_automation::{EntryEventKind, EntryOrigin, EntryRef, EntryStatus, EntryTiming, PlaylistEntry};
use radio_server_core::scheduling::log_loader::{EditContext, LoadedHourFree, LoaderPlaylist as _};
use radio_server_core::scheduling::scheduling_service::Author;
use radio_server_core::scheduling::{LogLoader, SchedulingError, scheduling_mapping};
use radio_server_data::{ReadOnlyCommandGuard, params};

use crate::air::AirSimulation;
use crate::common::sql;
use crate::free_hour_setup::{Day, REAL_SHOW_MS, Setup, assert_near, at, end_of, h, live, min, planned_at, sec, span, synthetic, y};
use crate::station::SHOW_TITLE;

/// Heure fixe interne posee sur le titre d'ouverture (+00:38).
const INTERNAL_HARD_MS: i32 = 38_000;

fn done(retimed: usize) -> LoadedHourFree {
    LoadedHourFree {
        ok: true,
        refusal: None,
        retimed,
    }
}

/// Heures P (ordinaire), H (l'heure du cas reel, avec une heure fixe interne), Y et Z ; H libre au planning ou non.
async fn prepare(free_at_planning: bool) -> Setup {
    Setup::new(Day {
        before: 1,
        after: 3,
        hard_at_ms: Some(INTERNAL_HARD_MS),
        free: free_at_planning,
        ..Default::default()
    })
    .await
}

/// L'antenne part a P (heure ordinaire), H est chargee vers H-15 min telle quelle, avec son top et son heure fixe interne.
async fn until_hour_loaded(s: &mut Setup) -> AirSimulation {
    let start = h() - min(60);
    s.load(start, min(5)).await;
    let mut sim = s.air(start);
    sim.engine.play_next();
    s.run(&mut sim, h() - min(12)).await;
    assert_eq!(internal_times(s).len(), 1, "chargée ordinaire : son heure fixe interne est là");
    sim
}

/// Lignes de H a venir dans la playlist qui gardent une heure imposee, hors son top.
fn internal_times(s: &Setup) -> Vec<PlaylistEntry> {
    let mut lines = s.coming(h());
    lines.retain(|e| e.timing != EntryTiming::Normal && e.fixed_time_utc != Some(h()));
    lines
}

/// Marque H libre, avec l'horloge et les engagements du moteur.
async fn mark_live(s: &Setup, sim: &AirSimulation) -> LoadedHourFree {
    let (now, context) = live(sim);
    s.mark_loaded(h(), true, &now, Some(&context)).await
}

async fn is_free(s: &Setup) -> bool {
    s.st.hour_row(h()).await.is_free
}

/// L'emission passe en entier jusqu'a +63:20, l'heure suivante reprend sur la ligne prevue a cet instant.
async fn assert_whole_then_resumed(s: &Setup, sim: &AirSimulation) {
    let resume_at = y() + sec(200);
    let end = end_of(sim, s.show().id);
    assert_eq!(end.kind, EntryEventKind::Ended);
    assert_near(end.at_utc, resume_at, 1000, "l'émission passe en entier jusqu'à +63:20");
    let rows = s.rows(y()).await;
    let planned = planned_at(&rows, resume_at);
    let started = s.start_of_row(sim, planned.id).await.unwrap();
    assert_near(started, resume_at, 100, "l'heure suivante reprend sur la ligne prévue à la fin");
    assert!(
        rows.iter().take_while(|r| r.id != planned.id).all(|r| r.state == 3),
        "top et lignes prévues avant la reprise ne passent pas"
    );
    assert_eq!(sim.silent_blocks, []);
}

#[tokio::test]
async fn a_loaded_hour_marked_free_before_its_top_passes_whole_and_the_next_hour_resumes_at_its_end() {
    let mut s = prepare(false).await;
    let mut sim = until_hour_loaded(&mut s).await;
    let (now, context) = live(&sim);
    let port = s.port();
    let marked = s
        .loader
        .set_loaded_hour_free(s.st.station_id, &port, h(), true, &now, Some(&context), Some("test"), Some("poste"));
    assert_eq!(marked.await.unwrap(), done(1), "l'heure fixe interne est retirée, le top reste");
    assert!(is_free(&s).await);
    let mine = s.lines(h());
    assert_eq!(mine[0].timing, EntryTiming::Hard, "l'heure libre part à son top");
    assert!(mine[1..].iter().all(|e| e.timing == EntryTiming::Normal));
    assert!(s.rows(h()).await[1..].iter().all(|r| r.timing == 0), "le log suit");

    s.run(&mut sim, y() + min(10)).await;
    assert_near(
        sim.start_of(mine[0].id).unwrap(),
        h(),
        50,
        "le top de l'heure libre part à son heure",
    );
    assert!(
        !sim.events()
            .iter()
            .any(|e| e.entry.log_hour_utc == Some(h()) && e.kind == EntryEventKind::Cut),
        "rien n'est coupé dans l'heure libre"
    );
    assert_whole_then_resumed(&s, &sim).await;
    let hour = s.st.hour_row(h()).await;
    assert_eq!(hour.edited_by.as_deref(), Some("test"));
    let conflicts = scheduling_mapping::conflicts_from_json(&hour.conflicts_json);
    assert!(
        conflicts
            .iter()
            .any(|c| c.message.starts_with("Passée en heure libre une fois chargée"))
    );
}

#[tokio::test]
async fn a_restart_during_the_overrun_of_a_loaded_hour_marked_free_resumes_the_show_and_the_next_hour_at_its_end() {
    let mut s = prepare(false).await;
    let mut sim = until_hour_loaded(&mut s).await;
    assert!(mark_live(&s, &sim).await.ok);
    s.run(&mut sim, y() + sec(30)).await;
    let show_id = s.show().id;
    assert_eq!(
        sim.engine.current().unwrap().id(),
        show_id,
        "l'émission déborde sur l'heure suivante"
    );
    let stop_at = sim.now();
    assert!(s.store.flush(Duration::from_secs(10)).await);
    drop(sim);

    // Redemarrage 40 s plus tard : playlist relue en base, chargeur qui ne sait rien de l'heure libre, reprise du moteur.
    s.restart().await;
    let mut sim = s.air(stop_at + sec(40));
    sim.engine.resume_after_restart(Some(stop_at), Some(span(1000)), false);
    s.run(&mut sim, y() + min(10)).await;

    let events = sim.events();
    let first = events.iter().find(|e| e.kind == EntryEventKind::Started).unwrap();
    assert_eq!(first.entry.id, show_id, "l'émission reprend à sa position");
    assert!(!events.iter().any(|e| e.entry.id == show_id && e.kind == EntryEventKind::Cut));
    let resume_at = y() + sec(200);
    let started = s.start_of_row(&sim, planned_at(&s.rows(y()).await, resume_at).id).await;
    assert_near(started.unwrap(), resume_at, 100, "l'heure suivante reprend à la fin de l'émission");
    assert!(sim.silent_blocks.iter().all(|t| *t <= stop_at + sec(42)));
}

#[tokio::test]
async fn marking_a_loaded_hour_is_refused_within_20_seconds_of_its_top_once_started_or_when_the_next_hour_is_loaded_and_nothing_changes() {
    let s = prepare(false).await;
    s.load(h() - min(14), min(15)).await;
    let before = s.times(h());
    let first = before[0].0;
    let version = s.st.hour_row(h()).await.version;
    let five_before = at(h() - min(5));

    let soon = s.mark_loaded(h(), true, &at(h() - sec(15)), None).await;
    assert!(!soon.ok);
    assert_eq!(
        soon.refusal.unwrap(),
        "l'heure de 12 h part dans moins de 20 secondes : elle ne peut plus être marquée heure libre."
    );

    s.update_hour(y(), "`State` = 1", params![]).await;
    let next = s.mark_loaded(h(), true, &five_before, None).await;
    assert!(!next.ok);
    assert!(next.refusal.unwrap().starts_with("l'heure qui suit celle de 12 h est déjà chargée"));
    s.update_hour(y(), "`State` = 0", params![]).await;

    let set_first = |status| {
        s.store
            .edit(|list| list.iter().find(|e| e.id() == first).unwrap().set_status(status));
    };
    set_first(EntryStatus::Playing);
    let started = s.mark_loaded(h(), true, &at(h() + sec(5)), None).await;
    assert_eq!(
        started.refusal.unwrap(),
        "l'heure de 12 h a déjà commencé à l'antenne : elle ne peut plus être marquée heure libre."
    );
    set_first(EntryStatus::Queued);

    // Une ligne de l'heure engagee par le moteur (armee pour l'enchainement) : refus aussi.
    let engaged: EditContext = Arc::new(move || PlaylistEditContext {
        now_utc: h() - min(5),
        on_air_remaining: Some(span(300_000)),
        auto_chain: true,
        hard_times_fire: true,
        is_committed: Some(Arc::new(move |id| id == first)),
    });
    let committed = s.mark_loaded(h(), true, &five_before, Some(&engaged)).await;
    assert_eq!(
        committed.refusal.unwrap(),
        "l'heure de 12 h part déjà à l'antenne : elle ne peut plus être marquée heure libre."
    );

    assert!(!is_free(&s).await, "aucun refus n'écrit la marque");
    assert_eq!(s.times(h()), before, "la playlist n'a pas bougé");
    assert_eq!(s.st.hour_row(h()).await.version, version);

    // Puis marquee, et rendue ordinaire avant son top : la marque suit, les heures retirees ne reviennent pas (comme une heure planifiee).
    assert_eq!(s.mark_loaded(h(), true, &five_before, None).await, done(1));
    assert_eq!(
        s.mark_loaded(h(), true, &five_before, None).await,
        done(0),
        "déjà libre : rien n'est écrit"
    );
    assert_eq!(s.mark_loaded(h(), false, &at(h() - min(4)), None).await, done(0));
    assert!(!is_free(&s).await);
    assert!(s.lines(h())[1..].iter().all(|e| e.timing == EntryTiming::Normal));
}

#[tokio::test]
async fn the_next_hour_marked_free_during_the_overrun_passes_whole_right_after_the_show() {
    // H libre au planning ; Y chargee calee a H:45 (top et lignes d'avant la reprise sautes) ; pendant le debordement, l'operateur passe Y en heure libre elle aussi : elle
    // passe en entier, a la suite de l'emission, depuis sa premiere ligne (comme deux heures libres de suite).
    let mut s = prepare(true).await;
    s.load(h(), min(5)).await;
    let mut sim = s.air(h());
    sim.engine.play_next();
    s.run(&mut sim, y() + sec(30)).await;
    assert!(s.rows(y()).await.iter().any(|r| r.state == 3), "Y calée à H:45");
    let (now, context) = live(&sim);
    let marked = s.mark_loaded(y(), true, &now, Some(&context)).await;
    assert!(marked.ok, "{:?}", marked.refusal);
    s.run(&mut sim, y() + min(10)).await;

    let rows = s.rows(y()).await;
    assert!(
        rows.iter().all(|r| r.state == 1),
        "plus rien de Y n'est sauté : elle passe en entier"
    );
    let started = s.start_of_row(&sim, rows[0].id).await.unwrap();
    assert_near(started, y() + sec(200), 100, "sa première ligne part à la fin de l'émission");
    assert!(
        !sim.events()
            .iter()
            .any(|e| e.at_utc > h() + sec(1) && e.kind == EntryEventKind::Cut)
    );
    assert_eq!(sim.silent_blocks, []);
}

// ------------------------------------------------------------------ marquage a moitie applique (relecture du 2026-11-17)

/// Redemarrage entre l'ecriture de la base et celle, differee, de la playlist : la base dit « libre », la playlist garde l'heure fixe interne, le chargeur repart sans
/// memoire. La garde de recalage repare, ou un nouvel essai du geste (`retry`) : il ne repond plus « déjà libre » sans rien faire. L'emission passe en entier.
#[tokio::test]
async fn a_half_applied_mark_after_a_restart_is_repaired_and_nothing_cuts_the_free_hour() {
    for retry in [true, false] {
        let mut s = prepare(false).await;
        let mut sim = until_hour_loaded(&mut s).await;
        s.update_hour(h(), "`IsFree` = 1", params![]).await;
        s.restart_loader();
        if retry {
            assert_eq!(
                mark_live(&s, &sim).await,
                done(1),
                "déjà libre en base : le retrait est appliqué quand même"
            );
            assert!(internal_times(&s).is_empty());
            assert_eq!(mark_live(&s, &sim).await, done(0), "idempotent");
        }
        s.run(&mut sim, y() + min(10)).await;

        assert!(internal_times(&s).is_empty(), "retry {retry}");
        assert!(
            !sim.events()
                .iter()
                .any(|e| e.at_utc > h() + sec(1) && e.entry.log_hour_utc == Some(h()) && e.kind == EntryEventKind::Cut),
            "retry {retry} : l'heure fixe interne ne coupe pas le titre"
        );
        assert_whole_then_resumed(&s, &sim).await;
    }
}

#[tokio::test]
async fn a_failed_restore_leaves_the_base_free_and_a_new_attempt_applies_the_rule_to_the_playlist() {
    let s = prepare(false).await;
    s.load(h() - min(14), min(15)).await;
    let first = s.lines(h())[0].id;
    // La base accepte la marque, puis tombe : sa remise en etat echoue.
    let refuse = "CREATE TRIGGER refuse BEFORE UPDATE ON LogHours WHEN OLD.IsFree = 1 AND NEW.IsFree = 0 BEGIN SELECT RAISE(ABORT, 'écriture refusée (test)'); END";
    sql(s.st.db(), refuse).await;
    // Premier appel (jugement) : rien d'engage ; second (au remplacement, apres l'ecriture de la base) : la premiere ligne vient d'etre engagee.
    let calls = AtomicI32::new(0);
    let context: EditContext = Arc::new(move || {
        let engaged = calls.fetch_add(1, Ordering::Relaxed) >= 1;
        PlaylistEditContext {
            is_committed: Some(Arc::new(move |id| engaged && id == first)),
            ..PlaylistEditContext::idle(h() - min(5))
        }
    });
    let refused = s.mark_loaded(h(), true, &at(h() - min(5)), Some(&context)).await;
    assert!(!refused.ok);
    assert!(refused.refusal.unwrap().starts_with("l'antenne a avancé pendant le geste"));
    assert!(is_free(&s).await, "la remise en état de la base a échoué : la base dit « libre »");
    assert_eq!(internal_times(&s).len(), 1, "la playlist n'a pas suivi");

    sql(s.st.db(), "DROP TRIGGER refuse").await;
    assert_eq!(s.mark_loaded(h(), true, &at(h() - min(4)), None).await, done(1));
    assert!(internal_times(&s).is_empty(), "le nouvel essai applique la règle à la playlist");
    assert_eq!(s.lines(h())[0].timing, EntryTiming::Hard, "son top reste");
}

/// La reparation reconnait le top comme le chargement et le marquage, par la position 0 du log, quelle que soit son heure ou sa place. Une heure libre marquee au planning,
/// avec un top souple, un top a :00:05 ou une ligne deplacee devant son top : la garde ne change rien.
#[tokio::test]
async fn the_guard_never_touches_the_top_of_a_free_hour_marked_at_planning() {
    for kind in ["souple", "05", "deplacee"] {
        let day = Day {
            before: 1,
            after: 3,
            ..Default::default()
        };
        let s = Setup::with_hour(&day, |st| {
            let xml = st.show_hour_xml(REAL_SHOW_MS, None, None);
            match kind {
                "souple" => xml.replacen("timing=\"Hard\"", "timing=\"Soft\"", 1),
                "05" => xml.replace("offsetMs=\"0\"", "offsetMs=\"5000\""),
                _ => xml,
            }
        })
        .await;
        s.load(h() - min(14), min(15)).await;
        if kind == "deplacee" {
            let top = s.index_of(s.lines(h())[0].id);
            s.store.edit(|list| list.swap(top, top + 1)); // la promo passe devant le top
        }
        let before = s.times(h());
        assert!(
            before.iter().any(|e| e.1 != EntryTiming::Normal),
            "{kind} : le top de l'heure libre garde son heure"
        );
        assert_eq!(s.realign(h() - min(10)).await, Some(0), "{kind} : rien à réparer");
        assert_eq!(s.realign(h() - min(5)).await, Some(0), "{kind}");
        assert_eq!(s.times(h()), before, "{kind} : la garde ne change rien");
    }
}

#[tokio::test]
async fn after_a_restart_the_free_hours_already_loaded_are_known_from_the_start_without_a_read_at_event_time() {
    let s = prepare(true).await;
    s.load(h(), min(5)).await;
    s.show_on_air(h(), h() + sec(245));
    let reads = Arc::new(AtomicI32::new(0));
    let seen = reads.clone();
    let guard = ReadOnlyCommandGuard::with_observer(move |_| {
        seen.fetch_add(1, Ordering::Relaxed);
    });
    let restarted = LogLoader::new(s.st.db().guarded(guard)); // redemarrage : memoire vide
    restarted.warm_free_hours(s.st.station_id, &*s.store).await.unwrap();
    assert_eq!(reads.load(Ordering::Relaxed), 1, "une lecture au démarrage");
    let on_air = restarted.free_hour_on_air(s.st.station_id, &*s.store).await.unwrap();
    assert_eq!(on_air, Some(h()));
    assert_eq!(reads.load(Ordering::Relaxed), 1, "aucune lecture au moment d'un événement");
}

#[tokio::test]
async fn the_free_hour_on_air_is_its_playing_line_or_a_line_inserted_after_it_never_a_gap_filler() {
    let s = prepare(true).await;
    s.load(h(), min(5)).await;
    let on_air = async || s.loader.free_hour_on_air(s.st.station_id, &*s.store).await.unwrap();
    assert_eq!(on_air().await, None, "rien à l'antenne");
    s.show_on_air(h(), h() + sec(245));
    assert_eq!(on_air().await, Some(h()), "l'émission de l'heure libre joue");

    let after_the_show = |origin: EntryOrigin| {
        s.store.edit(|list| {
            list.retain(|e| e.id() < 9000);
            let show = list.iter().position(|e| e.title() == SHOW_TITLE).unwrap();
            list[show].set_status(EntryStatus::Played);
            let line = PlaylistEntry {
                id: 9000,
                status: EntryStatus::Playing,
                started_at_utc: Some(y() + sec(200)),
                air_anchor_utc: Some(y() + sec(200)),
                origin,
                ..synthetic("Après l'émission", "x", 30_000)
            };
            list.insert(show + 1, EntryRef::new(line));
        });
    };
    after_the_show(EntryOrigin::Other);
    assert_eq!(on_air().await, Some(h()), "un écran inséré à la suite de l'heure libre la prolonge");
    after_the_show(EntryOrigin::Filler);
    assert_eq!(
        on_air().await,
        None,
        "un bouche-trou : l'heure libre a fini, il comble le trou devant une heure fixe"
    );
}

#[tokio::test]
async fn a_planned_hour_already_loaded_is_refused_by_the_scheduling_service_with_a_dedicated_exception() {
    let s = prepare(false).await;
    s.load(h() - min(14), min(15)).await;
    let refused = s
        .service
        .set_hour_free(s.st.station_id, h(), true, h() - min(10), Author::default());
    let refused = refused.await.unwrap_err();
    assert!(matches!(&refused, SchedulingError::LoadedHourFree(m) if m.contains("déjà chargée dans la playlist d'antenne")));
}
