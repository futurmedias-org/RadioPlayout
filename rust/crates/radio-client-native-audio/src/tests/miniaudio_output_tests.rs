//! Sorties miniaudio sur le backend null (horloge logicielle de miniaudio, aucune carte son) : format negocie, cycle de vie, repli de
//! l'exclusif, et contrat temps reel du thread du pilote (aucune allocation, meme methode que les tests de radio-audio).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use radio_audio::testing::SyntheticDecoderFactory;
use radio_audio::{
    AudioApi, AudioBackend, AudioEngine, AudioEngineOptions, AudioError, AudioFormat, AudioOutput, AudioOutputSettings,
    AudioRenderCallback, MixBus, Player, PlayerItem, TimeSpan,
};

use super::test_support::{FIVE_SECONDS, RenderProbe, TEN_SECONDS, refused, require_native, wait_until};
use crate::miniaudio_backend::{RenderState, buffer_frames, effective_api, on_render};
use crate::{MiniaudioBackend, MiniaudioContext, MiniaudioLibrary, NativeAudioBackend};

const FMT: AudioFormat = AudioFormat::STUDIO48;

fn settings(api: AudioApi, id: Option<&str>, format: AudioFormat, latency_ms: u32) -> AudioOutputSettings {
    AudioOutputSettings {
        api,
        device_id: id.map(str::to_owned),
        format,
        latency_ms,
        channel_offset: 0,
    }
}

fn shared(format: AudioFormat, latency_ms: u32) -> AudioOutputSettings {
    settings(AudioApi::WasapiShared, None, format, latency_ms)
}

#[test]
fn library_reports_the_pinned_miniaudio_version() {
    require_native!();
    assert_eq!(MiniaudioLibrary::miniaudio_version().unwrap(), "0.11.26");
    let context = MiniaudioContext::null().unwrap();
    assert_eq!(context.backend(), NativeAudioBackend::Null);
    assert!(!context.is_system_driver());
}

#[test]
fn null_backend_enumerates_one_default_output() {
    require_native!();
    let backend = MiniaudioBackend::null().unwrap();
    let outputs = backend.enumerate_output_devices();
    assert_eq!(outputs.len(), 1);
    assert_eq!(outputs[0].id, "null");
    assert!(outputs[0].is_default);
    let resolve = |id| backend.context().resolve_id(false, id);
    assert_eq!(resolve(Some("null")).unwrap().as_deref(), Some("null"));
    assert_eq!(
        resolve(Some("playback")).unwrap().as_deref(),
        Some("null"),
        "une partie du nom suffit, comme avec NAudio"
    );
    assert_eq!(resolve(None).unwrap(), None, "peripherique par defaut");
    let error = refused(resolve(Some("carte-inexistante")));
    assert!(matches!(error, AudioError::InvalidArgument(_)), "{error:?}");
    assert_eq!(error.to_string(), "Périphérique de sortie introuvable : « carte-inexistante ».");
    let mix = backend.shared_mix_format(None).unwrap();
    assert_eq!(
        mix,
        AudioFormat::new(MiniaudioBackend::DEFAULT_SAMPLE_RATE, 2),
        "le backend null n'impose rien : 48 kHz stereo"
    );
}

#[test]
fn output_negotiates_the_requested_format_and_period() {
    require_native!();
    for (rate, channels, latency_ms, expected_frames) in [
        (44100, 2, 20, 882),
        (48000, 2, 10, 480),
        (96000, 1, 5, 480),
        (48000, 2, 1, 144),    // borne basse : 3 ms
        (48000, 2, 900, 9600), // borne haute : 200 ms
    ] {
        let backend = MiniaudioBackend::null().unwrap();
        let format = AudioFormat::new(rate, channels);
        let output = backend.open(&shared(format, latency_ms), RenderProbe::new()).unwrap();
        assert_eq!(output.format(), format);
        assert_eq!(
            output.buffer_frames(),
            expected_frames,
            "periode = latence demandee, bornee entre 3 et 200 ms, a la frequence du moteur"
        );
        assert_eq!(output.effective_api(), AudioApi::WasapiShared);
        assert_eq!(output.device_name(), "NULL Playback Device");
        assert_eq!(output.device_format(), format, "le backend null prend le format tel quel");
        assert_eq!(output.fallback_reason(), None);
    }
}

