//! Modele de transition : bornes, derivations, application aux marqueurs de ligne ; puis le player et le moteur qui les appliquent a chaud.

use std::sync::Arc;
use std::time::Instant;

use radio_audio::{FadeCurve, Player, PlayerItem, PlayerState, TimeSpan};
use radio_automation::mix_transition::MixTransition;
use radio_automation::*;
use radio_contracts::CuePointsDto;

use crate::common::{Studio, assert_contains, cues, ms, options, secs, sleep_ms, wait_until};

fn prev() -> CuePointsDto {
    CuePointsDto {
        intro_end_ms: Some(8000),
        outro_start_ms: Some(190_000),
        fade_out_ms: Some(3000),
        gain_db: -1.0,
        ..cues(500, 200_000, 196_000)
    }
}

fn next() -> CuePointsDto {
    CuePointsDto {
        intro_end_ms: Some(6000),
        ..cues(200, 180_000, 176_000)
    }
}

fn mix() -> MixTransition {
    MixTransition::from_cues(&prev(), 200_500, 3000, &next(), 180_400)
}

#[test]
fn from_reads_the_line_cues_and_derives_overlap_and_air_length() {
    let t = mix();
    assert_eq!(
        (t.prev_segue_ms, t.prev_cue_out_ms, t.prev_fade_out_ms, t.next_cue_in_ms),
        (196_000, 200_000, 3000, 200)
    );
    assert_eq!(t.overlap_ms(), 4000);
    assert_eq!(t.prev_air_length_ms(), 195_500);
    assert!(t.fade_ends_before_cue_out());
    assert_eq!(t.preview_start_ms(MixTransition::PREVIEW_LEAD_MS), 186_000);
    assert!(t.validate().is_empty());
    assert_eq!(t.describe(), "chevauchement 4,0 s · fondu sortie 3,0 s · entrée sèche");
}

#[test]
fn handles_are_clamped_and_keep_each_other_coherent() {
    let t = mix();
    assert_eq!(t.with_segue(250_000).prev_segue_ms, 200_000, "jamais apres le cue-out");
    assert_eq!(t.with_segue(0).prev_segue_ms, 500, "jamais avant le cue-in");
    let cut = t.with_prev_cue_out(190_000);
    assert_eq!(cut.prev_cue_out_ms, 190_000);
    assert_eq!(cut.prev_segue_ms, 190_000, "le segue suit le cue-out quand il le depasse");
    assert_eq!(t.with_prev_cue_out(999_999).prev_cue_out_ms, 200_500, "borne au fichier");
    assert_eq!(t.with_prev_fade_out(99_000).prev_fade_out_ms, 30_000);
    assert_eq!(t.with_prev_fade_end(197_500).prev_fade_out_ms, 1500);
    assert_eq!(t.with_next_cue_in(-5).next_cue_in_ms, 0);
    assert_eq!(t.with_next_cue_in(999_999).next_cue_in_ms, 179_990, "avant le cue-out du suivant");
    assert_eq!(t.with_next_fade_end(2700).next_fade_in_ms, 2500);
    assert_eq!(t.shift(-1000).prev_segue_ms, 195_000);
    assert_eq!(t.shift(-1000).overlap_ms(), 5000);
}

#[test]
fn applying_to_lines_touches_only_transition_markers_and_keeps_intro_outro_consistent() {
    let t = mix()
        .with_segue(7000)
        .with_prev_cue_out(150_000)
        .with_next_cue_in(7000)
        .with_next_fade_in(1200);
    let p = t.apply_to_previous(&prev());
    assert_eq!((p.segue_ms, p.cue_out_ms, p.fade_out_ms), (Some(7000), Some(150_000), Some(3000)));
    assert_eq!(p.intro_end_ms, Some(7000), "l'intro ne peut pas depasser le depart du suivant");
    assert_eq!(p.outro_start_ms, Some(150_000), "l'outro ne peut pas depasser le cue-out");
    assert_eq!((p.cue_in_ms, p.gain_db), (500, -1.0), "intacts");
    let n = t.apply_to_next(&next());
    assert_eq!((n.cue_in_ms, n.fade_in_ms), (7000, Some(1200)));
    assert_eq!(n.intro_end_ms, Some(7000), "l'intro ne peut pas preceder le cue-in");
    assert_eq!(n.segue_ms, Some(176_000), "intact");
    let long_intro = CuePointsDto {
        intro_end_ms: Some(9000),
        ..next()
    };
    assert_eq!(t.apply_to_next(&long_intro).intro_end_ms, Some(9000));
    assert_eq!(mix().with_next_fade_in(0).apply_to_next(&next()).fade_in_ms, None);
}

#[test]
fn validation_reports_incoherent_values_and_records_compare_by_value() {
    let t = mix();
    let late = MixTransition {
        prev_segue_ms: 250_000,
        ..t
    }
    .validate();
    assert_eq!(late.iter().filter(|e| e.contains("départ du suivant")).count(), 1);
    let beyond = MixTransition {
        prev_cue_out_ms: 300_000,
        ..t
    }
    .validate();
    assert!(beyond.iter().any(|e| e.contains("dépasse le fichier")));
    let fades = MixTransition {
        next_fade_in_ms: 99_000,
        ..t
    }
    .validate();
    assert!(fades.iter().any(|e| e.contains("fondus")));
    assert_eq!(mix(), t, "egalite par valeur pour detecter les modifications");
    assert_ne!(t.with_segue(195_000), t);
}

