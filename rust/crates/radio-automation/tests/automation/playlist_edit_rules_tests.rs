//! Gardes de l'edition en direct de la playlist d'antenne (complement ADR-0008 du 2026-11-15) : la regle pure, puis le vrai moteur en simulation deterministe (retrait du suivant arme a
//! 200 ms de son enchainement).

use std::sync::Arc;

use radio_automation::playlist_edit_rules::*;
use radio_automation::*;
use radio_contracts::DateTime;

use crate::common::{OverlaySimulation, assert_contains, at, cues, options, secs, sim_t0, titles};

const ECRAN: Option<&str> = Some("Écran");

fn now() -> DateTime {
    DateTime::utc(2026, 11, 15, 14, 0, 0)
}

fn after(seconds: f64) -> DateTime {
    now().plus(secs(seconds))
}

fn line(title: &str, seconds: i32) -> PlaylistEntry {
    PlaylistEntry {
        title: title.to_owned(),
        artist: "test".to_owned(),
        file_path: format!("/m/{title}.flac"),
        duration_ms: seconds * 1000,
        cues: cues(0, seconds * 1000, None),
        ..Default::default()
    }
}

fn with_status(status: EntryStatus, title: &str, seconds: i32) -> PlaylistEntry {
    PlaylistEntry {
        status,
        ..line(title, seconds)
    }
}

fn playing(title: &str, seconds: i32) -> PlaylistEntry {
    with_status(EntryStatus::Playing, title, seconds)
}

fn loaded(title: &str, seconds: i32) -> PlaylistEntry {
    with_status(EntryStatus::Loaded, title, seconds)
}

fn on_screen(screen: Option<&str>, entry: PlaylistEntry) -> PlaylistEntry {
    PlaylistEntry {
        screen: screen.map(str::to_owned),
        ..entry
    }
}

fn hard(title: &str, seconds: i32, fixed: DateTime) -> PlaylistEntry {
    at(line(title, seconds), EntryTiming::Hard, fixed)
}

fn soft(title: &str, seconds: i32, fixed: DateTime) -> PlaylistEntry {
    at(line(title, seconds), EntryTiming::Soft, fixed)
}

fn build(lines: impl IntoIterator<Item = PlaylistEntry>) -> Playlist {
    let p = Playlist::new();
    p.append_range(lines);
    p
}

/// La derniere ligne de ce titre.
#[track_caller]
fn id(p: &Playlist, title: &str) -> i64 {
    p.snapshot().iter().rfind(|e| e.title == title).expect("ligne presente").id
}

fn ctx(on_air_remaining: Option<f64>, auto_chain: bool, hard_times_fire: bool) -> PlaylistEditContext {
    PlaylistEditContext {
        now_utc: now(),
        on_air_remaining: on_air_remaining.map(secs),
        auto_chain,
        hard_times_fire,
        is_committed: None,
    }
}

/// AUTO, la ligne a l'antenne finit dans `remaining` secondes.
fn auto(remaining: f64) -> PlaylistEditContext {
    ctx(Some(remaining), true, true)
}

fn committed(remaining: f64, id: i64) -> PlaylistEditContext {
    PlaylistEditContext {
        is_committed: Some(Arc::new(move |x| x == id)),
        ..auto(remaining)
    }
}

/// Heures fixes tirees par le moteur (AUTO lance), rien a l'antenne.
fn firing(now_utc: DateTime) -> PlaylistEditContext {
    PlaylistEditContext {
        now_utc,
        ..ctx(None, false, true)
    }
}

fn idle() -> PlaylistEditContext {
    PlaylistEditContext::idle(now())
}

fn refused(p: &Playlist, title: &str, edit: PlaylistEdit, ctx: &PlaylistEditContext) -> Option<String> {
    refused_to(p, title, edit, ctx, 0)
}

fn refused_to(p: &Playlist, title: &str, edit: PlaylistEdit, ctx: &PlaylistEditContext, to: i32) -> Option<String> {
    refusal(&p.snapshot(), id(p, title), edit, ctx, to)
}

use PlaylistEdit::{MakeNext, Move, Remove, Skip};

