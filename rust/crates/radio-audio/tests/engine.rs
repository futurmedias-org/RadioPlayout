//! Portage de `EngineTests` : moteur complet sur la sortie logicielle (horloge reelle), decodeur FFmpeg, plus ce que la version C# ne verifiait
//! que par l'automation (players rendus, ouverture refusee, repli en partage, pompe manuelle).

#[macro_use]
mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use common::{FMT, LONG, TempDir, wait_event, write_wav};
use radio_audio::testing::SyntheticDecoderFactory;
use radio_audio::{
    AudioApi, AudioBackend, AudioDecoder, AudioDecoderFactory, AudioDeviceInfo, AudioEngine, AudioEngineOptions, AudioError,
    AudioEventKind, AudioFormat, AudioOutput, AudioOutputSettings, AudioRenderCallback, FfmpegDecoderFactory, NullAudioBackend, PlayerItem,
    PlayerState, TimeSpan,
};

fn engine() -> AudioEngine {
    common::engine(AudioEngineOptions::default())
}

fn null_output(latency_ms: u32) -> AudioOutputSettings {
    AudioOutputSettings::new(AudioApi::Null, None, FMT, latency_ms)
}

#[test]
fn null_backend_clocks_the_bus_at_the_requested_rate() {
    let engine = engine();
    let bus = engine.create_bus("clock").unwrap();
    let output = engine.open_output(&bus, &null_output(10)).unwrap();
    assert_eq!(output.buffer_frames(), 480);

    std::thread::sleep(Duration::from_millis(500));
    let s = bus.stats().snapshot();
    // 500 ms a 10 ms par bloc : ~50 callbacks. Tolerance large : machine de CI.
    assert!((35..=65).contains(&s.callbacks), "{} callbacks", s.callbacks);
    assert_eq!(s.overruns, 0);
    assert!(s.max_render_ms < 10.0);
}

#[test]
fn output_started_event_is_published_on_the_channel() {
    let engine = engine();
    let bus = engine.create_bus("b").unwrap();
    engine.open_output(&bus, &null_output(20)).unwrap();
    let found = wait_event(&engine, AudioEventKind::OutputStarted, -1, Duration::from_secs(1)).expect("sortie demarree");
    assert_eq!(found.data, 960);
}

#[test]
fn playing_through_the_null_output_is_gapless_and_underrun_free() {
    let blocks = AtomicU64::new(0);
    let silent_blocks_while_playing = Arc::new(AtomicU64::new(0));
    let silent = silent_blocks_while_playing.clone();
    let backend = NullAudioBackend::new();
    backend.set_tap(Some(Arc::new(move |buf: &[f32], _frames| {
        let n = blocks.fetch_add(1, Ordering::Relaxed) + 1;
        if n > 5 && n < 40 && buf[0] == 0.0 {
            silent.fetch_add(1, Ordering::Relaxed);
        }
    })));
    let engine = AudioEngine::new(
        FMT,
        Arc::new(backend),
        Arc::new(SyntheticDecoderFactory::new()),
        AudioEngineOptions::default(),
    )
    .unwrap();
    let bus = engine.create_bus("b").unwrap();
    let a = engine.create_player(&bus).unwrap();
    let b = engine.create_player(&bus).unwrap();
    let half = FMT.duration_from_frames(24000);
    a.load(PlayerItem::new("const:0.5:24000", TimeSpan::ZERO, None, Some(half), TimeSpan::ZERO))
        .unwrap();
    b.load(PlayerItem::new("const:0.5:24000", TimeSpan::ZERO, None, None, TimeSpan::ZERO))
        .unwrap();
    assert!(a.wait_ready(LONG) && b.wait_ready(LONG));
    a.arm_next(Some(b.clone()));
    a.play().unwrap();
    engine.open_output(&bus, &null_output(10)).unwrap();

    std::thread::sleep(Duration::from_millis(1200)); // 24000 + 24000 frames = 1 s d'audio
    assert_eq!(silent_blocks_while_playing.load(Ordering::Relaxed), 0);
    assert_eq!(a.underruns(), 0);
    assert_eq!(b.underruns(), 0);
    assert_eq!(bus.stats().snapshot().overruns, 0);
    assert_eq!(b.state(), PlayerState::Ended);
}

// ------------------------------------------------------------------ decodeur FFmpeg

/// `None` : pas de ffmpeg sur la machine, le test ne verifie rien.
fn ffmpeg() -> Option<FfmpegDecoderFactory> {
    FfmpegDecoderFactory::locate().map(FfmpegDecoderFactory::new)
}

