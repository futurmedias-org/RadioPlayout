//! Tests du contrat temps reel decrit dans Radio.Audio/ARCHITECTURE.md.
//! Le bus est rendu "a la main" (pas de sortie ouverte) : le test est le thread audio.

use std::sync::Arc;
use std::time::{Duration, Instant};

use radio_audio::{
    AudioEngine, AudioEngineOptions, AudioEvent, AudioEventKind, FadeCurve, MixBus, Player, PlayerItem, PlayerState, RenderFault, TimeSpan,
    stopwatch,
};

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

    fn render(&mut self) {
        self.bus.render(&mut self.mix, BLOCK);
    }

    /// Canal gauche de `blocks` blocs.
    fn left(&mut self, blocks: usize) -> Vec<f32> {
        let mut output = Vec::with_capacity(blocks * BLOCK);
        for _ in 0..blocks {
            self.render();
            output.extend(self.mix.iter().step_by(2));
        }
        output
    }

    fn player(&self) -> Arc<Player> {
        self.engine.create_player(&self.bus).unwrap()
    }

    fn event(&self, kind: AudioEventKind, player: &Player) -> Option<AudioEvent> {
        wait_event(&self.engine, kind, player.id(), Duration::from_secs(3))
    }
}

fn item(path: &str) -> PlayerItem {
    PlayerItem::new(path, TimeSpan::ZERO, None, None, TimeSpan::ZERO)
}

fn item_with_segue(path: &str, segue_frame: i64, fade_seconds: f64) -> PlayerItem {
    PlayerItem {
        segue: Some(FMT.duration_from_frames(segue_frame)),
        fade_out_duration: TimeSpan::from_secs_f64(fade_seconds),
        ..item(path)
    }
}

fn load(player: &Player, item: PlayerItem) {
    player.load(item).unwrap();
    assert!(player.wait_ready(LONG), "player pret");
}

// ------------------------------------------------------------------

#[test]
fn render_path_allocates_zero_bytes_including_a_crossfade() {
    let mut rig = Rig::new();
    let (a, b) = (rig.player(), rig.player());
    load(&a, item_with_segue("const:0.5:48000", 24000, 0.25));
    load(&b, item("const:0.25:48000"));
    a.arm_next(Some(b.clone()));
    a.play().unwrap();

    // Sans echauffement, contrairement a la version C# : des le premier bloc, rien.
    // 48000 frames = 94 blocs : traverse le segue (frame 24000), le fade et la fin de A.
    assert_no_heap_call("le thread audio ne doit jamais allouer", || {
        for _ in 0..110 {
            rig.render();
        }
    });
    assert_eq!(rig.bus.stats().callbacks(), 110);
    assert_eq!(a.state(), PlayerState::Ended);
    assert_eq!(b.state(), PlayerState::Playing);
}

/// Propre a Rust : le thread audio lit des objets que le controle remplace ; il ne doit jamais en liberer un, meme s'il en est le dernier
/// lecteur.
#[test]
fn replacing_what_the_audio_thread_reads_never_makes_it_free_anything() {
    let mut rig = Rig::new();
    let (a, b) = (rig.player(), rig.player());
    load(&a, item("const:0.5:96000"));
    load(&b, item("const:0.25:96000"));
    a.play().unwrap();
    for i in 0..50 {
        a.arm_next((i % 2 == 0).then(|| b.clone()));
        a.arm_duck(Some(Arc::new(radio_audio::OverlayCue::new(None, 512 * i, 100, 0.5, 10, 10, false))));
        rig.bus.set_dsp((i % 3 == 0).then(|| {
            Arc::new(radio_audio::DspChain::new([
                Arc::new(radio_audio::mixing::GainStage::new(-1.0)) as _
            ]))
        }));
        assert_no_heap_call("remplacer un objet lu par le rendu", || rig.render());
    }
}