#[test]
fn removing_the_next_line_is_refused_under_twenty_seconds_and_allowed_before() {
    let p = build([playing("Joue", 180), loaded("Suivant", 180), line("Loin", 180)]);
    assert_eq!(
        refused(&p, "Suivant", Remove, &auto(19.0)).as_deref(),
        Some("« Suivant » part dans moins de 20 secondes : il ne peut plus être retiré.")
    );
    assert_eq!(refused(&p, "Suivant", Remove, &auto(25.0)), None, "Q12 : permis jusqu'à 20 s");
    assert_eq!(
        refused(&p, "Loin", Remove, &auto(1.0)),
        None,
        "non-régression : une ligne lointaine se retire"
    );
    assert_eq!(
        refused(&p, "Suivant", Remove, &ctx(Some(5.0), false, true)),
        None,
        "en ASSIST le suivant ne part pas tout seul : rien ne change"
    );
}

#[test]
fn a_committed_line_is_refused_whatever_the_estimate() {
    let p = build([playing("Joue", 180), loaded("Suivant", 180), line("Loin", 180)]);
    let next = id(&p, "Suivant");
    let ctx = committed(120.0, next);
    assert_eq!(
        refused(&p, "Suivant", Remove, &ctx).as_deref(),
        Some("« Suivant » est déjà en train de partir à l'antenne : il ne peut plus être retiré.")
    );
    assert_contains(refused_to(&p, "Suivant", Move, &ctx, 3).as_deref(), "ne peut plus être déplacé");
    assert_eq!(
        refused(&p, "Loin", MakeNext, &ctx).as_deref(),
        Some("« Suivant » est déjà en train de partir à l'antenne : plus rien ne peut passer avant lui.")
    );
    assert_eq!(
        refused(&p, "Loin", MakeNext, &auto(120.0)),
        None,
        "rien d'engagé, deux minutes devant"
    );
    let already = PlaylistEditVerdict {
        index: 1,
        ..Default::default()
    };
    assert_eq!(
        evaluate(&p.snapshot(), next, MakeNext, &ctx, 0),
        already,
        "déjà en suivant : rien ne bouge, rien à refuser"
    );
}

#[test]
fn in_live_or_assist_without_hard_times_a_top_can_be_played_next() {
    // Production 84ac79b : en ASSIST, « Jouer ensuite » un top puis PLAY NEXT. Le moteur ne tire pas l'heure : sa place ne compte pas.
    let p = build([
        playing("Joue", 180),
        line("A", 180),
        hard("Top", 10, after(1800.0)),
        soft("Souple", 180, after(3600.0)),
    ]);
    let live = ctx(Some(120.0), false, false);
    assert_eq!(refused(&p, "Top", MakeNext, &live), None);
    assert_eq!(refused_to(&p, "Souple", Move, &live, 1), None, "rien n'enchaîne tout seul");
    let firing = ctx(Some(120.0), false, true);
    assert_contains(refused(&p, "Top", MakeNext, &firing).as_deref(), "calé à heure fixe"); // ASSIST qui tire les heures fixes
}

#[test]
fn on_the_real_engine_a_top_is_played_next_when_the_engine_does_not_fire_it() {
    for (mode, hard_times_fire_in_assist) in [(PlayoutMode::Live, true), (PlayoutMode::Assist, false)] {
        let options = AutomationOptions {
            hard_times_fire_in_assist,
            ..options(3)
        };
        let mut sim = OverlaySimulation::with(mode, options);
        sim.add(OverlaySimulation::item("A", 20.0, 0.5));
        sim.add(OverlaySimulation::item("B", 20.0, 0.5));
        let top = OverlaySimulation::item("Top", 5.0, 0.3);
        let top = sim.add(at(top, EntryTiming::Hard, sim_t0().plus(secs(1800.0)))).id();
        sim.engine.play_next();
        sim.run(2.0);
        let v = apply(&sim.playlist, top, MakeNext, &sim.engine.edit_context(), 0);
        assert!(v.allowed(), "{v:?}");
        assert_eq!(titles(&sim.playlist), ["A", "Top", "B"]);
        sim.engine.play_next();
        sim.run(1.0);
        assert!(sim.engine.has(EntryEventKind::Started, top), "PLAY NEXT lance le top");
    }
}