// ------------------------------------------------------------------ le player accepte un nouveau segue et un nouveau fondu pendant la lecture

fn player(studio: &Studio, item: PlayerItem) -> Arc<Player> {
    let player = studio.audio.create_player(&studio.bus).unwrap();
    player.load(item).unwrap();
    player
}

fn audio_item(path: &str, cue_out: f64, segue: Option<f64>, fade_ms: i64) -> PlayerItem {
    PlayerItem::new(path, TimeSpan::ZERO, Some(secs(cue_out)), segue.map(secs), ms(fade_ms))
}

#[test]
fn moving_the_segue_while_playing_starts_the_armed_player_at_the_new_point() {
    let studio = Studio::new();
    // A : 3 s, segue prevu a 2,5 s ; B arme.
    let a = player(&studio, audio_item("const:0.5:144000", 3.0, Some(2.5), 200));
    let b = player(&studio, audio_item("const:0.5:96000", 2.0, None, 0));
    assert!(a.wait_ready(secs(3.0)) && b.wait_ready(secs(3.0)));
    a.arm_next(Some(b.clone()));
    a.play().unwrap();
    wait_until(|| a.position() >= ms(300), 3.0, "A avance");
    assert_close!(a.segue_at().unwrap().total_milliseconds(), 2500.0, 1.0, "");

    // Avance du segue a 1,0 s : B doit partir vers 1,0 s de A, pas a 2,5 s.
    a.set_segue(Some(secs(1.0)));
    a.set_fade_out(ms(500));
    assert_close!(a.segue_at().unwrap().total_milliseconds(), 1000.0, 1.0, "");
    wait_until(|| b.state() == PlayerState::Playing, 4.0, "le suivant est parti au nouveau segue");
    let position = a.position();
    assert!(
        position > ms(950) && position < ms(1400),
        "depart vers 1,0 s, bien avant l'ancien segue a 2,5 s : {position:?}"
    );
    a.stop().unwrap();
    b.stop().unwrap();
}

#[test]
fn start_fade_in_applies_to_an_armed_start() {
    let studio = Studio::new();
    let a = player(&studio, audio_item("silence:48000", 1.0, Some(0.2), 0));
    let b = player(&studio, audio_item("const:1:96000", 2.0, None, 0));
    b.set_start_fade_in(ms(600), FadeCurve::Logarithmic);
    assert!(a.wait_ready(secs(3.0)) && b.wait_ready(secs(3.0)));
    a.arm_next(Some(b.clone()));
    a.play().unwrap();
    wait_until(|| b.state() == PlayerState::Playing, 3.0, "B parti");
    sleep_ms(60);
    let early = b.peak_left();
    wait_until(|| b.position() >= ms(900), 4.0, "fondu passe");
    let late = b.peak_left();
    assert!(early < 0.7, "en cours de fondu d'entree : {early}");
    assert!(late > 0.9, "fondu termine : {late}");
    a.stop().unwrap();
    b.stop().unwrap();
}

/// Le moteur applique des marqueurs revises : ligne en attente, ligne prechargee (rechargee), ligne a l'antenne (a chaud).
#[test]
fn update_cues_moves_the_live_segue_and_reloads_a_preloaded_line() {
    let studio = Studio::new();
    let a = studio.add(6.0).snapshot();
    let b = studio.add(6.0).snapshot();
    studio.add(1.0);
    let engine = studio.engine(PlayoutMode::Auto, options(3));
    engine.start().unwrap();
    engine.play_next();
    let on_air = || engine.current_id() == Some(a.id) && engine.current_position() > ms(300);
    wait_until(on_air, 4.0, "A a l'antenne");
    wait_until(|| studio.status(b.id) == EntryStatus::Loaded, 3.0, "B precharge");

    // B precharge : nouveau cue-in -> rechargement (sa duree d'antenne change).
    let later = CuePointsDto {
        cue_in_ms: 3000,
        ..b.cues.clone()
    };
    engine.update_cues(b.id, &later, None).unwrap();
    assert_eq!(studio.get(b.id).cues.cue_in_ms, 3000);

    // A a l'antenne : segue ramene a 1,2 s -> B demarre bien avant les 5,85 s prevues.
    let start = Instant::now();
    let earlier = CuePointsDto {
        segue_ms: Some(1200),
        ..a.cues.clone()
    };
    engine.update_cues(a.id, &earlier, Some(200)).unwrap();
    wait_until(|| engine.current_id() == Some(b.id), 4.0, "B a l'antenne apres le segue a chaud");
    assert!(start.elapsed().as_secs_f64() < 2.5);
    assert!(engine.current_position() < secs(3.0), "B joue depuis peu");

    assert_contains(engine.update_cues(9999, &a.cues, None).err().as_deref(), "introuvable");
    wait_until(|| studio.get(a.id).is_done(), 4.0, "A termine");
    let done = engine.update_cues(a.id, &a.cues, None).err();
    assert_contains(done.as_deref(), "joué"); // une ligne terminee ne se modifie plus
    engine.stop_all();
}
