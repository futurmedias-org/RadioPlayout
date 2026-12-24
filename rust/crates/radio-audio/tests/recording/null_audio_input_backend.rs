//! Entree logicielle : cadence, generateur, silence par defaut, robustesse du callback.

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use radio_audio::recording::{AudioCaptureCallback, AudioInputBackend, AudioInputSettings, NullAudioInputBackend};
use radio_audio::{AudioApi, AudioFormat};

use crate::common::{FMT, assert_all};

#[derive(Default)]
struct Counter {
    frames: AtomicI64,
    blocks: AtomicI64,
    heard: AtomicBool,
    panics: bool,
}

impl AudioCaptureCallback for Counter {
    fn capture(&self, interleaved: &[f32], frames: usize) {
        self.frames.fetch_add(frames as i64, Ordering::SeqCst);
        self.blocks.fetch_add(1, Ordering::SeqCst);
        if interleaved.iter().any(|&v| v != 0.0) {
            self.heard.store(true, Ordering::SeqCst);
        }
        assert!(!self.panics, "callback en panne (test)");
    }
}

#[test]
fn software_input_is_clocked_at_the_requested_rate() {
    let backend = NullAudioInputBackend::new();
    let devices = backend.enumerate_input_devices();
    assert!(matches!(&devices[..], [d] if d.api == AudioApi::Null && d.is_default));
    let counter = Arc::new(Counter::default());
    let input = backend.open_input(&AudioInputSettings::null(FMT, 10), counter.clone()).unwrap();
    assert_eq!(input.format(), FMT);
    assert_eq!(input.buffer_frames(), 480);
    assert!(!input.is_running());

    let start = Instant::now();
    input.start().unwrap();
    assert!(input.is_running());
    std::thread::sleep(Duration::from_millis(500));
    input.stop();
    let elapsed = start.elapsed();
    assert!(!input.is_running());

    let expected = elapsed.as_secs_f64() * f64::from(FMT.sample_rate);
    // Tolerance large : machine de CI, ordonnanceur Windows, mais l'ordre de grandeur doit etre tenu.
    let frames = counter.frames.load(Ordering::SeqCst) as f64;
    assert!(
        (expected * 0.7..=expected * 1.3).contains(&frames),
        "{frames} frames pour {expected}"
    );
    assert!(!counter.heard.load(Ordering::SeqCst), "sans generateur, l'entree livre du silence");
}

struct Probe(Mutex<Vec<Vec<f32>>>);

impl AudioCaptureCallback for Probe {
    fn capture(&self, interleaved: &[f32], _frames: usize) {
        self.0.lock().unwrap().push(interleaved.to_vec());
    }
}

#[test]
fn generator_feeds_the_callback_and_the_rest_of_the_block_is_zeroed() {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let backend = NullAudioInputBackend::with_generator(move |block, frames| {
        seen.fetch_add(1, Ordering::SeqCst);
        block.fill(0.5);
        frames / 2 // seule la premiere moitie compte : le backend efface le reste
    });
    let probe = Arc::new(Probe(Mutex::default()));
    let input = backend
        .open_input(&AudioInputSettings::null(AudioFormat::new(8000, 1), 50), probe.clone())
        .unwrap();
    input.start().unwrap();
    std::thread::sleep(Duration::from_millis(200));
    input.stop();
    assert!(calls.load(Ordering::SeqCst) > 1);
    let received = probe.0.lock().unwrap();
    let block = received.first().expect("au moins un bloc");
    assert_eq!(block.len(), 400);
    assert_all(&block[..200], "genere", |v| v == 0.5);
    assert_all(&block[200..], "efface", |v| v == 0.0);
}

#[test]
fn a_throwing_callback_does_not_stop_the_stream() {
    let counter = Arc::new(Counter {
        panics: true,
        ..Default::default()
    });
    let input = NullAudioInputBackend::new()
        .open_input(&AudioInputSettings::null(FMT, 10), counter.clone())
        .unwrap();
    input.start().unwrap();
    std::thread::sleep(Duration::from_millis(100));
    input.stop();
    assert!(counter.blocks.load(Ordering::SeqCst) > 3);
}