#[test]
fn moving_a_hard_or_soft_line_is_refused_when_the_engine_fires_or_chains_it() {
    let p = build([
        line("A", 180),
        hard("Fixe", 180, after(3600.0)),
        soft("Souple", 180, after(7200.0)),
        line("B", 180),
    ]);
    let ctx = ctx(None, true, true);
    assert_eq!(
        refused_to(&p, "Fixe", Move, &ctx, 3).as_deref(),
        Some("« Fixe » est calé à heure fixe : c'est son heure qui décide de sa place, il ne se déplace pas.")
    );
    assert_contains(refused(&p, "Souple", MakeNext, &ctx).as_deref(), "calé à heure souple");
    assert_eq!(
        refused(&p, "Fixe", Remove, &ctx),
        None,
        "le retrait d'une heure fixe lointaine reste permis"
    );
    assert_eq!(refused_to(&p, "B", Move, &ctx, 0), None);
}

#[test]
fn a_move_into_the_middle_of_a_screen_is_snapped_to_its_edge() {
    const H15: Option<&str> = Some("Écran pub H15");
    // 0 A, 1 Spot1, 2 Spot2, 3 Spot3, 4 B, 5 C (ecran « Écran pub H15 » = 1..3)
    let spot = |title: &str| on_screen(H15, line(title, 30));
    let p = build([
        line("A", 180),
        spot("Spot1"),
        spot("Spot2"),
        spot("Spot3"),
        line("B", 180),
        line("C", 180),
    ]);
    let judge = |title: &str, to| evaluate(&p.snapshot(), id(&p, title), Move, &idle(), to);

    // C remonte entre Spot1 et Spot2 : ramene avant l'ecran.
    let up = judge("C", 2);
    assert!(up.allowed());
    assert_eq!(up.snapped.as_deref(), H15);
    assert!(p.move_to(id(&p, "C"), up.index as usize));
    assert_eq!(titles(&p), ["A", "C", "Spot1", "Spot2", "Spot3", "B"]);

    // A descend entre Spot2 et Spot3 : ramene apres l'ecran.
    let down = judge("A", 3);
    assert_eq!(down.snapped.as_deref(), H15);
    assert!(p.move_to(id(&p, "A"), down.index as usize));
    assert_eq!(titles(&p), ["C", "Spot1", "Spot2", "Spot3", "A", "B"]);

    // Un spot se reordonne dans son propre ecran ; au bord de l'ecran, rien n'est recale.
    let inside = judge("Spot3", 2);
    assert_eq!((inside.allowed(), inside.index, inside.snapped), (true, 2, None));
    let edge = judge("B", 1);
    assert_eq!((edge.index, edge.snapped), (1, None));
}

#[test]
fn an_upward_snap_never_lands_before_what_has_already_played() {
    // L'ecran est commence : Spot1 joue. Remonter C dans l'ecran le place apres lui, pas avant la ligne a l'antenne.
    let p = build([
        on_screen(ECRAN, playing("Spot1", 30)),
        on_screen(ECRAN, line("Spot2", 30)),
        line("B", 180),
        line("C", 180),
    ]);
    let v = evaluate(&p.snapshot(), id(&p, "C"), MakeNext, &idle(), 0);
    assert_eq!((v.allowed(), v.index, v.snapped.as_deref()), (true, 2, ECRAN));
    p.move_to(id(&p, "C"), 2);
    assert_eq!(titles(&p), ["Spot1", "Spot2", "C", "B"]);
}