/// Lit tout le decodeur par blocs de `chunk` frames.
fn read_all(decoder: &mut dyn AudioDecoder, chunk: usize) -> Vec<f32> {
    let mut all = Vec::new();
    let mut block = vec![0f32; chunk * 2];
    loop {
        let got = decoder.read(&mut block, chunk).unwrap();
        if got == 0 {
            return all;
        }
        all.extend_from_slice(&block[..got * 2]);
    }
}

#[test]
fn ffmpeg_decoder_roundtrips_a_wav_file() {
    let Some(factory) = ffmpeg() else { return };
    let dir = TempDir::new("radio-test-roundtrip");
    let path = dir.file("a.wav");
    write_wav(&path, 48000, (0..4800).map(|_| 0.25));
    let mut decoder = factory.open(path.to_str().unwrap(), FMT).unwrap();
    decoder.seek(TimeSpan::ZERO).unwrap();
    let samples = read_all(&mut *decoder, 1024);
    assert_eq!(samples.len(), 4800 * 2);
    assert_close!(samples[100 * 2], 0.25, 1e-4);
    assert_close!(samples[4799 * 2 + 1], 0.25, 1e-4);
}

#[test]
fn ffmpeg_decoder_resamples_and_seeks() {
    let Some(factory) = ffmpeg() else { return };
    let dir = TempDir::new("radio-test-seek");
    let path = dir.file("a.wav");
    write_wav(&path, 44100, (0..44100).map(|_| 0.5)); // 1 s a 44.1 kHz
    let mut decoder = factory.open(path.to_str().unwrap(), FMT).unwrap();
    decoder.seek(TimeSpan::from_millis(500)).unwrap();
    let samples = read_all(&mut *decoder, 2048);
    let frames = samples.len() / 2;
    assert!((23900..=24100).contains(&frames), "0,5 s restante a 48 kHz : {frames}");
    assert_close!(samples[1000 * 2], 0.5, 1e-3);
}

#[test]
fn ffmpeg_decoder_reports_missing_file() {
    let Some(factory) = ffmpeg() else { return };
    assert!(matches!(
        factory.open(r"Z:\nexiste\pas.mp3", FMT),
        Err(AudioError::FileNotFound { .. })
    ));
}

#[test]
fn a_real_file_plays_through_a_player() {
    let Some(factory) = ffmpeg() else { return };
    let dir = TempDir::new("radio-test-player");
    let path = dir.file("a.wav");
    write_wav(&path, 48000, (0..48000).map(|n| n as f32 / 96000.0));
    let engine = AudioEngine::new(
        FMT,
        Arc::new(NullAudioBackend::new()),
        Arc::new(factory),
        AudioEngineOptions::default(),
    )
    .unwrap();
    let bus = engine.create_bus("b").unwrap();
    let player = engine.create_player(&bus).unwrap();
    let at = TimeSpan::from_millis;
    player
        .load(PlayerItem::new(
            path.to_str().unwrap(),
            at(250),
            Some(at(750)),
            None,
            TimeSpan::ZERO,
        ))
        .unwrap();
    assert!(player.wait_ready(LONG));
    assert_eq!(player.total_frames(), 24000);
    player.play().unwrap();
    let mut mix = vec![0f32; 960];
    let mut output = Vec::<f32>::new();
    for _ in 0..60 {
        bus.render(&mut mix, 480);
        output.extend(mix.iter().step_by(2));
    }
    assert_close!(output[0], 12000.0 / 96000.0, 1e-4);
    assert_close!(output[23999], 35999.0 / 96000.0, 1e-4);
    assert_eq!(output[24000], 0.0, "arret au cue-out");
    assert_eq!(player.state(), PlayerState::Ended);
}

// ------------------------------------------------------------------ propre a cette version

#[test]
fn a_released_player_serves_again_and_the_bus_has_a_bounded_number_of_places() {
    let engine = common::engine(AudioEngineOptions {
        max_players_per_bus: 2,
        ..Default::default()
    });
    let bus = engine.create_bus("b").unwrap();
    let a = engine.create_player(&bus).unwrap();
    let _b = engine.create_player(&bus).unwrap();
    assert!(matches!(engine.create_player(&bus), Err(AudioError::InvalidOperation(m)) if m.contains("nombre maximal de players")));
    engine.release_player(&a, &bus).unwrap();
    engine.release_player(&a, &bus).unwrap();
    assert!(Arc::ptr_eq(&engine.create_player(&bus).unwrap(), &a));
    assert!(engine.create_player(&bus).is_err(), "rendu deux fois, il ne resert qu'une fois");
}