#[test]
fn output_starts_stops_and_closes_repeatedly() {
    require_native!();
    let backend = MiniaudioBackend::null().unwrap();
    let probe = RenderProbe::new();
    let output = backend.open(&shared(FMT, 10), probe.clone()).unwrap();
    output.stop(); // arreter une sortie jamais demarree : sans effet
    for round in 0..4 {
        let before = probe.count();
        output.start().unwrap();
        output.start().unwrap(); // deux fois : sans effet
        assert!(
            wait_until(FIVE_SECONDS, || probe.count() >= before + 3),
            "le pilote rappelle le rendu (tour {round})"
        );
        output.stop();
        let stopped = probe.count();
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(probe.count(), stopped, "une sortie arretee ne rend plus rien");
    }
    assert_eq!(
        output.observed_callback_frames(),
        Some(output.buffer_frames()),
        "blocs de taille fixe"
    );
    assert_eq!(output.callbacks(), probe.count() as i64);
    output.dispose();
    output.dispose(); // deux fois : sans effet

    for i in 0..10 {
        let again = backend.open(&shared(FMT, 10), RenderProbe::new()).unwrap();
        if i % 2 == 0 {
            again.start().unwrap();
        }
    }
}

#[test]
fn every_callback_receives_the_whole_buffer_in_fixed_blocks() {
    require_native!();
    let backend = MiniaudioBackend::null().unwrap();
    let probe = RenderProbe::new();
    let output = backend.open(&shared(AudioFormat::new(44100, 2), 20), probe.clone()).unwrap();
    output.start().unwrap();
    assert!(wait_until(FIVE_SECONDS, || probe.count() >= 10));
    output.stop();
    assert!(probe.frames().iter().all(|&f| f == 882));
    assert!(probe.samples().iter().all(|&s| s == 882 * 2), "frames x canaux : tout le tampon");
}

#[test]
fn a_failing_render_is_counted_and_the_output_keeps_running() {
    require_native!();
    let backend = MiniaudioBackend::null().unwrap();
    let probe = RenderProbe::new();
    probe.panics.store(true, Ordering::Relaxed);
    let output = backend.open(&shared(FMT, 10), probe.clone()).unwrap();
    output.start().unwrap();
    assert!(
        wait_until(FIVE_SECONDS, || probe.count() >= 5),
        "le pilote continue de rappeler malgre les pannes"
    );
    output.stop();
    assert!(output.callback_faults() >= 5);
}

#[test]
fn exclusive_refused_falls_back_to_shared_and_says_so() {
    require_native!();
    let exclusive = settings(AudioApi::WasapiExclusive, None, FMT, 10);
    let backend = MiniaudioBackend::with_context(MiniaudioContext::null_refusing_exclusive().unwrap());
    let output = backend.open(&exclusive, RenderProbe::new()).unwrap();
    assert_eq!(
        output.effective_api(),
        AudioApi::WasapiShared,
        "l'exclusif refuse se replie en partage sur le meme peripherique"
    );
    assert!(output.fallback_reason().is_some_and(|r| !r.is_empty()));

    let plain = MiniaudioBackend::null().unwrap();
    let granted = plain.open(&exclusive, RenderProbe::new()).unwrap();
    assert_eq!(
        granted.effective_api(),
        AudioApi::WasapiExclusive,
        "accorde, l'exclusif est dit tel quel"
    );
    assert_eq!(granted.fallback_reason(), None);
}

#[test]
fn asio_unknown_devices_and_bad_formats_are_refused_at_open() {
    require_native!();
    let backend = MiniaudioBackend::null().unwrap();
    let probe = RenderProbe::new();
    let open = |api, id, format| refused(backend.open(&settings(api, id, format, 10), probe.clone()));
    let asio = open(AudioApi::Asio, Some("asio:Pilote"), FMT);
    assert!(matches!(asio, AudioError::NotSupported(_)), "{asio:?}");
    let unknown = open(AudioApi::WasapiShared, Some("carte-inexistante"), FMT);
    assert!(matches!(unknown, AudioError::InvalidArgument(_)), "{unknown:?}");
    let format = open(AudioApi::WasapiShared, None, AudioFormat::new(0, 2));
    assert!(matches!(format, AudioError::InvalidArgument(_)), "{format:?}");
    assert_eq!(probe.count(), 0);
}

