//! Egalite numerique avec la version C# : les fichiers de `tests/golden/` ont ete produits par `Radio.Audio` (C#, .NET 8, Linux x64) avec
//! exactement les appels rejoues ici, bloc par bloc.
//!
//! Tolerances. Les entrees sont du bruit calcule en entiers, donc identiques au bit pres ; tout ce qui n'est que somme, produit ou decision
//! l'est aussi. Il ne reste que les fonctions de la bibliotheque mathematique (`pow`, `log10`, `cos`, `exp`), dont le dernier bit depend du
//! systeme : [`SAMPLE`] pour les echantillons `f32` (-126 dBFS, sous la resolution d'un WAV 24 bits), [`MEASURE`] pour les mesures `f64`.
//! Sur la machine qui a produit les references, l'ecart est nul ; `--nocapture` l'affiche.

mod common;

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use radio_audio::analysis::{AudioAnalyzer, CueDetectorOptions, LoudnessMeter, WaveformBuilder};
use radio_audio::mixing::{GainStage, LevelMeter, LiveInputOptions, SoftLimiterStage};
use radio_audio::recording::{VoiceProcessor, VoiceProcessorSettings, WavSampleFormat, WavWriter};
use radio_audio::{
    AudioDecoder, AudioDecoderFactory, AudioEngine, AudioEngineOptions, AudioError, AudioEventKind, AudioFormat, DspChain, DspStage,
    FadeCurve, FadeShapes, LiveInputSource, MixBus, NullAudioBackend, OverlayCue, Player, PlayerItem, PlayerState, TimeSpan,
};

use common::{FMT, LONG, TempDir};

/// Ecart admis sur un echantillon.
const SAMPLE: f64 = 5e-7;
/// Ecart relatif admis sur une mesure (niveaux en dB, gains, rapports).
const MEASURE: f64 = 1e-6;

/// Tailles de bloc rendues tour a tour : usuelles, impaire, d'une seule frame.
const BLOCKS: [usize; 6] = [480, 512, 37, 1024, 960, 1];

// ------------------------------------------------------------------ comparaison

fn golden(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden").join(name)
}

fn text(name: &str) -> String {
    fs::read_to_string(golden(name)).unwrap()
}

#[track_caller]
fn compare(name: &str, actual: &[f64], expected: &[f64], tolerance: impl Fn(f64) -> f64) {
    assert_eq!(actual.len(), expected.len(), "{name} : nombre de valeurs");
    let mut worst = 0f64;
    let mut different = 0;
    for (i, (&a, &e)) in actual.iter().zip(expected).enumerate() {
        if a.to_bits() == e.to_bits() {
            continue;
        }
        different += 1;
        let gap = (a - e).abs();
        assert!(gap <= tolerance(e), "{name}[{i}] : {a} au lieu de {e} (ecart {gap:e})");
        worst = worst.max(gap);
    }
    println!(
        "{name} : {} valeurs, {different} differentes, ecart maximal {worst:e}",
        actual.len()
    );
}

#[track_caller]
fn compare_samples(name: &str, actual: &[f32]) {
    let expected: Vec<f64> = fs::read(golden(&format!("{name}.f32")))
        .unwrap()
        .as_chunks()
        .0
        .iter()
        .map(|b| f64::from(f32::from_le_bytes(*b)))
        .collect();
    let actual: Vec<f64> = actual.iter().copied().map(f64::from).collect();
    compare(name, &actual, &expected, |_| SAMPLE);
}

#[track_caller]
fn compare_measures(name: &str, actual: &[f64]) {
    let expected: Vec<f64> = fs::read(golden(&format!("{name}.f64")))
        .unwrap()
        .as_chunks()
        .0
        .iter()
        .map(|b| f64::from_le_bytes(*b))
        .collect();
    compare(name, actual, &expected, |e| MEASURE * e.abs().max(1.0));
}

fn flag(value: bool) -> f64 {
    f64::from(u8::from(value))
}

// ------------------------------------------------------------------ signaux

