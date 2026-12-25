use std::sync::Arc;
use std::sync::atomic::Ordering::SeqCst;

use radio_audio::{AudioApi, AudioBackend, AudioError, AudioOutput};

use super::fakes::{FakeAsio, FakeCard, FakeDevices, Probe, settings, wait_until};
use crate::NAudioBackend;
use crate::naudio::core_audio::{BUFFER_SIZE_NOT_ALIGNED, ShareMode};
use crate::naudio::wave_format::{EXTENSIBLE, PCM};

fn open(card: FakeCard, api: AudioApi, probe: Arc<Probe>) -> (Arc<FakeCard>, Result<Arc<dyn AudioOutput>, AudioError>) {
    let (card, devices) = FakeDevices::one(card);
    let backend = NAudioBackend::on(devices, FakeAsio::default().install().1);
    let output = backend.open_output(&settings(api, None), probe);
    (card, output)
}

fn card() -> FakeCard {
    FakeCard::new("{0.0.0}.{a}", "Haut-parleurs")
}

#[test]
fn shared_mode_asks_for_event_and_conversion_and_plays_what_is_free() {
    let probe = Arc::new(Probe::default());
    let (card, output) = open(card(), AudioApi::WasapiShared, probe.clone());
    let output = output.unwrap();
    assert_eq!(output.buffer_frames(), 960, "20 ms a 48 kHz");
    assert_eq!(output.observed_callback_frames(), Some(0));
    assert_eq!(
        card.take_log(),
        [
            "activate",
            "release",
            "activate",
            "initialize Shared 88040000 200000 0 IeeeFloat32",
            "set_event",
            "open_render"
        ]
    );
    output.start().unwrap();
    output.start().unwrap();
    wait_until("lecture", || card.writes.load(SeqCst) > 20);
    assert_eq!(card.last_write.load(SeqCst), 480, "tampon moins ce qui attend");
    assert_eq!(card.last_timeout.load(SeqCst), 60, "trois fois la latence");
    assert_eq!(output.observed_callback_frames(), Some(480));
    output.stop();
    let count = probe.count();
    std::thread::sleep(std::time::Duration::from_millis(10));
    assert_eq!(probe.count(), count, "plus aucun appel apres l'arret");
    assert_eq!(probe.heap_calls.load(SeqCst), 0, "le thread de lecture n'alloue pas");
    assert_eq!(card.take_log(), ["start", "stop", "reset"]);
    output.start().unwrap();
    wait_until("reprise", || probe.count() > count);
    output.dispose();
    assert!(matches!(output.start(), Err(AudioError::Disposed(_))));
    assert_eq!(card.take_log(), ["start", "stop", "reset", "release"]);
}

#[test]
fn nothing_is_written_when_the_buffer_is_nearly_full() {
    let (card, output) = open(card(), AudioApi::WasapiShared, Arc::default());
    card.padding.store(950, SeqCst);
    let output = output.unwrap();
    output.start().unwrap();
    wait_until("attentes", || card.waits.load(SeqCst) > 5);
    assert_eq!(card.writes.load(SeqCst), 1, "le tampon du depart seulement");
}

#[test]
fn exclusive_mode_uses_equal_period_and_fills_the_whole_buffer() {
    let mut card = card();
    card.accepts = |mode, f| mode == ShareMode::Exclusive && f.tag == EXTENSIBLE && f.bits_per_sample == 24;
    let (card, output) = open(card, AudioApi::WasapiExclusive, Arc::default());
    let output = output.unwrap();
    assert_eq!(output.effective_api(), AudioApi::WasapiExclusive);
    assert_eq!(card.take_log()[3], "initialize Exclusive 00040000 200000 200000 Extensible24");
    output.start().unwrap();
    wait_until("lecture", || card.writes.load(SeqCst) > 3);
    assert_eq!(card.last_write.load(SeqCst), 960);
}

#[test]
fn an_unaligned_exclusive_buffer_is_retried_with_a_new_client() {
    let mut card = card();
    card.buffer_frames = 1056;
    card.fail("initialize", BUFFER_SIZE_NOT_ALIGNED);
    let (card, output) = open(card, AudioApi::WasapiExclusive, Arc::default());
    output.unwrap();
    assert_eq!(
        card.take_log()[2..7],
        [
            "activate",
            "initialize Exclusive 00040000 200000 200000 IeeeFloat32",
            "release",
            "activate",
            "initialize Exclusive 00040000 220000 220000 IeeeFloat32"
        ]
    );
}

#[test]
fn a_refused_format_names_the_mix_format() {
    let mut card = card();
    card.accepts = |_, _| false;
    card.mix.sample_rate = 44100;
    let (_, output) = open(card, AudioApi::WasapiShared, Arc::default());
    let error = output.err().unwrap();
    assert!(matches!(error, AudioError::NotSupported(_)));
    assert_eq!(
        error.to_string(),
        "'Haut-parleurs' n'accepte pas 48000 Hz / 2 ch en WasapiShared. Format de mixage du peripherique : 44100 Hz / 2 ch. Aligner la \
         frequence du moteur."
    );

    let mut last = self::card();
    last.accepts = |_, f| f.tag == PCM;
    let (card, output) = open(last, AudioApi::WasapiExclusive, Arc::default());
    output.unwrap();
    assert!(card.take_log().iter().any(|l| l.ends_with(" Pcm16")), "le dernier candidat");
}

/// En C#, l'objet restait « en lecture » apres la perte du peripherique : `Start` ne faisait plus rien avant un `Stop`.
#[test]
fn a_lost_device_ends_the_thread_and_playback_can_start_again() {
    let probe = Arc::new(Probe::default());
    let (card, output) = open(card(), AudioApi::WasapiShared, probe.clone());
    let output = output.unwrap();
    output.start().unwrap();
    wait_until("lecture", || probe.count() > 2);
    card.lost.store(true, SeqCst);
    wait_until("arret du flux", || lock_log(&card).iter().any(|l| l == "stop"));
    card.lost.store(false, SeqCst);
    let count = probe.count();
    wait_until("nouveau depart", || {
        output.start().unwrap();
        probe.count() > count + 2
    });
    output.stop();
}

fn lock_log(card: &FakeCard) -> Vec<String> {
    crate::lock(&card.log).clone()
}

/// En C#, une latence de flux sous la milliseconde donnait une attente nulle : le thread occupait un coeur entier.
#[test]
fn a_stream_latency_under_a_millisecond_keeps_the_requested_one() {
    for (latency, timeout) in [(0, 60), (9_999, 60), (30_000, 9)] {
        let mut card = card();
        card.stream_latency = latency;
        let (card, output) = open(card, AudioApi::WasapiShared, Arc::default());
        let output = output.unwrap();
        output.start().unwrap();
        wait_until("attente", || card.waits.load(SeqCst) > 0);
        assert_eq!(card.last_timeout.load(SeqCst), timeout, "{latency}");
    }
}

#[test]
fn a_panicking_engine_gives_silence_and_the_stream_goes_on() {
    let probe = Arc::new(Probe::default());
    let (card, output) = open(card(), AudioApi::WasapiShared, probe.clone());
    let output = output.unwrap();
    output.start().unwrap();
    wait_until("son", || card.writes.load(SeqCst) > 2);
    assert_ne!(card.last_byte.load(SeqCst), 0);
    probe.panics.store(true, SeqCst);
    let count = card.writes.load(SeqCst);
    wait_until("suite", || card.writes.load(SeqCst) > count + 3);
    assert_eq!(card.last_byte.load(SeqCst), 0);
}
