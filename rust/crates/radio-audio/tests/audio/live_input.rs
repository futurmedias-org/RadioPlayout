//! Entree en direct (micro a l'antenne) melangee par un bus : melange apres les players, rampe d'ouverture et de fermeture, derive d'horloge
//! entre carte d'entree et carte de sortie, sous-remplissage (silence), sortie arretee (blocs perdus, saut de rattrapage), contrat temps reel.
//! Le test est a la fois le thread de capture et le thread du bus : tout est deterministe, rien n'ouvre de peripherique.

use std::f64::consts::PI;
use std::sync::Arc;

use radio_audio::mixing::LiveInputOptions;
use radio_audio::recording::{AudioCaptureCallback, AudioInputSettings, InputChannelMap, VoiceProcessor};
use radio_audio::{
    AudioApi, AudioEngine, AudioEngineOptions, AudioFormat, DspStage, LiveInputSource, MixBus, PlayerItem, RenderFault, TimeSpan,
};

use crate::alloc_counter::assert_no_heap_call;
use crate::common::{FMT, LONG, assert_all, engine, near};

const BLOCK: usize = 480; // 10 ms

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
        let bus = engine.create_bus("AIR").unwrap();
        Rig {
            engine,
            bus,
            mix: vec![0.0; BLOCK * 2],
        }
    }

    fn input(&self, processing: Option<Arc<dyn DspStage>>) -> Arc<LiveInputSource> {
        let input = source(FMT, self.bus.max_buffer_frames(), processing);
        self.bus.add_live_input(input.clone()).unwrap();
        input
    }

    fn play(&self, path: &str) {
        let player = self.engine.create_player(&self.bus).unwrap();
        player
            .load(PlayerItem::new(path, TimeSpan::ZERO, None, None, TimeSpan::ZERO))
            .unwrap();
        assert!(player.wait_ready(LONG));
        player.play().unwrap();
    }

    fn render(&mut self) {
        self.bus.render(&mut self.mix, BLOCK);
    }

    fn left(&self) -> Vec<f32> {
        self.mix.iter().step_by(2).copied().collect()
    }

    /// Un bloc de capture puis un bloc de rendu ; rend le canal gauche du bloc rendu.
    fn step(&mut self, input: &LiveInputSource, value: f32) -> Vec<f32> {
        input.capture(&[value; BLOCK * 2], BLOCK);
        self.render();
        self.left()
    }

    fn steps(&mut self, input: &LiveInputSource, value: f32, count: usize) -> Vec<f32> {
        (0..count).flat_map(|_| self.step(input, value)).collect()
    }

    /// Amorce : l'anneau atteint sa cible, le fondu de reprise est passe ; l'entree tourne a vide (fermee).
    fn prime(&mut self, input: &LiveInputSource, value: f32) {
        self.steps(input, value, 8);
        assert!(input.is_streaming(), "la cible de remplissage est atteinte");
    }
}

fn source(format: AudioFormat, max_render_frames: usize, processing: Option<Arc<dyn DspStage>>) -> Arc<LiveInputSource> {
    Arc::new(LiveInputSource::new("MICRO", format, max_render_frames, LiveInputOptions::default(), processing).unwrap())
}

fn last_block(samples: &[f32]) -> &[f32] {
    &samples[samples.len() - BLOCK..]
}

// ------------------------------------------------------------------ melange

#[test]
fn input_is_added_after_the_players_at_its_on_air_level() {
    let mut rig = Rig::new();
    rig.play("const:0.25:480000");
    let mic = rig.input(None);
    rig.prime(&mic, 0.5);
    assert_all(&rig.left(), "micro ferme : seule la musique sort", near(0.25, 1e-6));

    mic.open();
    rig.steps(&mic, 0.5, 3);
    assert_all(&rig.left(), "musique + micro au niveau 0 dB", near(0.75, 1e-5));

    mic.set_level_db(-6.0206);
    rig.steps(&mic, 0.5, 3);
    assert_all(&rig.left(), "micro a -6 dB : 0,25 ajoute", near(0.5, 1e-4));
    let inputs = rig.bus.live_inputs();
    assert!(matches!(&inputs[..], [only] if Arc::ptr_eq(only, &mic)));

    assert!(rig.bus.remove_live_input(&mic));
    rig.step(&mic, 0.5);
    assert_all(&rig.left(), "retire du bus, le micro ne sort plus", near(0.25, 1e-6));
}