#[test]
fn segue_starts_next_player_on_the_exact_frame() {
    let mut rig = Rig::new();
    let (a, b) = (rig.player(), rig.player());
    // A silencieux, segue a la frame 1000 (au milieu du 2e bloc), B constant a 1.0
    load(&a, item_with_segue("silence:4000", 1000, 0.0));
    load(&b, item("const:1:4000"));
    a.arm_next(Some(b.clone()));
    a.play().unwrap();

    let output = rig.left(4);

    assert_all(&output[..1000], "rien ne doit sortir avant le point de segue", |v| v == 0.0);
    assert_eq!(output[1000], 1.0, "B demarre exactement a la frame de segue");
    assert_all(&output[1000..2000], "B a l'unite", |v| v == 1.0);
    assert_eq!(b.state(), PlayerState::Playing);
}

#[test]
fn segue_when_next_is_before_in_bus_order_is_still_sample_accurate() {
    // B est cree AVANT A : il est rendu avant A dans le bloc. Le second passage du bus doit rattraper le demarrage.
    let mut rig = Rig::new();
    let (b, a) = (rig.player(), rig.player());
    load(&a, item_with_segue("silence:4000", 700, 0.0));
    load(&b, item("const:1:4000"));
    a.arm_next(Some(b.clone()));
    a.play().unwrap();

    let output = rig.left(3);
    assert_all(&output[..700], "avant le segue", |v| v == 0.0);
    assert_eq!(output[700], 1.0);
    assert_eq!(output[699], 0.0);
}

#[test]
fn gapless_segue_at_end_of_item_leaves_no_silent_frame() {
    let mut rig = Rig::new();
    let (a, b) = (rig.player(), rig.player());
    load(
        &a,
        PlayerItem {
            cue_out: Some(FMT.duration_from_frames(2000)),
            ..item_with_segue("const:0.5:2000", 2000, 0.0)
        },
    );
    load(&b, item("const:0.5:2000"));
    a.arm_next(Some(b.clone()));
    a.play().unwrap();

    let output = rig.left(9);

    assert_all(&output[..4000], "A puis B sans trou ni chevauchement", near(0.5, 1e-6));
    assert_all(&output[4000..], "apres B", |v| v == 0.0);
    assert!(rig.event(AudioEventKind::PlayerEnded, &a).is_some());
    assert!(rig.event(AudioEventKind::PlayerEnded, &b).is_some());
}

#[test]
fn fade_out_follows_curve_and_ends_player() {
    let mut rig = Rig::new();
    let a = rig.player();
    load(&a, item("const:1:48000"));
    a.play().unwrap();
    rig.render();
    a.fade_out(FMT.duration_from_frames(1024), FadeCurve::Linear).unwrap();

    let output = rig.left(3);

    assert_close!(output[0], 1.0, 1e-5);
    assert_close!(output[512], 0.5, 2e-3, "mi-parcours d'un fade lineaire de 1024 frames");
    assert!(output[1023] < 0.01);
    assert_all(&output[1024..], "apres le fade le player est termine", |v| v == 0.0);
    assert!(rig.event(AudioEventKind::FadeCompleted, &a).is_some());
    assert_eq!(a.state(), PlayerState::Ended);
}

#[test]
fn corrupted_file_at_open_sets_error_and_emits_event_without_touching_the_bus() {
    let mut rig = Rig::new();
    let (a, b) = (rig.player(), rig.player());
    load(&b, item("const:0.5:48000"));
    b.play().unwrap();
    rig.render();

    a.load(item("bad")).unwrap();
    a.play().unwrap();
    assert!(rig.event(AudioEventKind::DecodeError, &a).is_some());
    // L'evenement part juste avant l'etat.
    let deadline = Instant::now() + Duration::from_secs(5);
    while a.state() != PlayerState::Error && Instant::now() < deadline {
        std::thread::yield_now();
    }
    assert_eq!(a.state(), PlayerState::Error);

    for _ in 0..5 {
        rig.render();
    }
    assert_close!(rig.mix[0], 0.5, 1e-6, "B continue de jouer normalement");
    assert_eq!(b.state(), PlayerState::Playing);
}

