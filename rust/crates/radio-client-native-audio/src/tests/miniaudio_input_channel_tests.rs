//! Canal d'entree choisi (micro a l'antenne et voice tracking : AVIO 2 canaux, entrees multicanales d'une matrice ou d'une carte Dante) sur le
//! backend null de miniaudio : le flux s'ouvre avec les canaux du peripherique, la selection est livree au format demande sans allocation sur
//! le thread de capture, une selection au-dela du peripherique est refusee a l'ouverture. Aucun vrai peripherique n'est ouvert.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use radio_audio::mixing::LiveInputOptions;
use radio_audio::recording::{AudioCaptureCallback, AudioInput, AudioInputSettings, InputChannelMap, VoiceProcessor};
use radio_audio::testing::SyntheticDecoderFactory;
use radio_audio::{AudioApi, AudioEngine, AudioEngineOptions, AudioError, AudioFormat, LiveInputSource, NullAudioBackend};

use super::test_support::{CaptureProbe, TEN_SECONDS, refused, require_native, wait_until};
use crate::MiniaudioInputBackend;
use crate::miniaudio_input_backend::{CaptureState, ChannelSelection, on_capture};

fn settings(channel_offset: usize, channel_count: usize) -> AudioInputSettings {
    AudioInputSettings {
        channel_offset,
        channel_count,
        ..AudioInputSettings::new(AudioApi::WasapiShared, None, AudioFormat::STUDIO48, 10)
    }
}

#[test]
fn a_channel_or_a_pair_of_the_input_is_delivered_in_the_requested_stereo() {
    require_native!();
    for (offset, count) in [(0, 1), (1, 1), (0, 2)] {
        let backend = MiniaudioInputBackend::null().unwrap();
        let probe = CaptureProbe::new();
        let input = backend.open(&settings(offset, count), probe.clone()).unwrap();
        assert_eq!(input.format(), AudioFormat::STUDIO48);
        assert_eq!(
            input.stream_channels(),
            2,
            "le peripherique null n'annonce pas ses canaux : sa stereo de mixage"
        );
        assert_eq!(input.channel_label(), InputChannelMap::label(offset, count));

        input.start().unwrap();
        let (warmup, last) = (10, 40);
        assert!(wait_until(TEN_SECONDS, || probe.count() > last));
        input.stop();
        assert!(
            probe.samples()[..last].iter().all(|&s| s == 480 * 2),
            "blocs stereo au format demande"
        );
        assert_eq!(
            probe.heap_calls_between(warmup, last),
            0,
            "l'extraction du canal n'alloue pas sur le thread de capture"
        );
    }
}

#[test]
fn a_channel_beyond_the_input_is_refused_when_opening() {
    require_native!();
    let backend = MiniaudioInputBackend::null().unwrap();
    let probe = CaptureProbe::new();
    for (offset, count, phrase) in [(4, 1, "le canal 5"), (2, 2, "les canaux 3-4")] {
        let error = refused(backend.open(&settings(offset, count), probe.clone()));
        assert!(matches!(error, AudioError::InvalidOperation(_)), "{error:?}");
        assert!(error.to_string().contains(phrase), "{error}");
    }
    assert_eq!(probe.count(), 0);
}