#[test]
fn a_live_input_must_match_the_bus_and_is_added_once() {
    let rig = Rig::new();
    let refused = |input| rig.bus.add_live_input(input).unwrap_err().to_string();
    assert!(refused(source(AudioFormat::new(44100, 2), 4096, None)).contains("format du bus"));
    assert!(refused(source(FMT, 1024, None)).contains("4096"));

    let mic = rig.input(None);
    rig.bus.add_live_input(mic.clone()).unwrap();
    assert_eq!(rig.bus.live_inputs().len(), 1);
    assert!(rig.bus.remove_live_input(&mic));
    assert!(!rig.bus.remove_live_input(&mic));
}

// ------------------------------------------------------------------ rampe

#[test]
fn opening_and_closing_ramp_in_10_ms_without_a_step() {
    let mut rig = Rig::new();
    let mic = rig.input(None);
    rig.prime(&mic, 1.0);
    assert_all(&rig.left(), "ferme : rien", |v| v == 0.0);

    mic.open();
    let opening = rig.steps(&mic, 1.0, 2);
    assert!(opening[0] < 0.01, "l'ouverture part de zero");
    assert_close!(opening[239], 0.5, 0.01, "mi-parcours a 5 ms");
    assert_all(&opening[480..], "ouvert en 10 ms (480 frames a 48 kHz)", near(1.0, 1e-6));
    let steepest = 1.0 / 480.0 + 1e-5;
    for pair in opening.windows(2) {
        let rise = pair[1] - pair[0];
        assert!(rise >= -1e-6, "la rampe ne redescend jamais");
        assert!(rise <= steepest, "aucune marche : pas de clic");
    }

    mic.close();
    let closing = rig.steps(&mic, 1.0, 2);
    assert!(closing[0] > 0.99);
    assert_close!(closing[239], 0.5, 0.01);
    assert_all(&closing[480..], "ferme en 10 ms", |v| v == 0.0);
    for pair in closing.windows(2) {
        assert!((-1e-6..=steepest).contains(&(pair[0] - pair[1])));
    }
}

// ------------------------------------------------------------------ derive d'horloge

#[test]
fn clock_drift_between_input_and_output_is_absorbed_by_a_tiny_resampling() {
    for ppm in [500, -500, 100] {
        let mut rig = Rig::new();
        let mic = rig.input(None);
        mic.open();
        let drift = f64::from(ppm) / 1e6;
        let (mut credit, mut phase) = (0f64, 0f64);
        let mut underruns_after_warmup = -1;
        let (mut min_fill, mut max_fill) = (f64::MAX, 0f64);
        let (mut ratio_sum, mut ratio_count) = (0f64, 0);
        let mut buf = vec![0f32; BLOCK * 2];
        // 120 s de sortie : la carte d'entree livre (1 + derive) fois plus d'echantillons que la sortie n'en consomme.
        for b in 0..12_000 {
            credit += BLOCK as f64 * (1.0 + drift);
            while credit >= BLOCK as f64 {
                for frame in buf.as_chunks_mut::<2>().0 {
                    frame.fill(0.5 * phase.sin() as f32);
                    phase += 2.0 * PI * 440.0 / 48000.0;
                }
                mic.capture(&buf, BLOCK);
                credit -= BLOCK as f64;
            }
            rig.render();
            if b == 2000 {
                underruns_after_warmup = mic.underruns();
            }
            if b >= 2000 {
                min_fill = min_fill.min(mic.fill_ms());
                max_fill = max_fill.max(mic.fill_ms());
                ratio_sum += mic.ratio();
                ratio_count += 1;
            }
        }

        assert_eq!(
            mic.underruns(),
            underruns_after_warmup,
            "plus aucun sous-remplissage une fois la derive rattrapee"
        );
        assert_eq!(
            mic.resyncs(),
            0,
            "une derive de quelques centaines de ppm ne demande jamais de saut"
        );
        assert_eq!(mic.dropped_frames(), 0);
        assert_close!(
            ratio_sum / f64::from(ratio_count),
            1.0 + drift,
            2e-4,
            "en moyenne, le pas de lecture suit la derive"
        );
        assert!((1.0 - 0.005..=1.0 + 0.005).contains(&mic.ratio()), "correction bornee a 0,5 %");
        assert!(min_fill > mic.target_ms() - 12.0, "le remplissage reste pres de la cible");
        assert!(max_fill < mic.target_ms() + 12.0);
        assert!((20.0..=40.0).contains(&mic.target_ms()), "cible faible : 20 a 40 ms");
        assert_all(&rig.mix, "le reechantillonnage ne deborde pas", |v| v.abs() < 0.51);
    }
}

