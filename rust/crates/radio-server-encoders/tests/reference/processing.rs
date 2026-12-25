use std::sync::{Arc, Mutex};

use radio_contracts::ProcessingState;
use radio_server_encoders::processing::{
    CalibrationOutcome, LatencyWindow, StereoToolEngineOptions, StereoToolInstance, StereoToolLaunch, StereoToolProcess,
    latency_calibrator, latency_estimator, next_pow2, sts_validator, transform,
};
use radio_server_encoders::testing::{ClockedTestSource, FakeProcessing, FakeProcessingSettings, kick_pattern};

use crate::MEASURE;
use crate::common::TempDir;
use crate::common::log;
use crate::common::simulated_stereo_tool_chain::{Signal, SimulatedStereoToolChain};
use crate::lines::Lines;

const SR: usize = 48000;

fn titled(value: bool) -> &'static str {
    if value { "True" } else { "False" }
}

fn measure(expected: f64) -> f64 {
    MEASURE * expected.abs().max(1.0)
}

#[test]
fn the_fft_gives_the_csharp_values() {
    let mut w = Lines::open("fft.txt");
    for n in [0, 1, 2, 3, 5, 1000, 1024, 1025, 150_000] {
        w.show(&format!("puissance {n}"), next_pow2(n));
    }
    for n in [1, 2, 8, 64, 256] {
        for inverse in [false, true] {
            let mut re: Vec<f64> = (0..n).map(|i| f64::from(kick_pattern::sample(i * 7))).collect();
            let mut im: Vec<f64> = (0..n).map(|i| f64::from(ClockedTestSource::sample(i + 100))).collect();
            transform(&mut re, &mut im, inverse);
            let values: Vec<f64> = re.iter().zip(&im).flat_map(|(a, b)| [*a, *b]).collect();
            w.numbers(&format!("{n} {}", if inverse { "inverse" } else { "direct" }), &values, |_| 1e-12);
        }
    }
    w.finish();
}

fn mono(settings: FakeProcessingSettings, mono: &[f32]) -> Vec<f32> {
    let input: Vec<f32> = mono.iter().flat_map(|&v| [v, v]).collect();
    let mut output = vec![0.0; input.len()];
    FakeProcessing::new(settings, 2).process(&input, &mut output);
    output.as_chunks::<2>().0.iter().map(|[l, r]| (l + r) / 2.0).collect()
}

#[test]
fn the_calibration_signal_and_the_latency_estimates_are_those_of_the_csharp_version() {
    let mut w = Lines::open("latency.txt");
    for rate in [48000, 44100] {
        let s = latency_calibrator::signal(rate, None);
        w.show(
            &format!("signal {rate}"),
            format!(
                "{} {} {} {} {} {} {} {}",
                s.frames(),
                s.chirp_start(),
                s.chirp_frames(),
                s.chirp_end(),
                s.max_lag_frames(),
                s.min_lag_frames(),
                s.capture_frames(),
                s.first_attempt_frames()
            ),
        );
        let values: Vec<f32> = s.mono().iter().step_by(101).copied().collect();
        w.samples(&format!("échantillons {rate}"), &values);
    }
    let signal = latency_calibrator::signal(SR as u32, None);
    let music: Vec<f32> = (0..signal.capture_frames())
        .map(|i| signal.mono().get(i).copied().unwrap_or_else(|| kick_pattern::sample(i as i64)))
        .collect();
    let heavy = FakeProcessingSettings::heavy;
    for (name, settings) in [
        ("net", FakeProcessingSettings::new(1234, 0.5)),
        ("nul", FakeProcessingSettings::new(0, 1.0)),
        (
            "fort",
            FakeProcessingSettings {
                wobble: 0.5,
                ..heavy(2400)
            },
        ),
        ("tard", heavy(150_000)),
        (
            "muet",
            FakeProcessingSettings {
                mute_frames: 4 * SR as i64,
                ..heavy(2400)
            },
        ),
    ] {
        let output = mono(settings, &music);
        for (part, count, last) in [
            ("fin", output.len(), true),
            ("premier", signal.first_attempt_frames(), false),
            ("court", 1000, false),
            ("court fin", 1000, true),
        ] {
            let r = latency_calibrator::locate(&signal, &output[..count], last);
            let outcome = match r.outcome {
                CalibrationOutcome::Found => "Found",
                CalibrationOutcome::NeedMore => "NeedMore",
                CalibrationOutcome::NotFound => "NotFound",
            };
            w.show(
                &format!("balayage {name} {part}"),
                format!("{outcome} {} [{}]", r.latency_frames, r.note),
            );
            w.numbers(&format!("rapport {name} {part}"), &[r.peak_ratio], measure);
        }
    }
    let noise: Signal = ClockedTestSource::sample;
    let silence: Signal = |_| 0.0;
    for (name, source, gain, delay) in [
        ("bruit", noise, 1.0, 1234),
        ("bruit nul", noise, 1.0, 0),
        ("rythme", kick_pattern::sample, 1.0, 9600),
        ("rythme court", kick_pattern::sample, 1.0, 37),
        ("faible", noise, 0.003, 500),
        ("silence", silence, 1.0, 100),
    ] {
        const MAX_LAG: usize = 24000;
        const WINDOW: usize = 72000;
        let input: Vec<f32> = (0..WINDOW + MAX_LAG).map(|i| gain * source(i as i64 + 5000)).collect();
        let output: Vec<f32> = (0..WINDOW)
            .map(|j| f64::from(3.0 * input[j + MAX_LAG - delay]).tanh() as f32 * 0.7)
            .collect();
        let estimate = latency_estimator::estimate(&LatencyWindow {
            input,
            output,
            max_lag: MAX_LAG,
            sample_rate: SR as u32,
        });
        let text = estimate
            .as_ref()
            .map(|e| format!("{} {} [{}]", e.latency_frames, titled(e.sample_accurate), e.note));
        w.add(&format!("musique {name}"), text.as_deref());
        if let Some(e) = estimate {
            w.numbers(&format!("confiance {name}"), &[e.confidence, e.waveform_correlation], measure);
        }
    }
    w.finish();
}