#[test]
fn nothing_slips_in_just_before_an_imminent_hard_time() {
    let p = build([line("A", 180), hard("Top", 10, after(40.0)), line("B", 180), line("C", 180)]);
    assert_eq!(
        refused_to(&p, "C", Move, &firing(now()), 1).as_deref(),
        Some("L'heure fixe « Top » part dans moins de 45 secondes : plus rien ne peut se glisser juste avant elle.")
    );
    assert_eq!(
        refused_to(&p, "C", Move, &firing(now()), 2),
        None,
        "juste après l'heure fixe, c'est permis"
    );
    assert_eq!(
        refused_to(&p, "C", Move, &firing(after(-60.0)), 1),
        None,
        "à 100 s de l'heure fixe, la place est encore libre"
    );
    assert_eq!(
        refused_to(&p, "C", Move, &idle(), 1),
        None,
        "le moteur ne tire pas les heures fixes (LIVE, ou AUTO pas encore lancée)"
    );
}

/// Faux : LIVE, ou AUTO pas encore lancee, les heures fixes ne sont pas tirees. Vrai : elles le sont, mais celle-ci est depassee bien au-dela de sa duree, le moteur la saute.
#[test]
fn a_hard_line_long_past_its_time_blocks_nothing() {
    for fire in [false, true] {
        // Flash de 14:00 encore en attente a 14:10.
        let p = build([
            playing("Joue", 600),
            hard("Flash", 60, after(-600.0)),
            line("B", 180),
            line("C", 180),
        ]);
        let ctx = ctx(Some(300.0), fire, fire);
        assert_eq!(refused(&p, "Flash", Remove, &ctx), None);
        assert_eq!(refused_to(&p, "C", Move, &ctx, 1), None, "la ligne passe devant le flash dépassé");
        assert_eq!(refused(&p, "C", MakeNext, &ctx), None);
        assert_eq!(refused(&p, "B", Remove, &ctx), None);
    }
}

#[test]
fn a_hard_line_just_due_stays_protected_while_the_engine_will_still_fire_it() {
    let p = build([playing("Joue", 600), hard("Flash", 60, after(-5.0)), line("B", 180)]);
    assert_eq!(
        refused(&p, "Flash", Remove, &auto(300.0)).as_deref(),
        Some("« Flash » part dans moins de 20 secondes : il ne peut plus être retiré."),
        "5 s de retard sur 60 s de durée : il part"
    );
}

#[test]
fn a_command_line_takes_no_air_and_does_not_restart_the_estimate() {
    // A finit dans 60 s, B dure 180 s : X part dans 240 s. Une commande a heure fixe dans 10 s ne recale pas la suite, ne fait pas barriere.
    let command = at(
        PlaylistEntry::command_entry("Fade 1", Some("Commande")),
        EntryTiming::Hard,
        after(10.0),
    );
    let p = build([playing("A", 300), line("B", 180), command, line("X", 180), line("Y", 180)]);
    let ctx = auto(60.0);
    assert_eq!(
        refused(&p, "X", Remove, &ctx),
        None,
        "X part dans 240 s, pas à l'heure de la commande"
    );
    assert_eq!(
        refused_to(&p, "Y", Move, &ctx, 2),
        None,
        "glisser devant une commande à heure fixe est permis"
    );
    assert_eq!(refused(&p, "Commande", Remove, &ctx), None, "une commande ne prend pas l'antenne");
}

#[test]
fn skipping_the_next_follows_the_removal_guard() {
    let p = build([playing("Joue", 180), loaded("Suivant", 180)]);
    assert_eq!(
        refused(&p, "Suivant", Skip, &auto(10.0)).as_deref(),
        Some("« Suivant » part dans moins de 20 secondes : il ne peut plus être sauté.")
    );
    assert_eq!(refused(&p, "Suivant", Skip, &auto(30.0)), None);
    assert!(apply(&p, id(&p, "Suivant"), Skip, &auto(30.0), 0).allowed());
    assert_eq!(p.snapshot().len(), 2, "Skip est seulement jugé : le saut passe par le moteur");
}

