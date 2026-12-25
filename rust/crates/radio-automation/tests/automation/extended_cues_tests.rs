//! Marqueurs etendus (contrat 1.1) : boucle, ancre, hook. Les regles pures (`CueRules`) sont testees dans `radio-contracts`.

use radio_audio::analysis::{CueDetection, CueDetector, CueDetectorOptions};
use radio_audio::{PlayerItem, PlayerState, TimeSpan};
use radio_automation::backtiming::{BacktimingOptions, compute};
use radio_automation::*;
use radio_contracts::{CuePointsDto, DateTime, ItemKind};

use crate::common::{Studio, at, cues, item, ms, options, secs, sleep_ms, wait_until};

/// Lignes `PlaylistEntry` du test ; celles de `CueRules` sont dans `radio-contracts`.
#[test]
fn anchor_offset_is_zero_without_anchor_and_measured_from_cue_in() {
    let e = PlaylistEntry {
        duration_ms: 185_000,
        cues: CuePointsDto {
            intro_end_ms: Some(8000),
            outro_start_ms: Some(170_000),
            anchor_ms: Some(3500),
            ..cues(1000, 180_000, 175_000)
        },
        ..Default::default()
    };
    let e = at(e, EntryTiming::Hard, DateTime::utc(2026, 9, 21, 10, 0, 0));
    assert_eq!(e.hard_start_utc(), Some(DateTime::utc(2026, 9, 21, 9, 59, 57).add_ms(500)));
    assert!(
        !e.has_loop(),
        "un titre musical ne boucle jamais, meme avec des marqueurs de boucle"
    );
}

#[test]
fn loop_is_only_effective_for_beds_with_a_coherent_region() {
    let bed = |region: Option<(i32, i32)>| PlaylistEntry {
        kind: ItemKind::Bed,
        duration_ms: 30_000,
        cues: CuePointsDto {
            loop_in_ms: region.map(|r| r.0),
            loop_out_ms: region.map(|r| r.1),
            ..cues(0, 30_000, None)
        },
        ..Default::default()
    };
    assert!(bed(Some((5000, 15_000))).has_loop());
    assert!(!bed(Some((5000, 5050))).has_loop());
    assert!(!bed(None).has_loop());
}

// ------------------------------------------------------------------ le player boucle un tapis entre LoopIn et LoopOut sans jamais se terminer de lui-meme

#[test]
fn looping_item_keeps_playing_past_its_file_length() {
    let studio = Studio::new();
    // Fichier d'1 s ; boucle 200 ms -> 600 ms. Sans boucle il serait termine en ~1 s.
    let player = studio.audio.create_player(&studio.bus).unwrap();
    let mut looped = PlayerItem::new("const:0.5:48000", TimeSpan::ZERO, Some(secs(1.0)), Some(secs(1.0)), TimeSpan::ZERO);
    looped.loop_in = Some(ms(200));
    looped.loop_out = Some(ms(600));
    assert!(looped.has_loop());
    player.load(looped).unwrap();
    assert!(player.wait_ready(secs(2.0)));
    player.play().unwrap();
    sleep_ms(2200);
    assert_eq!(player.state(), PlayerState::Playing, "la boucle ne se termine pas seule");
    assert!(player.position() > ms(1500), "le temps d'antenne depasse la longueur du fichier");
    assert_eq!(player.remaining(), None, "pas de fin connue en boucle");
    assert!(player.peak_left() > 0.4, "le signal continue d'etre rendu");
    player.stop().unwrap();
}

#[test]
fn item_without_loop_still_ends_normally() {
    let studio = Studio::new();
    let player = studio.audio.create_player(&studio.bus).unwrap();
    let plain = PlayerItem::new("const:0.5:24000", TimeSpan::ZERO, Some(ms(500)), Some(ms(500)), TimeSpan::ZERO);
    player.load(plain).unwrap();
    assert!(player.wait_ready(secs(2.0)));
    player.play().unwrap();
    wait_until(|| player.state() == PlayerState::Ended, 3.0, "fin de l'element");
}

// ------------------------------------------------------------------ ancre : l'element d'heure fixe demarre en avance de (ancre - cue-in) pour que l'ancre tombe pile sur l'heure

