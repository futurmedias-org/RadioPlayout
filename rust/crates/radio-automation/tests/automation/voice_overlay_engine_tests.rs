//! Voix posee pendant un element et baisse sous un voice track pose avant / apres (complement ADR-0014 du 2026-10-01), rejouees sur le vrai moteur en simulation deterministe : depart a
//! l'heure, baisse, debordement, coupures (stop, fondu, PLAY NEXT, heure fixe), prechargement, reprise, fichier illisible, temps d'antenne, as-run, modifications a chaud.

use radio_audio::{PlayerState, TimeSpan};
use radio_automation::EntryEventKind::{Cut, Ended, Started};
use radio_automation::backtiming::{BacktimingOptions, compute};
use radio_automation::*;
use radio_contracts::{CuePointsDto, ItemKind, VoiceDuckDto, VoiceOverlayDto};

use crate::common::{OverlaySimulation as Sim, assert_contains, at, secs, sim_t0};

const HOST: f32 = 0.5;
const VOICE: f32 = 0.25;

/// Niveau baisse de 12 dB.
fn ducked(level: f32) -> f32 {
    level * 10f32.powf(-12.0 / 20.0)
}

fn hosting(entry: PlaylistEntry, overlay: VoiceOverlayDto) -> PlaylistEntry {
    PlaylistEntry {
        overlay: Some(overlay),
        ..entry
    }
}

/// Hote « A » qui porte une voix.
fn host(seconds: f64, offset_ms: i32, length_ms: i32) -> PlaylistEntry {
    hosting(Sim::item("A", seconds, HOST), Sim::voice(offset_ms, length_ms))
}

fn from_file(path: &str, offset_ms: i32, length_ms: i32) -> VoiceOverlayDto {
    VoiceOverlayDto {
        file_path: path.to_owned(),
        ..Sim::voice(offset_ms, length_ms)
    }
}

/// Voice track pose comme une ligne, segue avant sa fin.
fn voice_track(seconds: f64, segue_ms: i32, duck: Option<VoiceDuckDto>) -> PlaylistEntry {
    let e = Sim::item("VT", seconds, VOICE);
    PlaylistEntry {
        kind: ItemKind::Voicetrack,
        cues: CuePointsDto {
            segue_ms: Some(segue_ms),
            ..e.cues.clone()
        },
        duck,
        ..e
    }
}

fn duck() -> Option<VoiceDuckDto> {
    Some(VoiceDuckDto {
        duck_db: -12.0,
        down_ms: 200,
        up_ms: 200,
    })
}

fn overlay_kinds(sim: &Sim) -> Vec<EntryEventKind> {
    sim.engine.overlay_events().iter().map(|e| e.kind).collect()
}

#[track_caller]
fn assert_level(sim: &Sim, at: f64, expected: f32, tolerance: f32, why: &str) {
    assert_close!(sim.at(at), expected, tolerance, format!("a {at} s : {why}"));
}