fn engine(backend: Arc<MiniaudioBackend>) -> AudioEngine {
    AudioEngine::new(
        FMT,
        backend,
        Arc::new(SyntheticDecoderFactory::new()),
        AudioEngineOptions::default(),
    )
    .unwrap()
}

fn playing(engine: &AudioEngine, bus: &Arc<MixBus>, path: &str) -> Arc<Player> {
    let player = engine.create_player(bus).unwrap();
    player
        .load(PlayerItem::new(path, TimeSpan::ZERO, None, None, TimeSpan::ZERO))
        .unwrap();
    assert!(player.wait_ready(TimeSpan::from_secs(5)));
    player.play().unwrap();
    player
}

#[test]
fn engine_bus_opens_on_miniaudio_and_is_rendered_by_the_driver_thread() {
    require_native!();
    let backend = Arc::new(MiniaudioBackend::null().unwrap());
    let engine = engine(backend.clone());
    let bus = engine.create_bus("PFL").unwrap();
    let output = engine.open_output(&bus, &shared(FMT, 10)).unwrap();
    assert_eq!(output.effective_api(), AudioApi::WasapiShared);
    let _player = playing(&engine, &bus, "const:0.25:480000");
    assert!(
        wait_until(FIVE_SECONDS, || bus.stats().callbacks() >= 10 && bus.peak_left() > 0.2),
        "le bus est rendu par le thread de miniaudio"
    );
    assert!((bus.peak_left() - 0.25).abs() < 1e-4);

    // Le poste retrouve la sortie miniaudio derriere celle du moteur, pour dire la raison d'un repli.
    let native = backend.output(&output).expect("sortie ouverte par ce backend");
    assert!(native.callbacks() >= 10);
    let foreign = MiniaudioBackend::null().unwrap();
    assert!(foreign.output(&output).is_none());
    engine.close_output(&output);
}

#[test]
fn driver_thread_allocates_zero_bytes_while_rendering_a_playing_bus() {
    require_native!();
    let backend = Arc::new(MiniaudioBackend::null().unwrap());
    let engine = engine(backend.clone());
    let bus = engine.create_bus("AIR").unwrap();
    let _player = playing(&engine, &bus, "const:0.5:960000");

    // Le bus est rendu a travers une sonde : thread du pilote -> callback natif -> sonde -> bus -> player.
    let probe = RenderProbe::around(bus.clone());
    let output = backend.open(&shared(FMT, 10), probe.clone()).unwrap();
    output.start().unwrap();
    let (warmup, last) = (10, 80);
    assert!(wait_until(TEN_SECONDS, || probe.count() > last));
    output.stop();
    assert_eq!(
        probe.heap_calls_between(warmup, last),
        0,
        "le thread audio ne doit jamais allouer (callback natif, sonde et bus compris)"
    );
    assert!((bus.peak_left() - 0.5).abs() < 1e-4, "le player a bien joue pendant la mesure");
}

#[test]
fn allocation_measure_sees_an_allocation_on_the_driver_thread() {
    // Temoin du test precedent : la meme mesure, avec un rendu qui alloue, ne doit pas rester a zero.
    require_native!();
    let backend = MiniaudioBackend::null().unwrap();
    let probe = RenderProbe::new();
    probe.allocates.store(true, Ordering::Relaxed);
    let output = backend.open(&shared(FMT, 10), probe.clone()).unwrap();
    output.start().unwrap();
    let (warmup, last) = (5, 20);
    assert!(wait_until(TEN_SECONDS, || probe.count() > last));
    output.stop();
    assert_eq!(
        probe.heap_calls_between(warmup, last),
        2 * (last - warmup) as u64,
        "une allocation et une liberation par bloc"
    );
}

/// Rendu qui ecrit une valeur constante (ou panique) et note la taille des blocs.
struct FillingCallback {
    value: f32,
    panics: AtomicBool,
    blocks: Mutex<Vec<usize>>,
}

