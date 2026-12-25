//! Entrees miniaudio sur le backend null : blocs livres au format demande, cycle de vie, contrat temps reel du thread de capture.

use std::sync::atomic::Ordering;
use std::time::Duration;

use radio_audio::recording::{AudioInput, AudioInputBackend, AudioInputSettings};
use radio_audio::{AudioApi, AudioError, AudioFormat, AudioOutput, AudioOutputSettings};

use super::test_support::{CaptureProbe, FIVE_SECONDS, RenderProbe, TEN_SECONDS, refused, require_native, wait_until};
use crate::{MiniaudioBackend, MiniaudioContext, MiniaudioInputBackend};

fn settings(api: AudioApi, id: Option<&str>, format: AudioFormat, latency_ms: u32) -> AudioInputSettings {
    AudioInputSettings::new(api, id.map(str::to_owned), format, latency_ms)
}

#[test]
fn null_backend_enumerates_one_default_input_with_its_format() {
    require_native!();
    let backend = MiniaudioInputBackend::null().unwrap();
    let inputs = backend.enumerate_input_devices();
    assert_eq!(inputs.len(), 1);
    assert_eq!(inputs[0].id, "null");
    assert!(inputs[0].is_default);
    assert_eq!(inputs[0].channels, 2, "le backend null n'impose rien : valeurs indicatives");
    assert_eq!(inputs[0].sample_rate, 48000);
}

#[test]
fn null_input_delivers_blocks_in_the_requested_format() {
    require_native!();
    for (rate, channels, latency_ms, expected_frames) in [(48000, 2, 20, 960), (44100, 1, 10, 441)] {
        let backend = MiniaudioInputBackend::null().unwrap();
        let probe = CaptureProbe::new();
        let format = AudioFormat::new(rate, channels);
        let input = backend
            .open(&settings(AudioApi::WasapiShared, None, format, latency_ms), probe.clone())
            .unwrap();
        assert_eq!(input.format(), format);
        assert_eq!(input.buffer_frames(), expected_frames);
        assert_eq!(input.device_name(), "NULL Capture Device");
        assert!(!input.is_running());

        input.start().unwrap();
        assert!(input.is_running());
        assert!(
            wait_until(FIVE_SECONDS, || probe.count() >= 5),
            "le backend null livre des blocs a la cadence demandee"
        );
        input.stop();
        assert!(!input.is_running());
        let stopped = probe.count();
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(probe.count(), stopped, "une entree arretee ne livre plus rien");

        assert!(probe.frames().iter().all(|&f| f == expected_frames));
        assert!(
            probe.samples().iter().all(|&s| s == expected_frames * channels),
            "float32 entrelace au nombre de canaux demande"
        );
        assert_eq!(probe.peak(), 0.0, "le backend null livre du silence");
        assert_eq!(input.blocks(), probe.count() as i64);
    }
}

#[test]
fn input_starts_stops_and_closes_repeatedly_and_survives_a_failing_callback() {
    require_native!();
    let backend = MiniaudioInputBackend::null().unwrap();
    let probe = CaptureProbe::new();
    probe.panics.store(true, Ordering::Relaxed);
    let input = backend
        .open(&AudioInputSettings::null(AudioFormat::STUDIO48, 10), probe.clone())
        .unwrap();
    for round in 0..3 {
        let before = probe.count();
        input.start().unwrap();
        assert!(wait_until(FIVE_SECONDS, || probe.count() >= before + 3), "tour {round}");
        input.stop();
    }
    assert!(
        input.callback_faults() >= 9,
        "chaque panne du callback est comptee, le flux continue"
    );
    input.dispose();
    input.dispose();
    assert!(matches!(input.start(), Err(AudioError::Disposed(_))));

    for i in 0..10 {
        let again = backend
            .open(&AudioInputSettings::null(AudioFormat::STUDIO48, 10), CaptureProbe::new())
            .unwrap();
        if i % 2 == 1 {
            again.start().unwrap();
        }
    }
}

#[test]
fn capture_thread_allocates_zero_bytes() {
    require_native!();
    let backend = MiniaudioInputBackend::null().unwrap();
    let probe = CaptureProbe::new();
    let input = backend
        .open(&settings(AudioApi::WasapiShared, None, AudioFormat::STUDIO48, 10), probe.clone())
        .unwrap();
    input.start().unwrap();
    let (warmup, last) = (10, 60);
    assert!(wait_until(TEN_SECONDS, || probe.count() > last));
    input.stop();
    assert_eq!(
        probe.heap_calls_between(warmup, last),
        0,
        "le thread de capture ne doit jamais allouer"
    );
}

#[test]
fn asio_unknown_devices_and_bad_formats_are_refused_at_open() {
    require_native!();
    let backend = MiniaudioInputBackend::null().unwrap();
    let probe = CaptureProbe::new();
    let open = |api, id, format| refused(backend.open(&settings(api, id, format, 10), probe.clone()));
    let asio = open(AudioApi::Asio, None, AudioFormat::STUDIO48);
    assert!(matches!(asio, AudioError::NotSupported(_)), "{asio:?}");
    let unknown = open(AudioApi::WasapiShared, Some("micro-inexistant"), AudioFormat::STUDIO48);
    assert!(matches!(unknown, AudioError::InvalidArgument(_)), "{unknown:?}");
    assert_eq!(unknown.to_string(), "Périphérique d'entrée introuvable : « micro-inexistant ».");
    let format = open(AudioApi::WasapiShared, None, AudioFormat::new(48000, 0));
    assert!(matches!(format, AudioError::InvalidArgument(_)), "{format:?}");
    assert_eq!(probe.count(), 0);
}

#[test]
fn output_and_input_share_one_context() {
    require_native!();
    let context = MiniaudioContext::null().unwrap();
    let outputs = MiniaudioBackend::with_context(context.clone());
    let inputs = MiniaudioInputBackend::with_context(context.clone());
    let render = RenderProbe::new();
    let capture = CaptureProbe::new();
    let output_settings = AudioOutputSettings {
        api: AudioApi::WasapiShared,
        device_id: None,
        format: AudioFormat::STUDIO48,
        latency_ms: 10,
        channel_offset: 0,
    };
    let output = outputs.open(&output_settings, render.clone()).unwrap();
    let input = inputs
        .open(&settings(AudioApi::WasapiShared, None, AudioFormat::STUDIO48, 10), capture.clone())
        .unwrap();
    output.start().unwrap();
    input.start().unwrap();
    assert!(wait_until(FIVE_SECONDS, || render.count() >= 3 && capture.count() >= 3));
    // Fermer le contexte ferme ce qui reste ouvert : plus aucun callback ensuite.
    context.dispose();
    let (r, c) = (render.count(), capture.count());
    std::thread::sleep(Duration::from_millis(60));
    assert_eq!(render.count(), r);
    assert_eq!(capture.count(), c);
    assert!(matches!(output.start(), Err(AudioError::Disposed(_))));
    assert!(matches!(context.devices(false, false), Err(AudioError::Disposed(_))));
    output.dispose();
    input.dispose();
}