/// Bruit a acces direct, en arithmetique entiere : le meme au bit pres dans les deux langages.
fn hash(n: i64, channel: usize, seed: u32) -> u32 {
    let mut x = ((n * 8 + channel as i64) as u32)
        .wrapping_mul(2_654_435_761)
        .wrapping_add(seed.wrapping_mul(40503));
    x ^= x >> 15;
    x = x.wrapping_mul(2_246_822_519);
    x ^= x >> 13;
    x = x.wrapping_mul(3_266_489_917);
    x ^ (x >> 16)
}

fn noise(n: i64, channel: usize, seed: u32) -> f32 {
    hash(n, channel, seed) as i32 as f32 / 2_147_483_648.0
}

/// `noise:graine:amplitude:frames` ; `stall:...` = pareil, mais la fin du fichier se fait attendre jusqu'a `release`.
#[derive(Clone, Default)]
struct NoiseFactory {
    release: Arc<AtomicBool>,
}

struct NoiseDecoder {
    format: AudioFormat,
    seed: u32,
    amplitude: f32,
    total: i64,
    stall: Option<Arc<AtomicBool>>,
    pos: i64,
}

impl AudioDecoderFactory for NoiseFactory {
    fn supports(&self, _path: &str) -> bool {
        true
    }

    fn open(&self, path: &str, target: AudioFormat) -> Result<Box<dyn AudioDecoder>, AudioError> {
        let parts: Vec<&str> = path.split(':').collect();
        Ok(Box::new(NoiseDecoder {
            format: target,
            seed: parts[1].parse().unwrap(),
            amplitude: parts[2].parse().unwrap(),
            total: parts[3].parse().unwrap(),
            stall: (parts[0] == "stall").then(|| self.release.clone()),
            pos: 0,
        }))
    }
}

impl AudioDecoder for NoiseDecoder {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn total_duration(&self) -> Option<TimeSpan> {
        self.stall.is_none().then(|| self.format.duration_from_frames(self.total))
    }

    fn seek(&mut self, position: TimeSpan) -> Result<(), AudioError> {
        self.pos = self.format.frames_from_duration(position);
        Ok(())
    }

    fn read(&mut self, interleaved: &mut [f32], frames: usize) -> Result<usize, AudioError> {
        let n = frames.min((self.total - self.pos).max(0) as usize);
        if n == 0 {
            while self.stall.as_ref().is_some_and(|release| !release.load(Ordering::Relaxed)) {
                std::thread::sleep(Duration::from_millis(1));
            }
            return Ok(0);
        }
        for (i, frame) in (self.pos..).zip(interleaved.chunks_exact_mut(self.format.channels).take(n)) {
            for (c, v) in frame.iter_mut().enumerate() {
                *v = noise(i, c, self.seed) * self.amplitude;
            }
        }
        self.pos += n as i64;
        Ok(n)
    }
}

// ------------------------------------------------------------------ moteur

struct Rig {
    engine: AudioEngine,
    bus: Arc<MixBus>,
    mix: Vec<f32>,
    states: Vec<f64>,
    events: String,
}

impl Rig {
    fn new(decoders: NoiseFactory, player_ring_seconds: usize) -> Self {
        let options = AudioEngineOptions {
            max_buffer_frames: 4096,
            player_ring_seconds,
            manual_event_pump: true,
            ..Default::default()
        };
        let engine = AudioEngine::new(FMT, Arc::new(NullAudioBackend::new()), Arc::new(decoders), options).unwrap();
        let bus = engine.create_bus("golden").unwrap();
        Rig {
            engine,
            bus,
            mix: Vec::new(),
            states: Vec::new(),
            events: String::new(),
        }
    }

    fn player(&self) -> Arc<Player> {
        self.engine.create_player(&self.bus).unwrap()
    }

    fn render(&mut self, frames: usize) {
        let start = self.mix.len();
        self.mix.resize(start + frames * 2, 0.0);
        self.bus.render(&mut self.mix[start..], frames);
    }

    /// Un evenement par ligne ; la latence de depart, qui depend de l'horloge, est mise a zero.
    fn log_events(&mut self) {
        self.engine.pump_events().unwrap();
        while let Some(e) = self.engine.events().try_read() {
            let data = if e.kind == AudioEventKind::PlayerStarted { 0 } else { e.data };
            self.events += &format!("{:?} {} {} {data}\n", e.kind, e.player_id, e.frame_position);
        }
    }
}

