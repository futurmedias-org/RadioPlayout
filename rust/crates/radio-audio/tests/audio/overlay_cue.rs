//! Voix posee et baisse de son au niveau du player (complement ADR-0014 du 2026-10-01) : declenchement a l'echantillon pres par la position
//! de l'hote, rampes, extinction, `ramp_gain`, contrat temps reel. Le bus est rendu a la main : le test est le thread audio.

use std::sync::Arc;
use std::time::Duration;

use radio_audio::{AudioEngine, AudioEngineOptions, AudioEventKind, MixBus, OverlayCue, Player, PlayerItem, PlayerState, TimeSpan};

use crate::alloc_counter::assert_no_heap_call;
use crate::common::{FMT, LONG, assert_all, engine, near, wait_event};

const BLOCK: usize = 512;

struct Rig {
    engine: AudioEngine,
    bus: Arc<MixBus>,
    mix: Vec<f32>,
}

impl Rig {
    fn new() -> Self {
        let engine = engine(AudioEngineOptions {
            max_buffer_frames: 4096,
            player_ring_seconds: 2,
            ..Default::default()
        });
        let bus = engine.create_bus("test").unwrap();
        Rig {
            engine,
            bus,
            mix: vec![0.0; BLOCK * 2],
        }
    }

    fn render(&mut self, blocks: usize) -> Vec<f32> {
        let mut output = Vec::with_capacity(blocks * BLOCK);
        for _ in 0..blocks {
            self.bus.render(&mut self.mix, BLOCK);
            output.extend(self.mix.iter().step_by(2));
        }
        output
    }

    /// Player sans rien de charge.
    fn empty(&self) -> Arc<Player> {
        self.engine.create_player(&self.bus).unwrap()
    }

    fn ready(&self, path: &str) -> Arc<Player> {
        let player = self.empty();
        load(&player, path);
        player
    }

    /// Hote a 1.0 et voix a 0.5 de 1000 frames.
    fn pair(&self) -> (Arc<Player>, Arc<Player>) {
        (self.ready("const:1:48000"), self.ready("const:0.5:1000"))
    }

    fn sees(&self, kind: AudioEventKind, player: &Player) -> bool {
        wait_event(&self.engine, kind, player.id(), Duration::from_secs(3)).is_some()
    }
}

fn item(path: &str) -> PlayerItem {
    PlayerItem::new(path, TimeSpan::ZERO, None, None, TimeSpan::ZERO)
}

fn load(player: &Player, path: &str) {
    player.load(item(path)).unwrap();
    assert!(player.wait_ready(LONG), "player pret");
}

fn cue(voice: &Arc<Player>, start: i64, frames: i64, gain: f32, down: i32, up: i32) -> Option<Arc<OverlayCue>> {
    Some(Arc::new(OverlayCue::new(Some(voice.clone()), start, frames, gain, down, up, false)))
}

fn duck(start: i64, frames: i64, gain: f32, down: i32, up: i32, release_to_silence: bool) -> Option<Arc<OverlayCue>> {
    Some(Arc::new(OverlayCue::new(None, start, frames, gain, down, up, release_to_silence)))
}

#[test]
fn voice_starts_on_the_exact_frame_and_the_host_is_ducked_around_it() {
    let mut rig = Rig::new();
    let (host, voice) = rig.pair();
    // Voix a la frame 2000 pendant 1000 frames, hote a 0.25 (-12 dB), descente et remontee de 500 frames.
    host.arm_overlay(cue(&voice, 2000, 1000, 0.25, 500, 500));
    host.play().unwrap();

    let output = rig.render(10);

    assert_all(&output[..1500], "rien ne bouge avant le debut de la descente", |v| v == 1.0);
    assert_eq!(output[1500], 1.0, "la rampe en S part de l'unite a la frame exacte");
    assert!(output[1600] < 1.0 && output[1600] > 0.25);
    assert_close!(output[1999], 0.25, 1e-3, "l'hote est en bas juste avant la voix");
    assert_close!(
        output[2000],
        0.75,
        1e-5,
        "la voix (0.5) part a la frame exacte, sur l'hote baisse (0.25)"
    );
    assert_all(&output[2000..3000], "voix sur l'hote baisse", near(0.75, 1e-5));
    assert_close!(output[3000], 0.25, 1e-5, "fin de la voix : la remontee part de la baisse");
    assert!((0.3..=0.95).contains(&output[3250]));
    assert_all(&output[3500..4500], "l'hote est revenu a l'unite", |v| v == 1.0);
    assert!(rig.sees(AudioEventKind::PlayerStarted, &voice));
    assert!(rig.sees(AudioEventKind::PlayerEnded, &voice));
    assert_eq!(host.duck_gain(), 1.0);
}