#[test]
fn voice_plays_at_its_offset_over_the_ducked_host_and_adds_no_air_time() {
    let mut sim = Sim::auto();
    let a = sim.add(host(4.0, 1500, 1000));
    let b = sim.add(Sim::item("B", 2.0, 0.3)).id();
    sim.engine.play_next();
    sim.run(5.0);

    let both = ducked(HOST) + VOICE;
    let between = |level: f32| level > ducked(HOST) + 0.01 && level < HOST - 0.01;
    assert_level(&sim, 1.0, HOST, 1e-4, "avant la baisse, l'hote seul");
    assert!(between(sim.at(1.4)), "la baisse descend en 200 ms avant la voix");
    assert_level(&sim, 1.5, both, 1e-3, "la voix part a 1,5 s sur l'hote baisse de 12 dB");
    assert_level(&sim, 2.4, both, 1e-3, "");
    assert!(between(sim.at(2.6)), "remontee de 200 ms apres la voix");
    assert_level(&sim, 3.0, HOST, 1e-4, "");
    assert_close!(sim.change_after(1.0, 1e-6), 1.3, 0.002, "la descente commence 200 ms avant la voix");
    let end = sim.change_after(3.0, 1e-6);
    assert_close!(end, 4.0, 0.002, "le suivant part a la fin de l'hote, comme sans voix");
    assert_level(&sim, 4.5, 0.3, 1e-4, "le suivant n'est pas baisse");

    assert_eq!(overlay_kinds(&sim), [Started, Ended]);
    let voices = sim.engine.overlay_events();
    assert_eq!(voices[0].host.id, a.id());
    assert_close!(voices[1].played.total_milliseconds(), 1000.0, 25.0, "");
    assert!(
        sim.engine.events().iter().all(|e| e.entry.kind != ItemKind::Voicetrack),
        "la voix n'est pas une ligne : le titre a l'antenne ne change pas"
    );
    assert!(sim.engine.incidents().is_empty());
    assert_eq!(a.air_length(), secs(4.0), "une voix posee n'ajoute aucun temps d'antenne");
    assert_eq!(sim.get(b).status, EntryStatus::Playing);
}

#[test]
fn voice_longer_than_the_rest_of_its_host_plays_out_and_the_next_is_not_ducked() {
    let mut sim = Sim::auto();
    sim.add(host(2.0, 1500, 1500));
    sim.add(Sim::item("B", 3.0, 0.3));
    sim.engine.play_next();
    sim.run(4.0);

    assert_level(&sim, 1.8, ducked(HOST) + VOICE, 1e-3, "");
    assert_level(
        &sim,
        2.5,
        0.3 + VOICE,
        1e-3,
        "la voix continue seule sur le suivant, qui reste a son niveau",
    );
    assert_level(&sim, 3.2, 0.3, 1e-4, "fin de la voix a 3,0 s");
    assert_eq!(overlay_kinds(&sim), [Started, Ended]);
    let playing = sim.players().into_iter().filter(|p| p.state() == PlayerState::Playing);
    assert!(
        playing.map(|p| p.duck_gain()).all(|g| g == 1.0),
        "aucun player n'est baisse apres la voix"
    );
}

#[test]
fn stopping_the_host_cuts_its_voice_in_300_ms() {
    let mut sim = Sim::new(PlayoutMode::Live);
    let a = sim.add(host(6.0, 1000, 3000)).id();
    sim.engine.play_next();
    sim.run(2.0);
    assert_level(&sim, 1.9, ducked(HOST) + VOICE, 1e-3, "");

    sim.engine.stop_entry(a);
    sim.run(1.0);

    assert!(sim.at(2.1) < VOICE + 1e-3, "l'hote est coupe sec, la voix descend");
    assert_eq!(sim.at(2.45), 0.0, "la voix est eteinte en 300 ms");
    assert_eq!(overlay_kinds(&sim), [Started, Cut]);
    assert!(sim.engine.has(Cut, a));
}

#[test]
fn fading_the_host_before_the_offset_never_starts_the_voice() {
    let mut sim = Sim::new(PlayoutMode::Live);
    let a = sim.add(host(6.0, 1000, 2000)).id();
    sim.engine.play_next();
    sim.run(0.5);
    sim.engine.fade_entry(a, Some(secs(1.5))); // le fondu traverse l'instant de la voix
    sim.run(3.0);

    assert!(
        overlay_kinds(&sim).is_empty(),
        "une voix dont l'hote part en fondu avant elle ne part jamais"
    );
    assert!(sim.between(2.1, 3.5).iter().all(|v| *v == 0.0));
}