#[test]
fn corruption_during_playback_ends_item_and_bus_keeps_running() {
    let mut rig = Rig::new();
    let (a, b) = (rig.player(), rig.player());
    // badread : le decodeur echoue a mi-fichier (frame 200000), au-dela de la capacite du ring (2 s) :
    // l'erreur survient donc pendant la lecture, une fois que le RT a consomme assez de frames.
    load(&a, item("badread:400000"));
    load(&b, item("const:0.5:400000"));
    a.play().unwrap();
    b.play().unwrap();

    let mut error = None;
    for i in 0..600 {
        rig.render();
        assert!(
            rig.mix[0] > 0.49,
            "le bus continue de produire de l'audio pendant toute la sequence"
        );
        if i % 10 == 0 {
            error = wait_event(&rig.engine, AudioEventKind::DecodeError, a.id(), Duration::from_millis(5));
        }
        if error.is_some() {
            break;
        }
    }
    let error = error.or_else(|| wait_event(&rig.engine, AudioEventKind::DecodeError, a.id(), Duration::from_secs(2)));
    assert!(error.is_some());
    // L'evenement part juste avant le changement d'etat : sur une machine chargee, on peut lire l'etat entre les deux.
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while a.state() != PlayerState::Error && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(a.state(), PlayerState::Error);
    for _ in 0..5 {
        rig.render();
    }
    assert_close!(rig.mix[0], 0.5, 1e-6);
    assert_eq!(b.state(), PlayerState::Playing);
}

type RenderHook = Box<dyn Fn() -> Result<(), RenderFault> + Send + Sync>;

/// Un player en panne au milieu du mixage : `hook` echoue, le bus continue avec les autres.
fn a_faulty_player_is_isolated(hook: RenderHook, allocates: bool) {
    let mut rig = Rig::new();
    let (a, b) = (rig.player(), rig.player());
    load(&a, item("const:1:48000"));
    load(&b, item("const:0.5:48000"));
    a.play().unwrap();
    b.play().unwrap();
    rig.render();
    assert_close!(rig.mix[0], 1.5, 1e-6);

    a.set_test_hook_before_render(Some(hook));
    if allocates {
        rig.render();
    } else {
        assert_no_heap_call("une panne annoncee ne coute rien au thread audio", || rig.render());
    }
    assert_close!(rig.mix[0], 0.5, 1e-6, "B continue seul");
    assert_eq!(a.state(), PlayerState::Error);
    assert_eq!(rig.bus.stats().player_faults(), 1);
    assert!(rig.event(AudioEventKind::DecodeError, &a).is_some_and(|e| e.data == -1));

    a.set_test_hook_before_render(None);
    for _ in 0..3 {
        rig.render();
    }
    assert_close!(rig.mix[0], 0.5, 1e-6);

    // Le player n'est pas perdu : un nouveau chargement le remet en service.
    load(&a, item("const:1:48000"));
    a.play().unwrap();
    rig.render();
    assert_close!(rig.mix[0], 1.5, 1e-6);
}

/// La panne prevue : le player rend une `RenderFault`.
#[test]
fn fault_returned_by_a_player_on_the_audio_thread_does_not_stop_the_bus() {
    a_faulty_player_is_isolated(Box::new(|| Err(RenderFault::Failed("bug simule dans le player"))), false);
}

/// La panne imprevue, comme l'exception de la version C# : une panique.
#[test]
fn exception_thrown_by_a_player_on_the_audio_thread_does_not_stop_the_bus() {
    a_faulty_player_is_isolated(Box::new(|| panic!("bug simule dans le player")), true);
}

#[test]
fn play_emits_started_event_carrying_command_latency() {
    let mut rig = Rig::new();
    let a = rig.player();
    load(&a, item("const:1:48000"));
    a.play().unwrap();
    std::thread::sleep(Duration::from_millis(5));
    rig.render();
    let e = rig.event(AudioEventKind::PlayerStarted, &a).expect("evenement de depart");
    let ms = e.data as f64 * 1000.0 / stopwatch::FREQUENCY as f64;
    assert!(
        (4.0..=500.0).contains(&ms),
        "la latence mesuree est le temps entre play() et le rendu : {ms} ms"
    );
}