#[test]
fn stereo_tool_command_lines_are_those_of_the_csharp_version() {
    let mut w = Lines::open("stereo-tool-launch.txt");
    let some = |t: &str| Some(t.to_owned());
    let environment = [("b", "2"), ("A", "1"), ("é", "3")]
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .into();
    for (name, l) in [
        ("minimal", StereoToolLaunch::new("/opt/st/stereo_tool_cmd", None, None, 0)),
        (
            "complet",
            StereoToolLaunch {
                low_latency_samples: 2048,
                sample_rate: 44100,
                nice_target: Some(5),
                home_directory: some("/var/lib/st"),
                prefix_arguments: vec!["x".to_owned(), "y z".to_owned()],
                sts_sha256: some("ABCDEF"),
                environment,
                ..StereoToolLaunch::new("/opt/st/stereo tool", some("/var/lib/a b.sts"), some(" <ABCD EFGH 1234> "), 8091)
            },
        ),
        (
            "blancs",
            StereoToolLaunch {
                low_latency_samples: 1,
                ..StereoToolLaunch::new("st", some(" "), some("  "), -1)
            },
        ),
        (
            "grand",
            StereoToolLaunch {
                low_latency_samples: 100_000,
                nice_target: Some(-20),
                ..StereoToolLaunch::new("st", some("p.sts"), some("<12>"), 1)
            },
        ),
        (
            "nice",
            StereoToolLaunch {
                nice_target: Some(19),
                ..StereoToolLaunch::new("st", None, some("abcdefgh"), 0)
            },
        ),
        ("cle espace", StereoToolLaunch::new("st", some("abcd"), some("abcd"), 0)),
    ] {
        w.show(&format!("{name} arguments"), l.arguments().join("|"));
        w.show(&format!("{name} texte"), l.describe());
        w.show(&format!("{name} signature"), l.signature());
        let (exe, args) = l.command_line_for_tests();
        w.show(&format!("{name} commande"), format!("{exe}|{}", args.join("|")));
    }
    for key in ["<ABCD-1234>", "1234", "<123>", "<<1", "", "  ", ">>>", "abc de>", "éàùç€"] {
        w.show(&format!("cle [{key}]"), StereoToolLaunch::masked_key(key));
    }
    let cwd = std::env::current_dir().unwrap().to_string_lossy().into_owned();
    let temp = TempDir::new("ref-st");
    let home = temp.file("maison").to_string_lossy().into_owned();
    for (name, l) in [
        ("absent", StereoToolLaunch::new("/nexiste/st", None, None, 0)),
        (
            "dossier",
            StereoToolLaunch {
                home_directory: Some(home.clone()),
                ..StereoToolLaunch::new("/nexiste/st", None, None, 0)
            },
        ),
        ("non exécutable", StereoToolLaunch::new("/etc/passwd", None, None, 0)),
    ] {
        let error = StereoToolProcess::new(l, 2).start().unwrap_err().to_string();
        w.show(
            &format!("lancement {name}"),
            error.replace(&home, "MAISON").replace(&cwd, "DOSSIER"),
        );
    }
    w.finish();
}