#[test]
fn voice_created_before_its_host_still_starts_on_the_exact_frame() {
    // La voix est rendue AVANT l'hote dans le bloc : le second passage du bus rattrape son depart, comme pour un segue.
    let mut rig = Rig::new();
    let voice = rig.ready("const:0.5:2000");
    let host = rig.ready("silence:48000");
    host.arm_overlay(cue(&voice, 700, 2000, 1.0, 0, 0));
    host.play().unwrap();

    let output = rig.render(3);
    assert_all(&output[..700], "avant la voix", |v| v == 0.0);
    assert_eq!(output[700], 0.5);
}

#[test]
fn render_path_with_an_overlay_and_ducks_allocates_zero_bytes() {
    let mut rig = Rig::new();
    let (host, voice) = (rig.ready("const:1:96000"), rig.ready("const:0.5:20000"));
    host.arm_overlay(cue(&voice, 10_000, 20_000, 0.25, 4800, 9600));
    host.arm_duck(duck(60_000, 4000, 0.5, 2000, 2000, true));
    host.play().unwrap();

    let Rig { bus, mix, .. } = &mut rig;
    assert_no_heap_call("le thread audio ne doit jamais allouer, voix posee comprise", || {
        // Traverse la descente, la voix, la remontee, la baisse seule et l'extinction.
        for _ in 0..190 {
            bus.render(mix, BLOCK);
        }
        host.ramp_gain(0.5, TimeSpan::from_millis(10)).unwrap();
        for _ in 0..5 {
            bus.render(mix, BLOCK);
        }
    });
    assert_eq!(host.state(), PlayerState::Ended);
}

#[test]
fn duck_only_cue_from_frame_zero_ducks_the_first_sample_and_rises_after_the_hold() {
    // Suivant lance sous un voice track : il part baisse et remonte a la fin de la voix.
    let mut rig = Rig::new();
    let host = rig.ready("const:1:48000");
    host.arm_duck(duck(0, 1500, 0.25, 0, 400, false));
    host.play().unwrap();

    let output = rig.render(5);
    assert_eq!(output[0], 0.25, "baisse deja en place au premier echantillon");
    assert_all(&output[..1500], "tenue", |v| v == 0.25);
    assert!((0.26..=0.99).contains(&output[1700]));
    assert_all(&output[1900..2400], "remonte", |v| v == 1.0);
}

#[test]
fn release_to_silence_ends_the_player_like_a_fade() {
    let mut rig = Rig::new();
    let host = rig.ready("const:1:48000");
    // Precedent sous un voice track : descente avant la voix (frame 1000), tenue 500 frames, extinction en 300 frames.
    host.arm_duck(duck(1000, 500, 0.25, 200, 300, true));
    host.play().unwrap();

    let output = rig.render(6);
    assert_eq!(output[799], 1.0);
    assert_close!(output[1200], 0.25, 1e-5, "tenue sous la voix");
    assert_close!(output[1500], 0.25, 1e-5, "l'extinction part de la baisse");
    assert!(output[1700] < 0.25 && output[1700] > 0.0);
    assert_all(&output[1801..], "eteint puis termine", |v| v == 0.0);
    assert_eq!(host.state(), PlayerState::Ended);
    assert!(
        rig.sees(AudioEventKind::FadeCompleted, &host),
        "la fin compte comme la fin d'un fondu (fin naturelle pour l'automation)"
    );
}

#[test]
fn disarming_before_the_voice_start_prevents_the_voice_and_ramp_gain_restores_the_host() {
    let mut rig = Rig::new();
    let (host, voice) = rig.pair();
    host.arm_overlay(cue(&voice, 2000, 1000, 0.25, 1000, 500));
    host.play().unwrap();
    rig.render(3); // 1536 frames : la descente a commence a 1000
    assert!(host.duck_gain() < 1.0);

    host.arm_overlay(None);
    host.ramp_gain(1.0, FMT.duration_from_frames(256)).unwrap();
    let output = rig.render(6);

    assert_eq!(voice.state(), PlayerState::Ready, "la voix desarmee ne part jamais");
    assert_all(&output[256..], "l'hote est remonte et le reste", |v| v == 1.0);
}

#[test]
fn ramp_gain_moves_the_duck_envelope_and_the_next_start_resets_it() {
    let mut rig = Rig::new();
    let host = rig.ready("const:1:48000");
    host.play().unwrap();
    rig.render(1);
    host.ramp_gain(0.5, FMT.duration_from_frames(512)).unwrap();
    let output = rig.render(2);
    assert_eq!(output[0], 1.0);
    assert!((0.6..=0.9).contains(&output[256]), "mi-parcours de la rampe en S");
    assert_all(&output[512..], "tenue", |v| v == 0.5);

    host.stop().unwrap();
    rig.render(1);
    load(&host, "const:1:48000");
    host.play().unwrap();
    assert_eq!(rig.render(1)[0], 1.0, "la baisse ne survit pas a l'element");
}