#[test]
fn stop_is_immediate_and_reload_replaces_item() {
    let mut rig = Rig::new();
    let a = rig.player();
    load(&a, item("const:1:48000"));
    a.play().unwrap();
    rig.render();
    a.stop().unwrap();
    rig.render();
    assert_eq!(rig.mix[0], 0.0);
    assert_eq!(a.state(), PlayerState::Ended);

    load(&a, item("const:0.25:48000"));
    a.play().unwrap();
    rig.render();
    assert_close!(rig.mix[0], 0.25, 1e-6);
    assert_eq!(a.position(), FMT.duration_from_frames(BLOCK as i64));
}

#[test]
fn cue_in_and_cue_out_are_honoured() {
    let mut rig = Rig::new();
    let a = rig.player();
    // ramp : valeur = frame / 1e6. Cue-in a 1000 frames, cue-out a 1000 + 300 frames.
    let at = |frame| FMT.duration_from_frames(frame);
    load(&a, PlayerItem::new("ramp:10000", at(1000), Some(at(1300)), None, TimeSpan::ZERO));
    assert_eq!(a.total_frames(), 300);
    a.play().unwrap();
    rig.render();
    assert_close!(rig.mix[0], 1000.0 / 1e6, 1e-7);
    assert_close!(rig.mix[299 * 2], 1299.0 / 1e6, 1e-7);
    assert_eq!(rig.mix[300 * 2], 0.0, "arret au cue-out");
    assert_eq!(a.state(), PlayerState::Ended);
}

#[test]
fn item_gain_is_applied() {
    let mut rig = Rig::new();
    let a = rig.player();
    load(
        &a,
        PlayerItem {
            gain_db: -6.0206,
            ..item("const:1:48000")
        },
    );
    a.play().unwrap();
    rig.render();
    assert_close!(rig.mix[0], 0.5, 1e-4);
}

/// Propre a Rust : un `load()` pendant le bloc ou l'element precedent se termine. Test de charge ; l'ordre fautif lui-meme, trop rare pour
/// tomber ici a coup sur, est force dans les tests de `players/player.rs`. De grands blocs elargissent la fenetre.
#[test]
fn a_load_during_the_last_block_of_an_item_is_never_lost() {
    use std::sync::atomic::{AtomicBool, Ordering};
    const BIG: usize = 32768;
    let engine = engine(AudioEngineOptions {
        max_buffer_frames: BIG,
        player_ring_seconds: 2,
        ..Default::default()
    });
    let bus = engine.create_bus("test").unwrap();
    let player = engine.create_player(&bus).unwrap();
    let running = AtomicBool::new(true);
    let wait = |done: &dyn Fn() -> bool| {
        let limit = std::time::Instant::now() + Duration::from_secs(2);
        while !done() && std::time::Instant::now() < limit {
            std::hint::spin_loop();
        }
        done()
    };
    let mut lost = Vec::new();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut mix = vec![0.0; BIG * 2];
            while running.load(Ordering::Relaxed) {
                bus.render(&mut mix, BIG);
            }
        });
        for i in 0..500u32 {
            // Deux blocs : le second est le dernier. Le `load()` y tombe apres un delai propre a chaque tour.
            player.load(item("const:0.5:40000")).unwrap();
            player.play().unwrap();
            if !wait(&|| matches!(player.position_frames(), p if p == BIG as i64 || p == 40000)) {
                lost.push((i, player.state(), player.position_frames()));
                break;
            }
            for _ in 0..(i % 150) * 10 {
                std::hint::spin_loop();
            }
            player.load(item("const:0.5:20000")).unwrap();
            player.play().unwrap();
            if !wait(&|| player.state() == PlayerState::Ended && player.position_frames() == 20000) {
                lost.push((i, player.state(), player.position_frames()));
                if lost.len() == 3 {
                    break;
                }
            }
        }
        running.store(false, Ordering::Relaxed);
    });
    assert!(
        lost.is_empty(),
        "elements charges mais jamais joues (tour, etat, position) : {lost:?}"
    );
}
