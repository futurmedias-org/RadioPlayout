//! `VoiceRecorder` de bout en bout sur l'entree logicielle : fichier, duree, silences, crete, erreurs d'usage.

use std::f64::consts::PI;
use std::path::absolute;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use radio_audio::recording::{
    AudioCaptureCallback, AudioInput, AudioInputBackend, AudioInputDeviceInfo, AudioInputSettings, NullAudioInputBackend,
    VoiceProcessorSettings, VoiceRecorder, VoiceRecorderOptions, WavSampleFormat,
};
use radio_audio::{AudioError, AudioFormat, TimeSpan};

use crate::common::{FMT, TempDir};

/// Generateur : silence pendant `silence_ms` apres l'armement, puis sinus 1 kHz a `dbfs`.
struct DelayedTone {
    silence_frames: i64,
    amplitude: f32,
    pos: AtomicI64,
    armed: AtomicBool,
}

impl DelayedTone {
    fn new(silence_ms: i64, dbfs: f64) -> Arc<Self> {
        Arc::new(DelayedTone {
            silence_frames: i64::from(FMT.sample_rate) * silence_ms / 1000,
            amplitude: 10f64.powf(dbfs / 20.0) as f32,
            pos: AtomicI64::new(0),
            armed: AtomicBool::new(false),
        })
    }

    /// Le compte commence ici (au `start` de l'enregistrement), pas a l'ouverture de l'entree.
    fn arm(&self) {
        self.armed.store(true, Ordering::SeqCst);
    }

    fn generate(&self, block: &mut [f32], frames: usize) -> usize {
        if !self.armed.load(Ordering::SeqCst) {
            block.fill(0.0);
            return frames;
        }
        let pos = self.pos.fetch_add(frames as i64, Ordering::SeqCst);
        for (i, frame) in (pos..).zip(block.as_chunks_mut::<2>().0) {
            frame.fill(if i < self.silence_frames {
                0.0
            } else {
                self.amplitude * (2.0 * PI * 1000.0 * (i - self.silence_frames) as f64 / f64::from(FMT.sample_rate)).sin() as f32
            });
        }
        frames
    }
}

fn settings() -> AudioInputSettings {
    AudioInputSettings::null(FMT, 10)
}

fn silent_recorder() -> VoiceRecorder {
    VoiceRecorder::new(&NullAudioInputBackend::new(), &settings(), VoiceRecorderOptions::default()).unwrap()
}