#[test]
fn skipping_the_host_before_it_starts_frees_its_preloaded_voice() {
    let mut sim = Sim::auto();
    sim.add(Sim::item("A", 1.0, HOST));
    let voice = Sim::voice(500, 1000);
    let path = voice.file_path.clone();
    let b = sim.add(hosting(Sim::item("B", 3.0, HOST), voice)).id();
    sim.add(Sim::item("C", 2.0, 0.3));
    sim.engine.play_next();
    sim.run(0.4);
    let holds_voice = |p: &std::sync::Arc<radio_audio::Player>| p.current_item().is_some_and(|i| i.path == path);
    assert!(sim.players().iter().any(holds_voice), "la voix est prechargee avec son hote");

    sim.engine.skip_next();
    sim.run(2.5);

    assert!(overlay_kinds(&sim).is_empty());
    assert_eq!(sim.get(b).status, EntryStatus::Skipped);
    assert_level(&sim, 1.5, 0.3, 1e-4, "C passe a la place, sans baisse ni voix");
}

#[test]
fn play_next_during_a_voice_cuts_it_and_starts_the_next_at_full_level() {
    let mut sim = Sim::new(PlayoutMode::Assist);
    sim.add(host(6.0, 1000, 3000));
    sim.add(Sim::item("B", 4.0, 0.3));
    sim.engine.play_next();
    sim.run(2.0);
    sim.engine.play_next();
    sim.run(1.5);

    assert_eq!(overlay_kinds(&sim), [Started, Cut]);
    assert_level(&sim, 3.0, 0.3, 1e-4, "B seul, a son niveau : la voix et l'hote sont partis");
}

#[test]
fn hard_time_cuts_the_voice_with_its_host() {
    let mut sim = Sim::auto();
    sim.add(host(8.0, 1000, 4000));
    sim.add(at(Sim::item("TOP", 3.0, 0.3), EntryTiming::Hard, sim_t0().plus(secs(2.5))));
    sim.engine.play_next();
    sim.run(4.0);

    assert_eq!(overlay_kinds(&sim), [Started, Cut]);
    assert_level(&sim, 2.4, ducked(HOST) + VOICE, 1e-3, "");
    let why = "l'heure fixe seule : l'hote (fondu 200 ms) et la voix (300 ms) sont partis";
    assert_level(&sim, 3.2, 0.3, 1e-4, why);
}

#[test]
fn unreadable_voice_is_reported_and_the_host_plays_without_duck() {
    let mut sim = Sim::auto();
    sim.add(hosting(Sim::item("A", 3.0, HOST), from_file("bad", 1000, 1000)));
    sim.engine.play_next();
    sim.run(2.5);

    assert!(sim.engine.incident_with("fichier", "Voix pendant").is_some());
    let full = sim.between(0.0, 2.5).iter().all(|v| (v - HOST).abs() < 1e-4);
    assert!(full, "l'hote passe a son niveau, sans baisse");
    assert!(overlay_kinds(&sim).is_empty());
}

#[test]
fn voice_not_ready_at_its_start_is_dropped_without_duck_and_reported_when_its_host_ends() {
    // Partage reseau lent : la voix met 800 ms (temps reel) a s'ouvrir, l'antenne simulee passe ses 3 s en quelques millisecondes.
    let mut sim = Sim::auto();
    sim.wait_for_voices = false;
    sim.add(hosting(Sim::item("A", 3.0, HOST), from_file("slow:800:8000", 1000, 1000)));
    sim.add(Sim::item("B", 1.0, 0.3));
    sim.engine.play_next();
    sim.run(3.5);

    let full = sim.between(0.0, 3.0).iter().all(|v| (v - HOST).abs() < 1e-4);
    assert!(full, "ni baisse pour une voix pas prete, ni voix decalee");
    assert_level(&sim, 3.2, 0.3, 1e-4, "le suivant part a l'heure, a son niveau");
    assert!(overlay_kinds(&sim).is_empty());
    let incidents = sim.engine.incidents();
    let reported = incidents
        .iter()
        .filter(|i| i.kind == "fichier" && i.message.contains("Voix pendant"));
    assert_eq!(reported.filter(|i| i.message.contains("pas prête à son départ")).count(), 1);
}