#[test]
fn apply_judges_and_edits_under_the_playlist_lock() {
    let spot = |title: &str| on_screen(ECRAN, line(title, 30));
    let p = build([line("A", 180), spot("Spot1"), spot("Spot2"), line("B", 180)]);
    let version = p.version();
    let v = apply(&p, id(&p, "B"), Move, &idle(), 2);
    assert_eq!((v.allowed(), v.index, v.snapped.as_deref()), (true, 1, ECRAN));
    assert_eq!(titles(&p), ["A", "B", "Spot1", "Spot2"]);
    assert!(p.version() > version);
    assert_eq!(apply(&p, 999, Remove, &idle(), 0).refusal.as_deref(), Some(GONE));
    assert!(apply(&p, id(&p, "A"), Remove, &idle(), 0).allowed());
    assert_eq!(titles(&p), ["B", "Spot1", "Spot2"]);
}

// ------------------------------------------------------------------ vrai moteur, temps simule

/// A (30 s) a l'antenne, B (5 s) arme derriere lui, C (5 s) ensuite. A l'instant donne, on demande le retrait de B par la meme voie que la telecommande (jugement et retrait sous le
/// verrou). Accepte : B ne part jamais, C enchaine a 30 s. Refuse : B part a 30 s. Dans les deux cas, aucun silence.
#[test]
fn removing_the_armed_next_is_refused_close_to_its_segue_and_never_leaves_a_silence_or_a_removed_title_on_air() {
    let cases = [
        (5.0, true),
        (9.5, true),    // 20,5 s avant l'enchainement
        (10.5, false),  // 19,5 s
        (29.8, false),  // 200 ms : engage
        (29.98, false), // 20 ms
    ];
    for (at_seconds, accepted) in cases {
        let mut sim = OverlaySimulation::auto();
        sim.add(OverlaySimulation::item("A", 30.0, 0.5));
        let b = sim.add(OverlaySimulation::item("B", 5.0, 0.3)).id();
        let c = sim.add(OverlaySimulation::item("C", 5.0, 0.2)).id();
        sim.engine.play_next();
        sim.run(at_seconds);

        assert_eq!(sim.get(b).status, EntryStatus::Loaded, "B est préchargé");
        let verdict = apply(&sim.playlist, b, Remove, &sim.engine.edit_context(), 0);
        assert_eq!(verdict.allowed(), accepted, "{at_seconds} s : {verdict:?}");
        if at_seconds >= 29.8 {
            assert!(
                sim.engine.is_committed(b),
                "B est armé derrière A, à moins de 300 ms de l'enchaînement"
            );
            assert_eq!(
                verdict.refusal.as_deref(),
                Some("« B » est déjà en train de partir à l'antenne : il ne peut plus être retiré.")
            );
        } else if !accepted {
            assert_eq!(
                verdict.refusal.as_deref(),
                Some("« B » part dans moins de 20 secondes : il ne peut plus être retiré.")
            );
        }

        sim.run(33.0 - at_seconds);
        let expected = if accepted { c } else { b };
        let started = sim.engine.single(EntryEventKind::Started, expected);
        assert_close!(sim.offset(started.at_utc), 30.0, 0.03, "le suivant part à la fin de A");
        assert!(
            !accepted || !sim.engine.has(EntryEventKind::Started, b),
            "un titre retiré ne part jamais"
        );
        assert!(sim.between(29.0, 32.5).iter().all(|x| *x > 0.1), "aucun silence à l'enchaînement");
        assert_close!(sim.at(30.5), if accepted { 0.2f32 } else { 0.3 }, 1e-4f32, "");
    }
}

#[test]
fn in_auto_with_nothing_on_air_the_next_line_leaves_at_once_and_is_protected() {
    // AUTO lancee, la playlist s'est videe : une ligne ajoutee part au tour suivant.
    let mut sim = OverlaySimulation::auto();
    sim.add(OverlaySimulation::item("A", 1.0, 0.5));
    sim.engine.play_next();
    sim.run(1.5);
    assert!(sim.engine.current().is_none());
    sim.add(OverlaySimulation::item("B", 5.0, 0.3));
    assert_eq!(
        refused(&sim.playlist, "B", Remove, &sim.engine.edit_context()).as_deref(),
        Some("« B » part dans moins de 20 secondes : il ne peut plus être retiré.")
    );
}