#[test]
fn presets_are_judged_like_the_csharp_version() {
    let mut w = Lines::open("sts.txt");
    let bytes = |s: &str| s.chars().map(|c| c as u8).collect::<Vec<u8>>();
    let preset = bytes("[Stereo Tool Configuration]\nVersion=11.05\n[Input]\nGain=0\n");
    let length = preset.len() as i64;
    let max = sts_validator::MAX_BYTES;
    let cases = [
        ("preset", preset.clone(), length, Some("preset 2024.sts")),
        ("majuscules", preset.clone(), length, Some("A.STS")),
        ("sans nom", preset.clone(), length, None),
        ("nom vide", preset.clone(), length, Some("")),
        ("txt", preset.clone(), length, Some("preset.txt")),
        ("sans extension", preset.clone(), length, Some("preset")),
        ("binaire", vec![0; 256], 256, Some("x.sts")),
        (
            "texte quelconque",
            bytes("bonjour tout le monde, ceci est un texte"),
            40,
            Some("x.sts"),
        ),
        ("texte court", bytes("a=b\nc=d\ne=f\ng=h\n"), 16, Some("x.sts")),
        ("elf", bytes("\u{7f}ELF000000000000000"), 19, Some("x.sts")),
        ("exe", bytes("MZ00000000000000000"), 19, Some("x.sts")),
        ("html", bytes("<!DOCTYPE html><html></html>"), 28, Some("x.sts")),
        ("html blancs", bytes("  \r\n<HTML><body></body></html>"), 30, Some("x.sts")),
        ("xml", bytes("<?xml version=\"1.0\"?><a></a>"), 28, Some("x.sts")),
        ("zip", bytes("PK\u{3}\u{4}00000000000000"), 18, Some("x.zip")),
        ("gzip", bytes("\u{1f}\u{8b}0000000000000000"), 18, Some("x.sts")),
        ("7z", bytes("7z\u{bc}\u{af}\u{27}\u{1c}000000000000"), 18, Some("x.sts")),
        ("rar", bytes("Rar!000000000000000"), 19, Some("x.sts")),
        ("pdf", bytes("%PDF-1.4 00000000000"), 20, Some("x.sts")),
        ("mp3", bytes("ID3xxxxxxxxxxxxxxxx"), 19, Some("x.sts")),
        ("trames mp3", bytes("\u{ff}\u{fb}0000000000000000"), 18, Some("x.sts")),
        ("wav", bytes("RIFF0000WAVE00000000"), 20, Some("x.sts")),
        ("ogg", bytes("OggS0000000000000000"), 20, Some("x.sts")),
        ("flac", bytes("fLaC0000000000000000"), 20, Some("x.sts")),
        ("png", bytes("\u{89}PNG\r\n\u{1a}\n0000000000"), 18, Some("x.sts")),
        ("jpeg", bytes("\u{ff}\u{d8}\u{ff}000000000000000"), 18, Some("x.sts")),
        ("json", bytes("{\"a\": 1, \"b\": 22222}"), 20, Some("x.sts")),
        ("vide", Vec::new(), 0, Some("x.sts")),
        ("petit", vec![0; 15], 15, Some("x.sts")),
        ("limite", preset.clone(), max, Some("x.sts")),
        ("gros", preset, max + 1, Some("x.sts")),
    ];
    for (name, head, length, file) in cases {
        let c = sts_validator::check(&head, length, file);
        w.show(
            name,
            format!(
                "{} {} {} [{}]",
                titled(c.accepted),
                titled(c.looks_like_stereo_tool),
                c.refusal.as_deref().unwrap_or("<null>"),
                c.warnings.join(" | ")
            ),
        );
    }
    w.finish();
}

// ------------------------------------------------------------------ chaine entiere

/// La chaine et les echantillons servis aux encodeurs (gauche du traite, du brut), un sur 1 201.
struct Played {
    chain: SimulatedStereoToolChain,
    served: Vec<f32>,
    count: usize,
}