#[test]
fn resuming_past_the_offset_skips_the_voice_and_resuming_before_keeps_it_in_place() {
    let started_ago = |seconds: f64, e| at(e, EntryTiming::Hard, sim_t0().plus(secs(-seconds)));
    // Reprise a +2 s dans un element dont la voix est a 1 s : la voix ne passe pas (incident), l'element joue a son niveau.
    let mut sim = Sim::auto();
    sim.add(started_ago(2.0, host(6.0, 1000, 1000))); // partie il y a 2 s : la reprise se fait a +2 s
    sim.engine.resume_at_current_time(Some(TimeSpan::ZERO), false);
    sim.run(2.0);
    assert!(sim.engine.incident_with("reprise", "Voix pendant").is_some());
    assert!(overlay_kinds(&sim).is_empty());
    assert_level(&sim, 1.0, HOST, 1e-4, "");
    // Reprise a +1 s dans un element dont la voix est a 2,5 s : elle part 1,5 s apres la reprise.
    let mut sim = Sim::auto();
    sim.add(started_ago(1.0, host(6.0, 2500, 1000)));
    sim.engine.resume_at_current_time(Some(TimeSpan::ZERO), false);
    sim.run(3.0);
    assert_level(&sim, 1.6, ducked(HOST) + VOICE, 2e-3, "");
    assert_eq!(overlay_kinds(&sim), [Started, Ended]);
}

#[test]
fn pause_freezes_the_voice_with_its_host() {
    let mut sim = Sim::new(PlayoutMode::Live);
    sim.add(host(6.0, 1000, 2000));
    sim.engine.play_next();
    sim.run(1.5);
    sim.engine.pause();
    sim.run(1.0);
    assert_eq!(sim.at(2.0), 0.0, "en pause, ni l'hote ni la voix ne sortent");
    sim.engine.resume_paused();
    sim.run(0.5);
    let why = "la voix reprend avec son hote, toujours baisse";
    assert_level(&sim, 2.8, ducked(HOST) + VOICE, 2e-3, why);
}

#[test]
fn update_overlay_moves_a_preloaded_voice_and_refuses_too_late_changes() {
    let mut sim = Sim::auto();
    let a = sim.add(Sim::item("A", 1.0, HOST)).id();
    let b = sim.add(Sim::item("B", 4.0, HOST)).id();
    sim.engine.play_next();
    sim.run(0.3);
    // B est prechargee : la voix est posee a chaud, a 1 s dans B (2 s depuis le debut).
    sim.engine.update_overlay(b, Some(&Sim::voice(1000, 500))).unwrap();
    sim.run(0.2);
    sim.engine
        .update_overlay(b, Some(&Sim::voice(2000, 500)))
        .expect("deplacement avant le depart");
    sim.run(2.0);
    assert_level(&sim, 2.2, HOST, 1e-4, "plus de voix a l'ancienne place");

    let refused = |id, offset| sim.engine.update_overlay(id, Some(&Sim::voice(offset, 500))).err();
    assert_contains(refused(b, 500).as_deref(), "Trop tard");
    sim.run(1.0);
    let why = "la voix a sa nouvelle place, le refus n'y a pas touche";
    assert_level(&sim, 3.2, ducked(HOST) + VOICE, 2e-3, why);
    let refused = |id| sim.engine.update_overlay(id, Some(&Sim::voice(100, 500))).err();
    assert_contains(refused(a).as_deref(), "déjà joué");
    let vt = sim.add(voice_track(2.0, 2000, None)).id();
    assert_contains(refused(vt).as_deref(), "ne peut pas porter");
}

#[test]
fn removing_a_voice_while_it_talks_cuts_it_and_the_host_comes_back_up() {
    let mut sim = Sim::new(PlayoutMode::Live);
    let a = sim.add(host(6.0, 1000, 3000)).id();
    sim.engine.play_next();
    sim.run(2.0);
    sim.engine.update_overlay(a, None).unwrap();
    sim.run(1.0);

    assert_level(&sim, 2.6, HOST, 1e-4, "voix coupee, l'hote remonte en 300 ms");
    assert_eq!(overlay_kinds(&sim), [Started, Cut]);
    assert_eq!(sim.get(a).overlay, None);
}