#[test]
fn in_live_or_before_the_first_start_a_past_hard_line_blocks_nothing_on_the_real_engine() {
    let flash = || {
        at(
            OverlaySimulation::item("Flash", 60.0, 0.5),
            EntryTiming::Hard,
            sim_t0().plus(secs(-600.0)),
        )
    };
    let mut live = OverlaySimulation::new(PlayoutMode::Live);
    let id = live.add(flash()).id();
    live.run(1.0);
    assert!(
        apply(&live.playlist, id, Remove, &live.engine.edit_context(), 0).allowed(),
        "en LIVE, le moteur ne tire pas les heures fixes"
    );

    let mut waiting = OverlaySimulation::auto();
    waiting.add(flash());
    waiting.add(OverlaySimulation::item("B", 5.0, 0.5));
    waiting.run(1.0);
    let ctx = waiting.engine.edit_context();
    assert_eq!(
        refused(&waiting.playlist, "B", MakeNext, &ctx),
        None,
        "AUTO pas encore lancée : rien ne part tout seul"
    );
    assert_eq!(refused(&waiting.playlist, "Flash", Remove, &ctx), None);
}

#[test]
fn in_assist_the_next_line_is_neither_armed_nor_protected() {
    let mut sim = OverlaySimulation::new(PlayoutMode::Assist);
    sim.add(OverlaySimulation::item("A", 10.0, 0.5));
    let b = sim.add(OverlaySimulation::item("B", 5.0, 0.3)).id();
    sim.engine.play_next();
    sim.run(9.8);
    assert!(!sim.engine.is_committed(b));
    assert_eq!(
        refused(&sim.playlist, "B", Remove, &sim.engine.edit_context()),
        None,
        "en ASSIST, l'animateur lance le suivant lui-même"
    );
}

#[test]
fn in_pause_nothing_chains_so_the_next_line_is_not_protected_by_the_estimate() {
    // Pause en ASSIST puis passage en AUTO : l'antenne reste en pause (REPRENDRE est verrouille en AUTO), rien n'enchaine.
    let mut sim = OverlaySimulation::new(PlayoutMode::Assist);
    sim.add(OverlaySimulation::item("A", 12.0, 0.5));
    sim.add(OverlaySimulation::item("B", 5.0, 0.3));
    sim.engine.play_next();
    sim.run(2.0);
    sim.engine.pause();
    sim.run(0.1);
    sim.engine.set_mode(PlayoutMode::Auto);
    sim.run(0.1);
    assert!(sim.engine.is_paused());
    assert_eq!(
        refused(&sim.playlist, "B", Remove, &sim.engine.edit_context()),
        None,
        "en pause, B ne part pas tout seul"
    );
}

// ------------------------------------------------------------------ insertion (complement ADR-0008 du 2026-11-15, gardes de l'insertion)

#[test]
fn an_insertion_in_front_of_a_committed_or_imminent_line_is_moved_just_after_it() {
    let p = build([playing("Joue", 180), loaded("Suivant", 180), line("Loin", 180)]);
    let judge = |to, ctx: &PlaylistEditContext| {
        let v = evaluate_insert(&p.snapshot(), to, ctx);
        assert!(v.allowed());
        (v.index, v.moved)
    };
    let engaged = "placé après « Suivant », qui est déjà en train de partir à l'antenne".to_owned();
    assert_eq!(judge(1, &committed(120.0, id(&p, "Suivant"))), (2, Some(engaged)));
    let soon = "placé après « Suivant », qui part dans moins de 20 secondes".to_owned();
    assert_eq!(
        judge(0, &auto(10.0)),
        (2, Some(soon)),
        "l'index est d'abord ramené à la première ligne en attente"
    );
    assert_eq!(
        judge(1, &auto(120.0)),
        (1, None),
        "rien ne part dans les 20 s : l'index demandé est gardé"
    );
    assert_eq!(
        judge(3, &auto(10.0)),
        (3, None),
        "non-régression : une insertion lointaine ne bouge pas"
    );
}