#[test]
fn an_output_must_match_the_engine_and_can_be_closed_and_reopened() {
    let engine = engine();
    let bus = engine.create_bus("b").unwrap();
    let refused = |settings| engine.open_output(&bus, &settings).err().map(|e| e.to_string()).unwrap_or_default();
    let other = AudioOutputSettings::new(AudioApi::Null, None, AudioFormat::CD, 10);
    assert!(refused(other).contains("celui du moteur"));
    assert!(refused(null_output(200)).contains("MaxBufferFrames"));

    let output = engine.open_output(&bus, &null_output(10)).unwrap();
    engine.close_output(&output);
    engine.close_output(&output); // sans effet
    assert!(engine.outputs().is_empty());
    assert!(wait_event(&engine, AudioEventKind::OutputStopped, -1, Duration::from_secs(1)).is_some());
    let stopped = bus.stats().callbacks();
    engine.open_output(&bus, &null_output(10)).unwrap();
    let limit = Instant::now() + Duration::from_secs(2);
    while bus.stats().callbacks() == stopped && Instant::now() < limit {
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(bus.stats().callbacks() > stopped, "le bus reprend sur la nouvelle sortie");
}

/// Peripherique deja pris : l'exclusif est refuse, le partage passe.
struct BusyDevice(NullAudioBackend);

impl AudioBackend for BusyDevice {
    fn name(&self) -> &str {
        "Occupe (test)"
    }

    fn enumerate_output_devices(&self) -> Vec<AudioDeviceInfo> {
        Vec::new()
    }

    fn open_output(
        &self,
        settings: &AudioOutputSettings,
        callback: Arc<dyn AudioRenderCallback>,
    ) -> Result<Arc<dyn AudioOutput>, AudioError> {
        if settings.api == AudioApi::WasapiExclusive {
            return Err(AudioError::InvalidOperation("peripherique occupe (test)".to_owned()));
        }
        self.0.open_output(settings, callback)
    }
}

#[test]
fn a_refused_exclusive_output_falls_back_to_shared_with_an_event() {
    let backend = Arc::new(BusyDevice(NullAudioBackend::new()));
    let engine = AudioEngine::new(
        FMT,
        backend,
        Arc::new(SyntheticDecoderFactory::new()),
        AudioEngineOptions::default(),
    )
    .unwrap();
    let bus = engine.create_bus("b").unwrap();
    engine
        .open_output(&bus, &AudioOutputSettings::new(AudioApi::WasapiExclusive, None, FMT, 10))
        .unwrap();
    let failed = wait_event(&engine, AudioEventKind::OutputFailed, -1, Duration::from_secs(1)).expect("le journal en garde trace");
    assert_eq!(failed.data, AudioApi::WasapiExclusive as i64);
    assert!(wait_event(&engine, AudioEventKind::OutputStarted, -1, Duration::from_secs(1)).is_some());
}

#[test]
fn events_are_pumped_by_hand_when_asked() {
    assert!(engine().pump_events().is_err(), "le thread de pompe tourne deja");

    let engine = common::engine(AudioEngineOptions {
        manual_event_pump: true,
        ..Default::default()
    });
    let bus = engine.create_bus("b").unwrap();
    let player = engine.create_player(&bus).unwrap();
    player.load(PlayerItem::simple("const:0.5:48000")).unwrap();
    assert!(player.wait_ready(LONG));
    player.play().unwrap();
    bus.render(&mut [0f32; 960], 480);
    assert!(engine.events().try_read().is_none(), "rien tant que l'appelant ne pompe pas");
    assert!(engine.pump_events().unwrap() >= 1);
    assert_eq!(engine.events().try_read().map(|e| e.kind), Some(AudioEventKind::PlayerStarted));
}

#[test]
fn closing_the_engine_frees_its_players_even_when_armed_in_a_ring() {
    let (a, b) = {
        let engine = engine();
        let bus = engine.create_bus("b").unwrap();
        let a = engine.create_player(&bus).unwrap();
        let b = engine.create_player(&bus).unwrap();
        a.arm_next(Some(b.clone()));
        b.arm_next(Some(a.clone()));
        a.load(PlayerItem::simple("const:0.5:48000")).unwrap();
        engine.open_output(&bus, &null_output(10)).unwrap();
        (Arc::downgrade(&a), Arc::downgrade(&b))
    };
    assert_eq!((a.strong_count(), b.strong_count()), (0, 0), "ni cycle, ni thread qui les retienne");
}