// ------------------------------------------------------------------ voice track pose avant / apres : baisse des voisins

#[test]
fn previous_is_held_ducked_under_a_following_voice_track_then_released_when_the_next_starts() {
    let mut sim = Sim::auto();
    // A : 4 s, enchainement a 2 s (la voix part la), fondu de segue 1 s. VT : 2 s de voix, B lance sous la voix a 1 s. B : 3 s.
    sim.add(Sim::item_with("A", 4.0, HOST, 2000, 1000));
    sim.add(voice_track(2.0, 1000, duck()));
    sim.add(Sim::item("B", 3.0, 0.3));
    sim.engine.play_next();
    sim.run(5.0);

    let both = ducked(HOST) + VOICE;
    assert_level(&sim, 1.7, HOST, 1e-4, "");
    assert_close!(sim.change_after(1.7, 1e-6), 1.8, 0.002, "A descend 200 ms avant la voix");
    let why = "A tenu baisse sous la voix (sans baisse, il aurait fondu en 1 s)";
    assert_level(&sim, 2.5, both, 1e-3, why);
    assert_level(&sim, 2.95, both, 1e-3, "");
    let why = "B part baisse sous la voix, A s'est eteint en 200 ms";
    assert_level(&sim, 3.3, ducked(0.3) + VOICE, 1e-3, why);
    assert_level(&sim, 4.3, 0.3, 1e-4, "fin de la voix a 4 s : B remonte en 200 ms");
    let first_end = sim.engine.events().into_iter().find(|e| e.kind == Ended).unwrap();
    assert_eq!(first_end.entry.title, "A", "A finit en fin naturelle (extinction), pas en coupure");
}

#[test]
fn voice_track_without_duck_keeps_the_previous_fade_and_a_full_level_next() {
    let mut sim = Sim::auto();
    sim.add(Sim::item_with("A", 4.0, HOST, 2000, 1000));
    sim.add(voice_track(2.0, 1000, None));
    sim.add(Sim::item("B", 3.0, 0.3));
    sim.engine.play_next();
    sim.run(4.0);

    assert_level(&sim, 1.9, HOST, 1e-4, "pas de descente avant la voix");
    assert_level(&sim, 2.95, VOICE, 2e-3, "A a fondu en 1 s a son segue, comme avant");
    assert_level(&sim, 3.3, 0.3 + VOICE, 1e-3, "B a son niveau sous la voix");
}

#[test]
fn next_started_by_hand_during_a_ducking_voice_track_is_not_ducked() {
    let mut sim = Sim::auto();
    sim.add(voice_track(3.0, 2500, duck()));
    sim.add(Sim::item("B", 4.0, 0.3));
    sim.engine.play_next();
    sim.run(1.0);
    sim.engine.play_next(); // l'animateur lance B avant le segue du VT
    sim.run(2.0);

    let why = "B a son niveau : la voix a ete coupee, rien ne justifie la baisse";
    assert_level(&sim, 2.5, 0.3, 1e-4, why);
}

// ------------------------------------------------------------------ temps d'antenne et backtiming

#[test]
fn air_time_and_backtiming_ignore_overlays() {
    let long = || Sim::item("A", 180.0, HOST);
    let voiced = || hosting(long(), Sim::voice(170_000, 30_000));
    assert_eq!(voiced().air_length(), long().air_length());

    let plan = |first: PlaylistEntry| {
        let mut list = [first, Sim::item("B", 200.0, HOST), Sim::item("C", 150.0, HOST)];
        compute(&mut list, sim_t0(), None, &BacktimingOptions::default());
        list.map(|e| e.scheduled_at_utc)
    };
    assert_eq!(plan(voiced()), plan(long()));
}