#[test]
fn an_insertion_into_the_middle_of_a_screen_goes_after_the_screen_but_its_start_stays_free() {
    const H15: Option<&str> = Some("Écran pub H15");
    // 0 A, 1 Spot1, 2 Spot2, 3 Spot3, 4 B
    let spot = |title: &str| on_screen(H15, line(title, 30));
    let p = build([line("A", 180), spot("Spot1"), spot("Spot2"), spot("Spot3"), line("B", 180)]);
    let inside = evaluate_insert(&p.snapshot(), 2, &idle());
    assert_eq!((inside.index, inside.snapped.as_deref()), (4, H15));
    assert_eq!(
        inside.moved.as_deref(),
        Some("placé après l'écran « Écran pub H15 » : un écran ne se coupe pas")
    );
    let start = evaluate_insert(&p.snapshot(), 1, &idle());
    assert_eq!(
        (start.index, start.moved),
        (1, None),
        "devant un écran pas commencé, l'index ne bouge pas"
    );
    let (_, inserted) = apply_insert(&p, line("X", 60), |_| 3, &idle());
    assert_ne!(inserted.id(), 0);
    assert_eq!(titles(&p), ["A", "Spot1", "Spot2", "Spot3", "X", "B"]);
}

#[test]
fn an_insertion_into_a_started_screen_goes_after_it() {
    let p = build([
        on_screen(ECRAN, playing("Spot1", 30)),
        on_screen(ECRAN, line("Spot2", 30)),
        line("B", 180),
    ]);
    let v = evaluate_insert(&p.snapshot(), 1, &idle());
    assert_eq!(
        (v.index, v.snapped.as_deref()),
        (2, ECRAN),
        "la musique ne tombe jamais entre deux spots"
    );
}

#[test]
fn a_recycled_copy_goes_through_the_insertion_guards() {
    // Recycler = inserer une copie au premier rang a venir : jamais devant le suivant engage, jamais entre deux spots d'un ecran commence.
    let played = || with_status(EntryStatus::Played, "Ancien", 180);
    let p = build([played(), playing("Joue", 180), loaded("Suivant", 180), line("Après", 180)]);
    let copy = p.recycled_copy_of(id(&p, "Ancien")).unwrap();
    assert_eq!(copy.id, 0, "la copie n'est pas encore insérée");
    assert_eq!(p.snapshot().len(), 4);
    let (v, inserted) = apply_insert(&p, copy, |_| 0, &committed(120.0, id(&p, "Suivant")));
    assert_eq!(
        v.moved.as_deref(),
        Some("placé après « Suivant », qui est déjà en train de partir à l'antenne")
    );
    assert_eq!(titles(&p), ["Ancien", "Joue", "Suivant", "Ancien", "Après"]);
    assert_eq!(inserted.note().as_deref(), Some("recyclé"));

    let s = build([
        played(),
        on_screen(ECRAN, playing("Spot1", 30)),
        on_screen(ECRAN, line("Spot2", 30)),
        line("B", 180),
    ]);
    let copy = s.recycled_copy_of(id(&s, "Ancien")).unwrap();
    let (screen, _) = apply_insert(&s, copy, |_| 0, &idle());
    assert_eq!(
        screen.moved.as_deref(),
        Some("placé après l'écran « Écran » : un écran ne se coupe pas")
    );
    assert_eq!(titles(&s), ["Ancien", "Spot1", "Spot2", "Ancien", "B"]);
    assert!(
        s.recycled_copy_of(id(&s, "Spot2")).is_none(),
        "une ligne en attente ne se recycle pas"
    );
}