impl Played {
    fn go(&mut self, seconds: f64) {
        let (served, count) = (&mut self.served, &mut self.count);
        self.chain.run_with(
            seconds,
            |_| {},
            |processed, dry| {
                assert_eq!(processed.len(), dry.len(), "prises désaccordées");
                for (p, d) in processed.iter().zip(dry).step_by(2) {
                    if *count % 1201 == 0 {
                        served.extend([*p, *d]);
                    }
                    *count += 1;
                }
            },
        );
    }

    fn pause_reading(&self, value: bool) {
        self.chain.current().unwrap().set_pause_reading(value);
    }
}

fn state(state: ProcessingState) -> &'static str {
    state.name().unwrap()
}

fn or_empty<T: ToString>(value: Option<T>) -> String {
    value.map_or_else(String::new, |v| v.to_string())
}

struct Scenario {
    name: &'static str,
    signal: Signal,
    options: StereoToolEngineOptions,
    delay_ms: i32,
    feed_seconds: f64,
}

/// Joue un scenario et compare, dans l'ordre : chaque ligne du journal, incident, latence calibree et changement d'etat avec son heure simulee,
/// puis le son servi et le bilan.
fn scenario(w: &mut Lines, s: Scenario, settings: fn(usize) -> FakeProcessingSettings, play: impl FnOnce(&mut Played)) {
    let name = s.name;
    let notes: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
    let chain = SimulatedStereoToolChain::new(s.signal, settings, s.options, s.delay_ms, s.feed_seconds);
    let time = chain.time();
    let note = {
        let notes = notes.clone();
        move |kind: &str, text: String| {
            let key = format!("{name} {:.2} {kind}", time.seconds());
            notes.lock().unwrap().push((key, text));
        }
    };
    let journal = log::on_this_thread({
        let note = note.clone();
        // Le routeur de l'outil C# n'a pas de journal.
        move |line| {
            if !line.contains(" Routeur : ") {
                note("journal", line.to_owned());
            }
        }
    });
    chain.engine.on_incident({
        let note = note.clone();
        move |i| note("incident", format!("{} {}", titled(i.recovered), i.message))
    });
    chain.engine.on_latency_measured({
        let note = note.clone();
        move |m| {
            note(
                "latence",
                format!("{} {}", m.latency_frames, m.signature.split_once('|').unwrap().1),
            )
        }
    });
    let last = Mutex::new(String::new());
    chain.engine.on_state_changed(move |s| {
        let line = format!("{} {}", state(s.state), s.detail);
        let mut last = last.lock().unwrap();
        if *last != line {
            note("état", line.clone());
        }
        *last = line;
    });
    let mut played = Played {
        chain,
        served: Vec::new(),
        count: 0,
    };
    play(&mut played);
    drop(journal);
    for (key, text) in notes.lock().unwrap().drain(..) {
        w.show(&key, text);
    }
    w.samples(&format!("{name} son"), &played.served);
    let s = played.chain.engine.status();
    w.show(
        &format!("{name} bilan"),
        format!(
            "{} {} {} {} {} {} {} [{}] {} {} {} {} [{}] {} {} {} {} {} instances={} coupures={}",
            state(s.state),
            titled(s.configured),
            titled(s.bypass_requested),
            titled(s.running),
            titled(s.binary_found),
            or_empty(s.latency_frames),
            or_empty(s.latency_ms),
            s.latency_note.unwrap_or_default(),
            s.output_delay_ms,
            or_empty(s.margin_ms),
            s.gain,
            s.restarts,
            s.last_error.unwrap_or_default(),
            titled(s.latency_calibrated),
            s.latency_rechecks,
            s.latency_mismatches,
            s.recalibrations,
            or_empty(s.sample_drift_frames),
            played.chain.instances().len(),
            played.chain.router.snapshot().hard_switches
        ),
    );
}