// ------------------------------------------------------------------ sous-remplissage et sortie arretee

#[test]
fn an_underrun_renders_silence_then_resumes_with_a_fade() {
    let mut rig = Rig::new();
    let mic = rig.input(None);
    rig.prime(&mic, 0.5);
    mic.open();
    rig.steps(&mic, 0.5, 3);
    assert_all(&rig.left(), "ouvert", near(0.5, 1e-6));

    // La carte d'entree se tait : la reserve s'epuise, puis silence, sans erreur.
    let mut silent = Vec::new();
    for _ in 0..8 {
        rig.render();
        silent.extend(rig.left());
    }
    assert!(mic.underruns() > 0);
    assert_all(&silent[silent.len() - 4 * BLOCK..], "sous-remplissage = silence", |v| v == 0.0);
    assert_all(&silent, "la reserve sort intacte, puis le silence : rien d'autre", |v| {
        v == 0.0 || (v - 0.5).abs() < 1e-6
    });

    // Retour de l'entree : amorce (silence) puis fondu de reprise.
    let resumed = rig.steps(&mic, 0.5, 8);
    assert_all(&resumed, "ni saut ni pic", |v| (0.0..=0.5 + 1e-6).contains(&v));
    let first = resumed.iter().position(|&v| v > 0.0).expect("le son revient");
    assert!(first > 0, "l'amorce attend la cible en silence");
    assert!(resumed[first] < 0.01, "la reprise part de zero (fondu)");
    assert_all(last_block(&resumed), "revenu", near(0.5, 1e-6));
}

#[test]
fn a_stalled_output_drops_capture_blocks_then_jumps_back_to_the_target_without_a_spike() {
    let mut rig = Rig::new();
    let mic = rig.input(None);
    rig.prime(&mic, 0.5);
    mic.open();
    rig.steps(&mic, 0.5, 3);

    // Sortie arretee 2 s, capture continue : l'anneau (500 ms) deborde, les blocs en trop sont perdus et comptes.
    for _ in 0..200 {
        mic.capture(&[0.5; BLOCK * 2], BLOCK);
    }
    assert!(mic.dropped_frames() > 0);

    let after = rig.steps(&mic, 0.5, 20);
    assert_eq!(mic.resyncs(), 1, "un seul saut ramene le remplissage a la cible");
    assert_all(&after, "fondu de 5 ms autour du saut : aucun pic", |v| {
        (0.0..=0.5 + 1e-6).contains(&v)
    });
    assert!(mic.fill_ms() < mic.target_ms() + 15.0, "la latence du micro redevient faible");
    assert_all(last_block(&after), "revenu", near(0.5, 1e-6));
}

/// Etage en panne : par une faute annoncee, ou par une panique.
struct BrokenStage {
    panics: bool,
}

impl DspStage for BrokenStage {
    fn name(&self) -> &str {
        "Casse"
    }

    fn prepare(&self, _format: AudioFormat) {}

    fn process(&self, _interleaved: &mut [f32], _frames: usize) -> Result<(), RenderFault> {
        assert!(!self.panics, "etage en panne");
        Err(RenderFault::Failed("etage en panne"))
    }
}