/// Charge et attend que `buffered` frames soient decodees : le rendu a la main va plus vite que le temps reel.
fn load(player: &Player, item: PlayerItem, buffered: usize) {
    player.load(item).unwrap();
    assert!(player.wait_ready(LONG));
    let limit = Instant::now() + Duration::from_secs(10);
    while player.buffered_frames() < buffered {
        assert!(Instant::now() < limit, "{} frames sur {buffered}", player.buffered_frames());
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn frames(n: i64) -> TimeSpan {
    FMT.duration_from_frames(n)
}

fn whole(path: &str) -> PlayerItem {
    PlayerItem::new(path, TimeSpan::ZERO, None, None, TimeSpan::ZERO)
}

fn state(player: &Player) -> f64 {
    f64::from(player.state() as i32)
}

const MS: fn(i64) -> TimeSpan = TimeSpan::from_millis;

// ------------------------------------------------------------------ tests

#[test]
fn fade_curves_match() {
    let mut v = Vec::new();
    for curve in [FadeCurve::Linear, FadeCurve::Logarithmic, FadeCurve::SCurve] {
        for i in -2..=502 {
            v.push(FadeShapes::fade_out(curve, i as f32 / 500.0));
            v.push(FadeShapes::fade_in(curve, i as f32 / 500.0));
        }
    }
    v.extend((0..=400).map(|i| FadeShapes::db_to_linear(-90.0 + i as f32 * 0.3)));
    // En dB la tolerance d'un echantillon n'a pas de sens : on compare a part.
    let db: Vec<f32> = (0..=400).map(|i| FadeShapes::linear_to_db(i as f32 * 0.004)).collect();
    v.extend(&db);
    let expected: Vec<f64> = fs::read(golden("fades.f32"))
        .unwrap()
        .as_chunks()
        .0
        .iter()
        .map(|b| f64::from(f32::from_le_bytes(*b)))
        .collect();
    let actual: Vec<f64> = v.iter().copied().map(f64::from).collect();
    compare("fades", &actual, &expected, |e| SAMPLE * e.abs().max(1.0));
}

/// Frames et ticks de 100 ns : au tick et a la frame pres.
#[test]
fn time_conversions_match() {
    let reference = text("conversions.txt");
    assert!(reference.lines().count() > 400);
    for line in reference.lines() {
        let fields: Vec<&str> = line.split(' ').collect();
        let number = |i: usize| fields[i].parse::<i64>().unwrap();
        let format = AudioFormat::new(number(0) as u32, 2);
        assert_eq!(format.duration_from_frames(number(1)).ticks(), number(2), "{line}");
        assert_eq!(format.frames_from_duration(TimeSpan::from_ticks(number(3))), number(4), "{line}");
    }
    assert_eq!(FMT.to_string(), "AudioFormat { SampleRate = 48000, Channels = 2 }");
}

/// Segue vers un player rendu avant, fondus, gains, voix posee, baisse seule, pause, gain master, fondu manuel.
#[test]
fn mix_with_segue_overlay_and_duck_matches() {
    let mut rig = Rig::new(NoiseFactory::default(), 6);
    let (b, a, voice) = (rig.player(), rig.player(), rig.player());
    let first = PlayerItem {
        gain_db: -3.7,
        ..PlayerItem::new(
            "noise:1:0.6:60000",
            frames(1234),
            Some(frames(1234 + 19000)),
            Some(frames(1234 + 9000)),
            MS(150),
        )
    };
    load(&a, first, 19000);
    let second = PlayerItem {
        gain_db: 1.3,
        ..whole("noise:2:0.5:60000")
    };
    load(&b, second, 60000);
    load(&voice, whole("noise:3:0.4:5000"), 5000);
    b.set_start_fade_in(MS(50), FadeCurve::SCurve);
    a.arm_next(Some(b.clone()));
    let overlay = OverlayCue::from_times(FMT, Some(voice.clone()), frames(3777), frames(5000), -12.0, MS(40), MS(60), false);
    b.arm_overlay(Some(Arc::new(overlay)));
    b.arm_duck(Some(Arc::new(OverlayCue::new(None, 13_000, 1500, 0.5, 700, 900, false))));
    a.play_with_fade_in(MS(30), FadeCurve::Logarithmic).unwrap();
    for i in 0..72 {
        match i {
            6 => a.set_gain(0.9).unwrap(),
            12 => a.pause().unwrap(),
            14 => a.resume().unwrap(),
            25 => rig.bus.set_master_gain(0.8),
            52 => b.ramp_gain(0.7, MS(25)).unwrap(),
            58 => b.fade_out(MS(80), FadeCurve::Logarithmic).unwrap(),
            _ => {}
        }
        rig.render(BLOCKS[i % BLOCKS.len()]);
        rig.states.extend([
            f64::from(rig.bus.peak_left()),
            f64::from(rig.bus.peak_right()),
            a.position_frames() as f64,
            state(&a),
            f64::from(a.peak_left()),
            b.position_frames() as f64,
            state(&b),
            f64::from(b.peak_right()),
            f64::from(b.duck_gain()),
            voice.position_frames() as f64,
            state(&voice),
            flag(a.is_paused()),
        ]);
        rig.log_events();
    }
    assert_eq!(rig.events, text("mix_segue_events.txt"));
    compare_measures("mix_segue_states", &rig.states);
    compare_samples("mix_segue", &rig.mix);
}

/// Tapis en boucle eteint sous une voix, micro traite avec derive d'horloge, trou et rafale, chaine DSP, prise et vumetre.
#[test]
fn mix_with_loop_live_input_and_dsp_matches() {
    let mut rig = Rig::new(NoiseFactory::default(), 6);
    let bed = rig.player();
    let looped = PlayerItem {
        cue_in: frames(500),
        gain_db: 0.5,
        loop_in: Some(frames(5000)),
        loop_out: Some(frames(9001)),
        ..whole("noise:4:0.7:50000")
    };
    load(&bed, looped, 200_000);
    let voice = Arc::new(VoiceProcessor::default());
    let mic = LiveInputSource::new("MICRO", FMT, rig.bus.max_buffer_frames(), LiveInputOptions::default(), Some(voice)).unwrap();
    let mic = Arc::new(mic);
    rig.bus.add_live_input(mic.clone()).unwrap();
    let stages: [Arc<dyn DspStage>; 2] = [Arc::new(GainStage::new(-1.5)), Arc::new(SoftLimiterStage::new(-3.0, 60.0))];
    rig.bus.set_dsp(Some(Arc::new(DspChain::new(stages))));
    let meter = LevelMeter::new(rig.bus.add_tap("t", 4.0).unwrap());
    bed.arm_duck(Some(Arc::new(OverlayCue::new(None, 24_000, 3000, 0.4, 800, 2000, true))));
    bed.play().unwrap();
    let mut capture = [0f32; 960];
    let (mut captured, mut credit) = (0i64, 0f64);
    for i in 0..80 {
        let n = BLOCKS[i % BLOCKS.len()];
        credit += n as f64 * 1.0015;
        while credit >= 480.0 {
            for (f, frame) in (captured..).zip(capture.chunks_mut(2)) {
                for (c, v) in frame.iter_mut().enumerate() {
                    *v = noise(f, c, 9) * 0.3;
                }
            }
            captured += 480;
            if !(44..50).contains(&i) {
                mic.capture(&capture, 480); // sinon la carte se tait : sous-remplissage
            }
            credit -= 480.0;
        }
        if i == 62 {
            for _ in 0..30 {
                mic.capture(&capture, 480); // rafale : saut de rattrapage
            }
        }
        match i {
            9 | 34 => mic.open(),
            20 => mic.set_level_db(-4.5),
            30 => mic.close(),
            _ => {}
        }
        rig.render(n);
        meter.tick();
        let s = meter.snapshot();
        rig.states.extend([
            bed.position_frames() as f64,
            state(&bed),
            mic.fill_frames() as f64,
            mic.target_frames() as f64,
            mic.ratio(),
            f64::from(mic.current_gain()),
            flag(mic.is_streaming()),
            mic.underruns() as f64,
            mic.resyncs() as f64,
            mic.dropped_frames() as f64,
            f64::from(mic.take_input_peak()),
            f64::from(mic.take_output_peak()),
            s.peak_left_dbfs,
            s.peak_right_dbfs,
            s.rms_left_dbfs,
            s.rms_right_dbfs,
        ]);
        rig.log_events();
    }
    assert!(
        mic.underruns() > 0 && mic.resyncs() > 0,
        "le scenario passe par le trou et par le saut"
    );
    assert_eq!(rig.events, text("mix_live_events.txt"));
    compare_measures("mix_live_states", &rig.states);
    compare_samples("mix_live", &rig.mix);
}

/// Decodeur en retard : silence, compteur, reprise. Comme en C#, l'evenement `Underrun` ne part jamais (voir `Player::render_add`).
#[test]
fn a_starved_player_behaves_the_same() {
    let decoders = NoiseFactory::default();
    let mut rig = Rig::new(decoders.clone(), 2);
    let player = rig.player();
    load(&player, whole("stall:5:0.5:60000"), 60000);
    player.play().unwrap();
    for _ in 0..140 {
        rig.render(480);
        rig.log_events();
    }
    assert_eq!(player.state(), PlayerState::Playing);
    let seen = format!(
        "{} {} {}\n{}",
        player.underruns(),
        player.position_frames(),
        player.state() as i32,
        rig.events
    );
    decoders.release.store(true, Ordering::Relaxed);
    // Seul ecart voulu : le manque est annonce, une fois, ce que la version C# oublie (soustraction qui deborde).
    let kind = format!("{:?} ", AudioEventKind::Underrun);
    let (underruns, rest): (Vec<&str>, Vec<&str>) = seen.split_inclusive('\n').partition(|line| line.starts_with(&kind));
    assert_eq!(underruns.len(), 1, "{seen}");
    assert_eq!(rest.concat(), text("starved.txt"));
}

/// Titre fabrique : silence, montee, plateau, creux, plateau, fondu, silence.
fn song(rate: u32, channels: usize, seed: u32) -> Vec<f32> {
    let mut low = vec![0f32; channels];
    let mut samples = Vec::new();
    for n in 0..i64::from(rate) * 26 {
        let t = n as f32 / rate as f32;
        let envelope = match t {
            t if t < 0.7 => 0.0,
            t if t < 3.0 => (t - 0.7) / 2.3,
            t if t < 12.0 => 1.0,
            t if t < 15.0 => 0.4,
            t if t < 20.0 => 0.9,
            t if t < 25.0 => (25.0 - t) / 5.0,
            _ => 0.0,
        };
        for (c, low) in low.iter_mut().enumerate() {
            *low += (noise(n, c, seed) - *low) * 0.35;
            samples.push(*low * envelope * 0.9);
        }
    }
    samples
}

/// Loudness, points de montage et forme d'onde, a plusieurs frequences et nombres de canaux.
#[test]
fn analysis_matches() {
    let optional = |v: Option<i32>| f64::from(v.unwrap_or(-1));
    let other_options = CueDetectorOptions {
        silence_threshold_dbfs: -30.0,
        outro_drop_db: 6.0,
        max_outro_seconds: 5.0,
        min_outro_seconds: 1.0,
        fade_in_drop_db: 4.0,
        max_fade_in_seconds: 3.0,
        hook_seconds: 5.0,
    };
    let (mut v, mut peaks) = (Vec::new(), Vec::new());
    for (rate, channels, seed) in [(48000, 2, 11), (44100, 2, 12), (48000, 1, 13), (32000, 2, 14), (48000, 5, 15)] {
        let s = song(rate, channels, seed);
        let total = s.len() / channels;
        let mut meter = LoudnessMeter::new(rate, channels);
        let mut rest = &s[..];
        for i in 0.. {
            let n = (rest.len() / channels).min(700 + i * 131 % 4000);
            let (chunk, tail) = rest.split_at(n * channels);
            meter.process(chunk, n);
            rest = tail;
            if rest.is_empty() {
                break;
            }
        }
        v.extend([
            meter.frames() as f64,
            meter.integrated_lufs(),
            meter.loudness_range_lu(),
            meter.sample_peak_dbfs(),
            meter.true_peak_dbtp(),
            meter.replay_gain_db(),
        ]);
        for options in [CueDetectorOptions::default(), other_options] {
            let analyzer = AudioAnalyzer::with_options(Arc::new(NoiseFactory::default()), AudioFormat::new(rate, channels), options);
            let r = analyzer.analyze_samples(&s);
            v.extend([
                f64::from(r.duration_ms),
                r.integrated_lufs,
                r.loudness_range_lu,
                r.true_peak_dbtp,
                r.sample_peak_dbfs,
                r.replay_gain_db,
                f64::from(r.cues.cue_in_ms),
                f64::from(r.cues.cue_out_ms),
                optional(r.cues.segue_ms),
                optional(r.cues.outro_start_ms),
                optional(r.cues.fade_in_end_ms),
                r.cues.silence_threshold_dbfs,
                optional(r.cues.hook_in_ms),
                optional(r.cues.hook_out_ms),
            ]);
            if options == CueDetectorOptions::default() {
                peaks.extend(&r.waveform.peaks);
                peaks.extend(r.waveform.reduce(133).peaks);
            }
        }
        let mut builder = WaveformBuilder::with_resolution(rate, channels, 7);
        builder.process(&s, total);
        let wave = builder.build();
        v.extend([
            f64::from(wave.duration_ms),
            f64::from(wave.ms_per_column),
            wave.columns() as f64,
            f64::from(wave.peak_at(12_345)),
            f64::from(WaveformBuilder::decode(wave.peaks[1500])),
        ]);
        peaks.extend(&wave.peaks);
    }
    compare_measures("analysis", &v);
    assert!(
        peaks == fs::read(golden("waveforms.u8")).unwrap(),
        "formes d'onde identiques a l'octet pres"
    );
}

/// Coupe-bas, gate, compresseur, limiteur ; reglages changes a chaud en cours de route.
#[test]
fn voice_processor_matches() {
    let strong = VoiceProcessorSettings {
        high_pass_hz: 120.0,
        gate_threshold_dbfs: -30.0,
        gate_hold_ms: 20.0,
        gate_floor_db: f64::NEG_INFINITY,
        compressor_threshold_dbfs: -24.0,
        compressor_ratio: 6.0,
        compressor_knee_db: 0.0,
        makeup_gain_db: 9.0,
        limiter_ceiling_dbfs: -4.0,
        ..Default::default()
    };
    let (mut output, mut measures) = (Vec::new(), Vec::new());
    for settings in [VoiceProcessorSettings::DEFAULT, strong] {
        let p = VoiceProcessor::new(settings.clone());
        p.prepare(FMT);
        let mut pos = 0i64;
        for i in 0..48 {
            if i == 36 {
                p.configure(VoiceProcessorSettings {
                    compressor_ratio: 2.0,
                    gate_threshold_dbfs: -50.0,
                    limiter_enabled: false,
                    ..settings.clone()
                });
            }
            let n = BLOCKS[i % 3];
            // Parole grossiere : bouffees a niveaux differents, separees de silences presque muets.
            let mut block: Vec<f32> = (pos..pos + n as i64)
                .flat_map(|n| {
                    let level = [0.02, 0.5, 0.001, 0.15][(n / 3000 % 4) as usize];
                    [0, 1].map(|c| noise(n / 5, c, 31) * level)
                })
                .collect();
            pos += n as i64;
            p.process(&mut block, n).unwrap();
            output.extend(&block);
            measures.extend([p.peak_dbfs(), p.gain_reduction_db(), flag(p.gate_open())]);
        }
    }
    compare_measures("voice_measures", &measures);
    compare_samples("voice", &output);
}

/// En-tete, quantification et saturation : les trois formats a l'octet pres.
#[test]
fn wav_files_are_identical_byte_for_byte() {
    let dir = TempDir::new("radio-golden-wav");
    let samples: Vec<f32> = (0..600).flat_map(|f| [0, 1].map(|c| noise(f, c, 21) * 1.2)).collect();
    for (format, name) in [
        (WavSampleFormat::Pcm16, "Pcm16.wav"),
        (WavSampleFormat::Pcm24, "Pcm24.wav"),
        (WavSampleFormat::Float32, "Float32.wav"),
    ] {
        let mut w = WavWriter::create(dir.file(name), FMT, format).unwrap();
        w.write(&samples, 600).unwrap();
        w.close().unwrap();
        assert!(fs::read(dir.file(name)).unwrap() == fs::read(golden(name)).unwrap(), "{name}");
    }
}