#[test]
fn the_whole_stereo_tool_chain_behaves_like_the_csharp_version() {
    let mut w = Lines::open("chain.txt");
    let quiet = || StereoToolEngineOptions {
        recheck_every_ms: 0,
        ..Default::default()
    };
    let short_measure = |hint_after_ms| StereoToolEngineOptions {
        measure_window_ms: 1500,
        max_latency_ms: 500,
        measure_every_ms: 400,
        recheck_every_ms: 0,
        hint_after_ms,
        ..Default::default()
    };
    let noise: Signal = ClockedTestSource::sample;
    let rhythm: Signal = kick_pattern::sample;
    let make = |name, signal, options, delay_ms| Scenario {
        name,
        signal,
        options,
        delay_ms,
        feed_seconds: 10.0,
    };

    let rechecks = StereoToolEngineOptions {
        recheck_every_ms: 10_000,
        ..Default::default()
    };
    let wobbly = |_| FakeProcessingSettings {
        wobble: 0.5,
        ..FakeProcessingSettings::heavy(9600)
    };
    scenario(&mut w, make("rythme", rhythm, rechecks, 2000), wobbly, |c| c.go(90.0));

    let plain = |_| FakeProcessingSettings::new(2400, 0.5);
    scenario(&mut w, make("retard long", noise, quiet(), 5000), plain, |c| c.go(12.0));

    let muted_start = |_| FakeProcessingSettings {
        mute_frames: 9 * SR as i64 / 2,
        ..FakeProcessingSettings::new(2400, 0.5)
    };
    scenario(&mut w, make("balayage perdu", noise, short_measure(5000), 2000), muted_start, |c| {
        c.go(25.0)
    });

    let mute = |_| FakeProcessingSettings {
        mute_frames: 60 * SR as i64,
        ..FakeProcessingSettings::new(2400, 0.5)
    };
    scenario(&mut w, make("antenne muette", |_| 0.0, short_measure(3000), 2000), mute, |c| {
        c.go(22.0);
        c.chain.engine.set_latency_hint_frames(Some(2400));
        c.go(5.0);
    });

    let small_feed = Scenario {
        feed_seconds: 0.02,
        ..make("saturation", rhythm, quiet(), 2000)
    };
    scenario(
        &mut w,
        small_feed,
        |_| FakeProcessingSettings::heavy(3000),
        |c| {
            for _ in 0..2 {
                c.go(8.0);
                c.pause_reading(true);
                c.go(0.05);
                c.pause_reading(false);
            }
            c.go(10.0);
        },
    );

    let drift = StereoToolEngineOptions {
        recheck_every_ms: 0,
        drift_window_ms: 2000,
        drift_limit_ms: 100,
        ..Default::default()
    };
    let padding = |i| FakeProcessingSettings {
        pad_late_ms: if i < 2 { 30 } else { 0 },
        pad_frames: 1024,
        ..FakeProcessingSettings::new(2400, 0.5)
    };
    scenario(&mut w, make("silence ajouté", noise, drift, 2000), padding, |c| {
        c.go(8.0);
        for _ in 0..30 {
            c.chain.hold_input = true;
            c.go(0.06);
            c.chain.hold_input = false;
            c.go(0.94);
        }
    });

    let fast = |_| FakeProcessingSettings::new(1000, 0.5);
    scenario(&mut w, make("bypass et réglages", noise, quiet(), 500), fast, |c| {
        let launch = c.chain.engine.desired().unwrap();
        c.go(5.0);
        c.chain.engine.set_bypass(true);
        c.go(1.0);
        c.chain.engine.set_bypass(false);
        c.go(1.0);
        c.chain.engine.configure(Some(StereoToolLaunch {
            sts_path: Some("autre.sts".to_owned()),
            ..launch.clone()
        }));
        c.go(5.0);
        c.chain.router.set_processed_gain_db(-3.25);
        c.chain.engine.configure(Some(StereoToolLaunch {
            executable: "/nexiste/stereo_tool_cmd".to_owned(),
            ..launch.clone()
        }));
        c.go(12.0);
        c.chain.engine.configure(None);
        c.go(1.0);
        c.chain.router.set_processed_gain_db(-6.0);
        c.chain.engine.set_output_delay_ms(1);
        c.chain.engine.configure(Some(launch));
        c.go(5.0);
    });

    scenario(&mut w, make("bloqué", noise, quiet(), 1000), fast, |c| {
        for _ in 0..3 {
            c.go(6.0);
            c.pause_reading(true); // ne rend plus rien : relances avec recul
            c.go(1.5);
        }
        c.go(12.0);
    });

    let late = |_| FakeProcessingSettings::new(9600, 0.5);
    scenario(&mut w, make("trop tard", noise, quiet(), 150), late, |c| c.go(9.0));
    w.finish();
}