impl AudioRenderCallback for FillingCallback {
    fn render(&self, interleaved: &mut [f32], frames: usize) {
        if self.panics.load(Ordering::Relaxed) {
            std::panic::resume_unwind(Box::new("rendu en panne (test)"));
        }
        self.blocks.lock().unwrap().push(frames);
        interleaved.fill(self.value);
    }
}

fn filling(value: f32) -> Arc<FillingCallback> {
    Arc::new(FillingCallback {
        value,
        panics: AtomicBool::new(false),
        blocks: Mutex::default(),
    })
}

fn call(state: &RenderState, buffer: &mut [f32], channels: usize) {
    buffer.fill(f32::NAN);
    let frames = (buffer.len() / channels) as u32;
    let user = std::ptr::from_ref(state).cast_mut().cast();
    // SAFETY: `user` est un `RenderState` vivant, `buffer` a `frames * channels` echantillons.
    unsafe { on_render(user, buffer.as_mut_ptr(), frames, channels as u32) };
}

/// Le callback natif lui-meme, appele comme le ferait le pilote (sans bibliotheque native).
#[test]
fn native_callback_always_fills_the_whole_buffer() {
    let render = filling(0.75);
    let state = RenderState::new(render.clone(), FMT, 0, 0);
    let mut buffer = vec![0f32; 10_000 * 2];

    // Sortie arretee : silence, le rendu n'est pas appele.
    call(&state, &mut buffer, 2);
    assert!(buffer.iter().all(|&v| v == 0.0));
    assert!(render.blocks.lock().unwrap().is_empty());

    // En marche : 10 000 frames rendues en blocs de 4096 au plus, tout le tampon ecrit.
    state.set_running(true);
    call(&state, &mut buffer, 2);
    assert!(buffer.iter().all(|&v| v == 0.75));
    assert_eq!(*render.blocks.lock().unwrap(), [4096, 4096, 1808]);
    assert_eq!(state.observed_frames(), 10_000);

    // Rendu en panne : silence sur le bloc fautif, aucune panique vers le pilote.
    render.panics.store(true, Ordering::Relaxed);
    call(&state, &mut buffer[..1024], 2);
    assert!(buffer[..1024].iter().all(|&v| v == 0.0));
    assert_eq!(state.faults(), 1);
}

/// Meme callback, sur un flux ouvert aux canaux du peripherique : le backend null, sans canaux annonces, n'y mene pas. Propre a la version Rust.
#[test]
fn native_callback_routes_the_engine_stereo_to_the_chosen_pair() {
    let state = RenderState::new(filling(0.75), FMT, 2, 6);
    state.set_running(true);
    let mut buffer = vec![0f32; 5000 * 6];
    call(&state, &mut buffer, 6);
    assert!(buffer.chunks(6).all(|frame| frame == [0.0, 0.0, 0.75, 0.75, 0.0, 0.0]));
}

/// Regles qui dependent du pilote, sans le pilote. Propre a la version Rust.
#[test]
fn effective_api_and_block_size_follow_the_driver() {
    use AudioApi::*;
    let api = |backend, requested, exclusive| effective_api(backend, requested, exclusive);
    assert_eq!(api(NativeAudioBackend::Wasapi, WasapiExclusive, true), WasapiExclusive);
    assert_eq!(api(NativeAudioBackend::Wasapi, WasapiExclusive, false), WasapiShared);
    assert_eq!(api(NativeAudioBackend::Wasapi, CoreAudio, false), WasapiShared);
    assert_eq!(api(NativeAudioBackend::CoreAudio, WasapiExclusive, false), CoreAudio);
    assert_eq!(api(NativeAudioBackend::Null, WasapiExclusive, false), WasapiShared);
    assert_eq!(api(NativeAudioBackend::Null, CoreAudio, false), CoreAudio);

    assert_eq!(buffer_frames(441, 48000, 10), 441, "le flux l'annonce");
    assert_eq!(buffer_frames(0, 44100, 20), 882, "sinon la periode demandee");
    assert_eq!(buffer_frames(0, 100, 3), 1);
}