#[test]
fn cue_armed_late_shortens_the_descent_to_finish_at_the_voice() {
    let mut rig = Rig::new();
    let (host, voice) = rig.pair();
    host.play().unwrap();
    rig.render(3); // 1536 frames
    host.arm_overlay(cue(&voice, 2000, 1000, 0.25, 1000, 0)); // descente prevue a 1000 : deja passee
    let output = rig.render(2);
    assert_close!(
        output[2000 - 1536 - 1],
        0.25,
        2e-3,
        "la descente raccourcie finit au depart de la voix"
    );
    assert_close!(output[2000 - 1536], 0.75, 1e-5);
}

#[test]
fn unreadable_voice_never_ducks_the_host_whatever_the_delay_of_its_error_event() {
    // CI Linux du 2026-10-30 : l'evenement DecodeError de la voix arrivait apres le debut de la descente. La baisse ne depend que de l'etat
    // de la voix, lu par le thread audio : ici aucun evenement n'est meme lu.
    let mut rig = Rig::new();
    let host = rig.ready("const:1:48000");
    let voice = rig.empty();
    voice.load(item("bad")).unwrap();
    assert!(!voice.wait_ready(LONG), "fichier illisible");
    host.arm_overlay(cue(&voice, 2000, 1000, 0.25, 1000, 500));
    host.play().unwrap();

    assert_all(&rig.render(8), "ni baisse ni voix", |v| v == 1.0);
    assert_eq!(host.duck_gain(), 1.0);
    assert_eq!(voice.state(), PlayerState::Error);
}

#[test]
fn duck_waits_for_a_loading_voice_and_a_voice_not_ready_at_its_start_never_plays() {
    let mut rig = Rig::new();
    let host = rig.ready("const:1:48000");
    let voice = rig.empty();
    voice.load(item("slow:600:1000")).unwrap(); // ouverture bloquee 600 ms (partage reseau lent)
    host.arm_overlay(cue(&voice, 2000, 1000, 0.25, 1000, 500));
    host.play().unwrap();

    let output = rig.render(8); // 4096 frames rendues en quelques millisecondes : la voix charge encore a son depart (frame 2000)
    assert_eq!(voice.state(), PlayerState::Loading);
    assert_all(&output, "pas de baisse tant que la voix n'est pas prete", |v| v == 1.0);
    assert!(voice.wait_ready(LONG));
    assert_all(
        &rig.render(4),
        "prete apres son depart : elle ne part pas decalee, l'hote reste a son niveau",
        |v| v == 1.0,
    );
    assert_eq!(voice.state(), PlayerState::Ready);
}

#[test]
fn voice_ready_during_the_descent_ducks_late_and_still_starts_on_the_exact_frame() {
    let mut rig = Rig::new();
    let host = rig.ready("const:1:48000");
    let voice = rig.empty();
    voice.load(item("slow:400:1000")).unwrap();
    host.arm_overlay(cue(&voice, 3000, 1000, 0.25, 2000, 500)); // descente prevue a la frame 1000
    host.play().unwrap();

    assert_all(&rig.render(3), "1536 frames : la voix charge encore, la baisse l'attend", |v| {
        v == 1.0
    });
    assert!(voice.wait_ready(LONG));
    let output = rig.render(4); // a partir de la frame 1536
    assert_eq!(output[0], 1.0, "la descente part de l'unite, sans saut");
    assert_close!(
        output[3000 - 1536 - 1],
        0.25,
        2e-3,
        "la descente raccourcie finit au depart de la voix"
    );
    assert_close!(output[3000 - 1536], 0.75, 1e-5, "la voix part a la frame exacte");
}

#[test]
fn overlay_cue_from_times_converts_to_frames_and_clamps_the_gain() {
    let ms = TimeSpan::from_millis;
    let cue = OverlayCue::from_times(FMT, None, ms(1500), ms(2000), -12.0, ms(400), ms(800), false);
    assert_eq!(cue.voice_start_frame(), 72_000);
    assert_eq!(cue.voice_frames(), 96_000);
    assert_eq!(cue.duck_start_frame(), 72_000 - 19_200);
    assert_eq!(cue.duck_end_frame(), 168_000);
    assert_close!(cue.duck_gain(), 0.2512, 1e-3);
    let louder = OverlayCue::from_times(FMT, None, ms(0), ms(0), 6.0, ms(0), ms(0), false);
    assert_eq!(louder.duck_gain(), 1.0, "une baisse positive n'existe pas");
}