#[test]
fn hard_time_with_anchor_starts_early_so_the_anchor_lands_on_the_hour() {
    let studio = Studio::new();
    studio.add(6.0);
    let options = AutomationOptions {
        hard_fade: ms(100),
        ..options(3)
    };
    let engine = studio.engine(PlayoutMode::Auto, options);
    engine.start().unwrap();
    engine.play_next();
    wait_until(|| engine.current().is_some(), 3.0, "element long a l'antenne");
    let hard_at = DateTime::utc_now().plus(ms(1500));
    let mut top = at(item("item 1s", 1.0), EntryTiming::Hard, hard_at);
    top.cues.anchor_ms = Some(400); // le "top" est 400 ms apres le debut du fichier
    let top = studio.playlist.append(top).id();
    let started = || Some(studio.get(top)).filter(|e| e.status == EntryStatus::Playing)?.started_at_utc;
    wait_until(|| started().is_some(), 4.0, "l'heure fixe doit demarrer");
    let late = started().unwrap().since(hard_at.minus(ms(400)));
    assert_close!(late.total_milliseconds(), 0.0, 150.0, "depart avance de 400 ms");
}

#[test]
fn backtiming_projects_the_anchored_start_not_the_fixed_time() {
    let now = DateTime::utc(2026, 9, 21, 10, 0, 0);
    let hard_at = now.plus(secs(60.0));
    let first = PlaylistEntry {
        id: 1,
        title: "T1".to_owned(),
        duration_ms: 30_000,
        cues: cues(0, 30_000, 27_000),
        ..Default::default()
    };
    let top = PlaylistEntry {
        id: 2,
        title: "Top".to_owned(),
        duration_ms: 10_000,
        cues: CuePointsDto {
            anchor_ms: Some(5000),
            ..cues(0, 10_000, None)
        },
        ..Default::default()
    };
    let mut list = [first, at(top, EntryTiming::Hard, hard_at)];
    let result = compute(&mut list, now, None, &BacktimingOptions::default());
    assert_eq!(
        list[1].scheduled_at_utc,
        Some(hard_at.minus(secs(5.0))),
        "l'element part 5 s avant l'heure pour que l'ancre tombe dessus"
    );
    let gaps: Vec<_> = result.conflicts.iter().filter(|c| c.kind == ConflictKind::Gap).collect();
    assert_eq!(gaps.len(), 1);
    assert_eq!(gaps[0].amount, secs(28.0), "60 - 27 - 5");
}

// ------------------------------------------------------------------ detection du hook : la fenetre de 10 s la plus energique, hors intro et outro

const RATE: u32 = 48_000;

fn segment(seconds: u32, amplitude: f32) -> Vec<f32> {
    let sine = |n: u32| (std::f64::consts::TAU * 440.0 * f64::from(n) / f64::from(RATE)).sin();
    let frames = (0..RATE * seconds).map(|n| (sine(n) * f64::from(amplitude)) as f32);
    frames.flat_map(|v| [v, v]).collect()
}

fn detect(parts: &[Vec<f32>]) -> CueDetection {
    let mut d = CueDetector::new(RATE, 2, CueDetectorOptions::default());
    for p in parts {
        d.process(p, p.len() / 2);
    }
    d.result()
}

#[test]
fn hook_lands_on_the_loudest_ten_seconds() {
    // 10 s doux, 10 s fort (le refrain), 25 s moyen : le hook doit tomber dans la partie forte.
    let r = detect(&[segment(10, 0.03), segment(10, 0.3), segment(25, 0.1)]);
    let hook_in = r.hook_in_ms.expect("un hook");
    assert!((9000..=12_000).contains(&hook_in), "{hook_in}");
    assert_eq!(r.hook_out_ms.unwrap() - hook_in, 10_000);
    assert_eq!(hook_in % 1000, 0, "aligne sur la seconde");
}

#[test]
fn short_items_get_no_hook() {
    let r = detect(&[segment(20, 0.2)]);
    assert_eq!(r.hook_in_ms, None, "un jingle de 20 s n'a pas d'extrait a proposer");
    assert!(r.cue_out_ms > 19_000);
}