#[test]
fn a_faulty_processing_stage_is_bypassed_and_the_voice_still_passes() {
    for panics in [false, true] {
        let mut rig = Rig::new();
        let mic = rig.input(Some(Arc::new(BrokenStage { panics })));
        rig.prime(&mic, 0.5);
        assert!(mic.is_processing_faulted());
        mic.open();
        rig.steps(&mic, 0.5, 3);
        assert_all(&rig.left(), "le son brut passe", near(0.5, 1e-6));
    }
}

// ------------------------------------------------------------------ contrat temps reel

#[test]
fn capture_and_render_paths_allocate_nothing_through_drift_underrun_and_resync() {
    let mut rig = Rig::new();
    rig.play("const:0.25:4800000");
    let mic = rig.input(Some(Arc::new(VoiceProcessor::default())));
    let callback: &dyn AudioCaptureCallback = &*mic;
    let mut buf = vec![0f32; BLOCK * 2];
    let mut credit = 0f64;

    assert_no_heap_call("ni le thread de capture ni celui du bus n'allouent", || {
        for b in 0..600 {
            credit += BLOCK as f64 * 1.0007; // derive de 700 ppm
            // Sous-remplissage : la carte d'entree se tait 6 blocs (la reserve n'en tient que 3).
            let input_silent = b % 97 < 6;
            while credit >= BLOCK as f64 {
                for (i, v) in buf.iter_mut().enumerate() {
                    *v = 0.3 * (i as f32 * 0.05 + b as f32).sin();
                }
                if !input_silent {
                    callback.capture(&buf, BLOCK);
                }
                credit -= BLOCK as f64;
            }
            match b % 50 {
                10 => mic.open(),
                40 => mic.close(),
                _ => {}
            }
            if b % 70 == 0 {
                mic.set_level_db(if b % 140 == 0 { -3.0 } else { 0.0 });
            }
            // Sortie arretee : 600 ms de capture sans rendu (anneau plein, blocs perdus, puis saut de rattrapage).
            if b % 131 == 50 {
                for _ in 0..60 {
                    callback.capture(&buf, BLOCK);
                }
                continue;
            }
            rig.render();
        }
    });

    assert!(mic.underruns() > 0, "le scenario passe par le sous-remplissage");
    assert!(mic.resyncs() > 0, "et par le saut de rattrapage");
    assert_eq!(rig.bus.stats().live_input_faults(), 0);
    assert!(!mic.is_processing_faulted());
}

// ------------------------------------------------------------------ canaux d'entree

#[test]
fn a_chosen_channel_is_duplicated_left_and_right_and_a_pair_stays_stereo() {
    // 2 frames d'une entree 4 canaux (Dante, matrice) : valeur = frame * 10 + canal.
    let device = [0f32, 1.0, 2.0, 3.0, 10.0, 11.0, 12.0, 13.0];
    let mut stereo = [0f32; 4];
    InputChannelMap::extract(&device, 4, &mut stereo, 2, 2, 1, 1);
    assert_eq!(stereo, [1.0, 1.0, 11.0, 11.0]);

    InputChannelMap::extract(&device, 4, &mut stereo, 2, 2, 2, 2);
    assert_eq!(stereo, [2.0, 3.0, 12.0, 13.0]);

    let mut mono = [0f32; 2];
    InputChannelMap::extract(&device, 4, &mut mono, 1, 2, 0, 2);
    assert_eq!(mono, [0.5, 10.5]);

    assert_eq!(InputChannelMap::label(1, 1), "Canal 2");
    assert_eq!(InputChannelMap::label(0, 2), "1-2");
    let all = AudioInputSettings::new(AudioApi::WasapiShared, None, FMT, 20);
    let pair = AudioInputSettings {
        channel_offset: 2,
        channel_count: 2,
        ..all.clone()
    };
    assert_eq!(pair.last_channel(), 4);
    assert!(!all.selects_channels(), "defaut : tous les canaux, comme avant");
}