#[test]
fn a_live_input_on_the_bus_follows_the_null_capture_without_allocating() {
    require_native!();
    let backend = MiniaudioInputBackend::null().unwrap();
    let options = AudioEngineOptions {
        max_buffer_frames: 4096,
        ..AudioEngineOptions::default()
    };
    let engine = AudioEngine::new(
        AudioFormat::STUDIO48,
        Arc::new(NullAudioBackend::new()),
        Arc::new(SyntheticDecoderFactory::new()),
        options,
    )
    .unwrap();
    let air = engine.create_bus("AIR").unwrap();
    let voice = Arc::new(VoiceProcessor::default());
    let source = Arc::new(
        LiveInputSource::new(
            "MICRO",
            air.format(),
            air.max_buffer_frames(),
            LiveInputOptions::default(),
            Some(voice),
        )
        .unwrap(),
    );
    air.add_live_input(source.clone()).unwrap();
    let probe = CaptureProbe::new();
    let forward = Arc::new(Forward {
        target: source.clone(),
        probe: probe.clone(),
    });
    let input = backend.open(&settings(1, 1), forward).unwrap();
    input.start().unwrap();
    source.open();
    let mut mix = [0f32; 480 * 2];
    // Le bus est rendu a la main au rythme de la capture du backend null (horloge differente : la derive reelle de deux horloges).
    let start = Instant::now();
    let mut rendered = 0u128;
    let mut streaming = 0u128;
    while start.elapsed() < Duration::from_millis(1500) {
        let due = start.elapsed().as_nanos() * 48000 / 1_000_000_000;
        while rendered + 480 <= due {
            air.render(&mut mix, 480);
            rendered += 480;
            streaming += u128::from(source.is_streaming());
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    input.stop();
    // Une machine chargee peut affamer un bloc, meme le dernier : la lecture se juge sur l'ensemble.
    assert!(
        streaming > rendered / 480 / 4,
        "le rendu lit la capture du backend null : {streaming} blocs sur {}",
        rendered / 480
    );
    assert!(source.captured_frames() > 48000);
    assert!(
        mix.iter().all(|&v| v == 0.0),
        "le backend null livre du silence : rien n'est invente"
    );
    assert_eq!(air.stats().live_input_faults(), 0);
    assert_eq!(
        probe.heap_calls_between(10, probe.last_recorded()),
        0,
        "capture, traitement de la voix et depot dans l'anneau sans allocation"
    );
}

/// Capture vers l'entree en direct, mesuree par la sonde (allocations du thread de capture).
struct Forward {
    target: Arc<LiveInputSource>,
    probe: Arc<CaptureProbe>,
}

impl AudioCaptureCallback for Forward {
    fn capture(&self, interleaved: &[f32], frames: usize) {
        self.target.capture(interleaved, frames);
        self.probe.capture(interleaved, frames);
    }
}

/// Le callback natif de capture, appele comme le ferait le pilote : ce que le backend null, muet, ne montre pas. Propre a la version Rust.
#[test]
fn native_capture_callback_extracts_the_chosen_channels_in_blocks() {
    #[derive(Default)]
    struct Recorder(Mutex<(Vec<usize>, Vec<f32>)>);
    impl AudioCaptureCallback for Recorder {
        fn capture(&self, interleaved: &[f32], frames: usize) {
            let mut seen = self.0.lock().unwrap();
            seen.0.push(frames);
            seen.1.extend_from_slice(interleaved);
        }
    }

    const FRAMES: usize = 10_000;
    let input: Vec<f32> = (0..FRAMES * 4).map(|i| i as f32).collect();
    let recorder = Arc::new(Recorder::default());
    let selection = ChannelSelection {
        offset: 2,
        count: 1,
        device_channels: 4,
    };
    let state = CaptureState::new(recorder.clone(), AudioFormat::STUDIO48, Some(selection));
    let user = std::ptr::from_ref(&state).cast_mut().cast();
    // SAFETY: `user` est un `CaptureState` vivant, `input` a `FRAMES * 4` echantillons.
    let call = || unsafe { on_capture(user, input.as_ptr(), FRAMES as u32, 4) };

    call();
    assert!(recorder.0.lock().unwrap().0.is_empty(), "entree arretee : rien n'est livre");
    state.set_running(true);
    call();
    let seen = recorder.0.lock().unwrap();
    assert_eq!(seen.0, [4096, 4096, 1808]);
    assert_eq!(seen.1.len(), FRAMES * 2);
    let expected = |f: usize| (f * 4 + 2) as f32;
    assert!(
        seen.1.chunks(2).enumerate().all(|(f, s)| s == [expected(f), expected(f)]),
        "canal 3 sur les deux voies"
    );
}