fn sleep(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

#[test]
fn records_one_second_with_leading_silence_and_reports_a_coherent_result() {
    let dir = TempDir::new("radio-rec-second");
    let tone = DelayedTone::new(200, -6.0);
    let generator = tone.clone();
    let backend = NullAudioInputBackend::with_generator(move |block, frames| generator.generate(block, frames));
    // Compresseur et compensation coupes : la crete ecrite doit etre celle du signal (-6 dBFS).
    let options = VoiceRecorderOptions {
        processing: VoiceProcessorSettings {
            compressor_enabled: false,
            makeup_gain_db: 0.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let rec = VoiceRecorder::new(&backend, &settings(), options).unwrap();
    assert!(
        rec.input().is_running(),
        "l'entree tourne des la construction pour alimenter les vumetres"
    );
    assert!(!rec.is_recording());
    assert_eq!(rec.elapsed(), TimeSpan::ZERO);

    let path = dir.file("vt.wav");
    rec.start(&path).unwrap();
    tone.arm();
    assert!(rec.is_recording());
    assert_eq!(rec.current_file_path(), Some(absolute(&path).unwrap()));
    sleep(1000);
    assert!(rec.elapsed() > TimeSpan::from_millis(700));
    assert_close!(rec.input_peak_dbfs(), -6, 0.5);
    assert!(rec.gate_open());
    assert_close!(rec.take_peak(), 0.5, 0.05);

    let result = rec.stop().unwrap();
    assert!(!rec.is_recording());
    assert_eq!(rec.current_file_path(), None);

    assert_eq!(result.file_path, absolute(&path).unwrap());
    assert_eq!(result.format, FMT);
    assert_eq!(result.dropped_frames, 0);
    assert!((850..=1400).contains(&result.duration_ms), "{result:?}");
    assert!(
        (150..=260).contains(&result.leading_silence_ms),
        "200 ms de silence a 50 ms pres, le gate s'ouvre en quelques ms : {result:?}"
    );
    assert!((0..=100).contains(&result.trailing_silence_ms));
    assert_close!(result.peak_dbfs, -6, 0.7);

    assert!(path.exists());
    assert!(!dir.file("vt.wav.tmp").exists());
    let data_bytes = std::fs::metadata(&path).unwrap().len() as i64 - 44;
    let file_ms = data_bytes / (2 * 3) * 1000 / i64::from(FMT.sample_rate);
    assert!((file_ms - i64::from(result.duration_ms)).abs() <= 2);

    // Un second enregistrement sur le meme enregistreur repart de zero.
    rec.start(dir.file("vt2.wav")).unwrap();
    sleep(150);
    let second = rec.stop().unwrap();
    assert!((80..=400).contains(&second.duration_ms), "{second:?}");
    assert!(second.leading_silence_ms < 60, "le signal est deja present au depart");
}

#[test]
fn stop_without_start_throws_and_start_twice_throws() {
    let dir = TempDir::new("radio-rec-twice");
    let rec = silent_recorder();
    assert!(matches!(rec.stop(), Err(AudioError::InvalidOperation(_))));

    rec.start(dir.file("a.wav")).unwrap();
    assert!(matches!(rec.start(dir.file("b.wav")), Err(AudioError::InvalidOperation(_))));
    rec.abort();
    assert!(!rec.is_recording());
    assert!(!dir.file("a.wav").exists(), "abort ne laisse aucun fichier");
    assert!(!dir.file("a.wav.tmp").exists());
}

#[test]
fn silent_recording_reports_all_leading_silence_and_minus_infinity_peak() {
    let dir = TempDir::new("radio-rec-silence");
    let options = VoiceRecorderOptions {
        sample_format: WavSampleFormat::Float32,
        ..Default::default()
    };
    let rec = VoiceRecorder::new(&NullAudioInputBackend::new(), &settings(), options).unwrap();
    rec.start(dir.file("silence.wav")).unwrap();
    sleep(200);
    let result = rec.stop().unwrap();
    assert!(result.duration_ms > 100);
    assert_eq!(result.leading_silence_ms, result.duration_ms);
    assert_eq!(result.trailing_silence_ms, 0);
    assert_eq!(result.peak_dbfs, f64::NEG_INFINITY);
    assert_eq!(rec.input_peak_dbfs(), f64::NEG_INFINITY);
}

#[test]
fn dispose_while_recording_aborts_and_stops_the_input() {
    let dir = TempDir::new("radio-rec-dispose");
    let rec = silent_recorder();
    let path = dir.file("disposed.wav");
    rec.start(&path).unwrap();
    sleep(50);
    rec.dispose();
    assert!(!rec.is_recording());
    assert!(!rec.input().is_running());
    assert!(!path.exists());
    assert!(matches!(rec.start(&path), Err(AudioError::Disposed(_))));
}

/// Entree qui ne livre rien et dont `start` peut echouer a la demande (peripherique tombe).
#[derive(Default)]
struct FaultyInputBackend {
    fail_start: Arc<AtomicBool>,
    last: Mutex<Option<Arc<FaultyInput>>>,
}

struct FaultyInput {
    fail_start: Arc<AtomicBool>,
    format: AudioFormat,
    running: AtomicBool,
    disposed: AtomicBool,
}

impl AudioInputBackend for FaultyInputBackend {
    fn name(&self) -> &str {
        "Faulty (test)"
    }

    fn enumerate_input_devices(&self) -> Vec<AudioInputDeviceInfo> {
        Vec::new()
    }

    fn open_input(
        &self,
        settings: &AudioInputSettings,
        _callback: Arc<dyn AudioCaptureCallback>,
    ) -> Result<Arc<dyn AudioInput>, AudioError> {
        let input = Arc::new(FaultyInput {
            fail_start: self.fail_start.clone(),
            format: settings.format,
            running: AtomicBool::new(false),
            disposed: AtomicBool::new(false),
        });
        *self.last.lock().unwrap() = Some(input.clone());
        Ok(input)
    }
}

impl AudioInput for FaultyInput {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn buffer_frames(&self) -> usize {
        480
    }

    fn device_name(&self) -> &str {
        "Faulty"
    }

    fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    fn start(&self) -> Result<(), AudioError> {
        if self.fail_start.load(Ordering::SeqCst) {
            return Err(AudioError::InvalidOperation("demarrage refuse (test)".to_owned()));
        }
        self.running.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn stop(&self) {
        self.running.store(false, Ordering::SeqCst);
    }

    fn dispose(&self) {
        self.stop();
        self.disposed.store(true, Ordering::SeqCst);
    }
}

#[test]
fn constructor_disposes_the_input_when_it_cannot_start() {
    let backend = FaultyInputBackend::default();
    backend.fail_start.store(true, Ordering::SeqCst);
    let refused = VoiceRecorder::new(&backend, &settings(), VoiceRecorderOptions::default());
    assert!(matches!(refused, Err(AudioError::InvalidOperation(_))));
    let last = backend.last.lock().unwrap().clone().expect("une entree ouverte");
    assert!(
        last.disposed.load(Ordering::SeqCst),
        "l'entree ouverte ne doit pas survivre a l'erreur du constructeur"
    );
}

#[test]
fn start_that_fails_to_restart_the_input_leaves_no_file_no_thread_and_the_recorder_stays_usable() {
    let dir = TempDir::new("radio-rec-restart");
    let backend = FaultyInputBackend::default();
    let rec = VoiceRecorder::new(&backend, &settings(), VoiceRecorderOptions::default()).unwrap();
    rec.input().stop(); // le peripherique est tombe
    backend.fail_start.store(true, Ordering::SeqCst);

    let path = dir.file("restart.wav");
    let temp = dir.file("restart.wav.tmp");
    assert!(matches!(rec.start(&path), Err(AudioError::InvalidOperation(_))));
    assert!(!rec.is_recording());
    assert_eq!(
        rec.current_file_path(),
        None,
        "aucun fichier ne doit etre ouvert quand le demarrage echoue"
    );
    assert!(!temp.exists(), "le .tmp n'est cree qu'une fois l'entree relancee");

    // Le peripherique revient : le meme enregistreur repart proprement (un seul consommateur sur l'anneau).
    backend.fail_start.store(false, Ordering::SeqCst);
    rec.start(&path).unwrap();
    assert!(rec.is_recording());
    assert!(rec.input().is_running());
    let result = rec.stop().unwrap();
    assert_eq!(result.duration_ms, 0, "cette entree ne livre aucun bloc");
    assert!(path.exists());
    assert!(!temp.exists());
}

#[test]
fn an_unwritable_destination_is_reported_before_anything_starts() {
    let dir = TempDir::new("radio-rec-unwritable");
    let obstacle = dir.file("fichier");
    std::fs::write(&obstacle, b"x").unwrap();
    let rec = silent_recorder();
    assert!(matches!(rec.start(obstacle.join("a.wav")), Err(AudioError::Io { .. })));
    assert!(!rec.is_recording());
    rec.start(dir.file("a.wav")).unwrap();
    rec.stop().unwrap();
}