#[test]
fn a_voice_track_is_refused_where_an_insertion_would_be_moved() {
    // Voix liee a sa voisine (complement ADR-0008 du 2026-11-16) : pas de recalage, un refus avec sa raison.
    let p = build([
        with_status(EntryStatus::Played, "Passé", 180),
        playing("Joue", 180),
        line("B", 180),
        line("C", 180),
        on_screen(ECRAN, line("Spot1", 30)),
        on_screen(ECRAN, line("Spot2", 30)),
        line("D", 180),
    ]);
    let refusal = |title: &str, ctx: &PlaylistEditContext| {
        let index = titles(&p).iter().position(|t| t == title).unwrap();
        bound_insert_refusal(&p.snapshot(), index as i32, ctx)
    };
    assert_eq!(
        refusal("B", &auto(19.0)).as_deref(),
        Some("« B » part dans moins de 20 secondes : plus rien ne peut passer avant lui, le voice track n'est pas posé.")
    );
    assert_eq!(
        refusal("B", &committed(120.0, id(&p, "B"))).as_deref(),
        Some("« B » est déjà en train de partir à l'antenne : plus rien ne peut passer avant lui, le voice track n'est pas posé.")
    );
    assert_eq!(refusal("B", &auto(25.0)), None, "B part dans plus de 20 s");
    assert_eq!(refusal("C", &auto(19.0)), None, "apres la ligne qui part, la voix se pose");
    assert_eq!(
        refusal("Spot2", &idle()).as_deref(),
        Some("Le voice track tomberait au milieu de l'écran « Écran » : un écran ne se coupe pas.")
    );
    assert_eq!(refusal("Spot1", &idle()), None, "devant l'ecran, il ne se coupe pas");
    assert_eq!(
        refusal("Joue", &idle()).as_deref(),
        Some("La ligne voisine est déjà passée : le voice track ne peut plus être posé là.")
    );

    let h = build([playing("Joue", 180), line("A", 180), hard("Top", 10, after(30.0))]);
    assert_eq!(
        bound_insert_refusal(&h.snapshot(), 2, &firing(now())).as_deref(),
        Some("L'heure fixe « Top » part dans moins de 45 secondes : plus rien ne peut se glisser juste avant elle.")
    );
}

#[test]
fn an_insertion_just_before_an_imminent_fired_hard_time_goes_after_it() {
    let p = build([line("A", 180), hard("Top", 10, after(40.0)), line("B", 180)]);
    let v = evaluate_insert(&p.snapshot(), 1, &firing(now()));
    let moved = "placé après l'heure fixe « Top », qui part dans moins de 45 secondes";
    assert_eq!((v.index, v.moved.as_deref()), (2, Some(moved)));
    let index = |ctx| evaluate_insert(&p.snapshot(), 1, &ctx).index;
    assert_eq!(index(idle()), 1, "le moteur ne tire pas l'heure fixe");
    assert_eq!(index(firing(after(-60.0))), 1, "à 100 s de l'heure fixe");
}

/// Vrai moteur : A (30 s) a l'antenne, B (5 s) arme derriere lui. Une insertion au premier rang a venir demandee a 200 ms de l'enchainement est recalee apres B : B part a 30 s, X
/// apres lui, sans silence. Demandee a 5 s, elle reste devant B (B n'est pas encore protege).
#[test]
fn an_insertion_never_jumps_ahead_of_the_armed_next_on_the_real_engine() {
    for (at_seconds, moved_after) in [(29.8, true), (5.0, false)] {
        let mut sim = OverlaySimulation::auto();
        sim.add(OverlaySimulation::item("A", 30.0, 0.5));
        let b = sim.add(OverlaySimulation::item("B", 5.0, 0.3)).id();
        sim.engine.play_next();
        sim.run(at_seconds);
        let first_pending = |list: &[EntryRef]| list.iter().position(EntryRef::is_pending).map_or(-1, |i| i as i32);
        let x = OverlaySimulation::item("X", 5.0, 0.2);
        let (v, x) = apply_insert(&sim.playlist, x, first_pending, &sim.engine.edit_context());
        assert!(v.allowed());
        let moved = "placé après « B », qui est déjà en train de partir à l'antenne";
        assert_eq!(v.moved.as_deref(), moved_after.then_some(moved));

        sim.run(36.0 - at_seconds);
        let (first, second) = if moved_after { (b, x.id()) } else { (x.id(), b) };
        let start_of = |id| sim.offset(sim.engine.single(EntryEventKind::Started, id).at_utc);
        assert_close!(start_of(first), 30.0, 0.03, "");
        assert_close!(start_of(second), 35.0, 0.03, "");
        assert!(sim.between(29.0, 35.5).iter().all(|s| *s > 0.1), "aucun silence");
    }
}
