use std::sync::Arc;
use std::sync::atomic::Ordering::SeqCst;

use radio_audio::recording::{AudioInput, AudioInputBackend, AudioInputSettings};
use radio_audio::{AudioApi, AudioFormat};

use super::fakes::{DEVICE_INVALIDATED, FakeCard, FakeDevices, Probe, wait_until};
use crate::naudio::core_audio::ShareMode;
use crate::naudio::wave_format::WaveFormat;
use crate::{NAudioInputBackend, WasapiInput, lock};

fn settings() -> AudioInputSettings {
    AudioInputSettings::new(AudioApi::WasapiShared, None, AudioFormat::new(48000, 2), 20)
}

fn card() -> FakeCard {
    FakeCard::new("{0.0.1}.{m}", "Micro (USB)")
}

fn open(card: FakeCard, settings: &AudioInputSettings) -> (Arc<FakeCard>, Arc<Probe>, Result<Arc<WasapiInput>, String>) {
    let (card, devices) = FakeDevices::one(card);
    let probe = Arc::new(Probe::default());
    let input = NAudioInputBackend::on(devices).open(settings, probe.clone());
    (card, probe, input.map_err(|e| e.to_string()))
}

fn stereo(value: f32, frames: usize) -> Vec<u8> {
    value.to_le_bytes().repeat(2 * frames)
}

#[test]
fn inputs_are_listed_with_their_mix_format_or_a_default_one() {
    let mut mono = FakeCard::new("m", "Mono");
    mono.mix = WaveFormat::ieee_float(16000, 1);
    let broken = FakeCard::new("b", "Muet");
    broken.fail("mix_format", DEVICE_INVALIDATED);
    let devices = FakeDevices {
        cards: vec![Arc::new(mono), Arc::new(broken)],
        default: Some(1),
    };
    let list = NAudioInputBackend::on(Arc::new(devices)).input_devices().unwrap();
    let list: Vec<_> = list
        .iter()
        .map(|d| (&*d.id, &*d.name, d.api, d.channels, d.sample_rate, d.is_default))
        .collect();
    assert_eq!(
        list,
        [
            ("m", "Mono", AudioApi::WasapiShared, 1, 16000, false),
            ("b", "Muet", AudioApi::WasapiShared, 2, 48000, true)
        ]
    );
}

#[test]
fn capture_is_shared_even_when_exclusive_is_asked_and_delivers_the_packets() {
    let asked = AudioInputSettings {
        api: AudioApi::WasapiExclusive,
        ..settings()
    };
    let (card, probe, input) = open(card(), &asked);
    let input = input.unwrap();
    probe.keep.store(true, SeqCst);
    assert_eq!((input.buffer_frames(), input.device_name()), (960, "Micro (USB)"));
    assert_eq!(input.device_format(), AudioFormat::new(48000, 2));
    lock(&card.packets).extend([(Some(stereo(0.25, 480)), 480), (None, 480), (Some(stereo(0.5, 100)), 100)]);
    input.start().unwrap();
    assert!(input.is_running());
    wait_until("blocs", || probe.count() >= 2);
    input.stop();
    assert!(!input.is_running());
    input.dispose();
    assert_eq!(
        card.take_log(),
        [
            "activate",
            &format!("initialize {:?} 88040000 200000 0 Extensible32", ShareMode::Shared),
            "set_event",
            "open_capture",
            "start",
            "stop",
            "release"
        ]
    );
    // Deux blocs remplissent le tampon (960) et partent ensemble ; le troisieme suit.
    let samples = lock(&probe.captured).clone();
    assert_eq!(samples.len(), 2 * 1060);
    assert!(samples[..960].iter().all(|&s| s == 0.25));
    assert!(samples[960..1920].iter().all(|&s| s == 0.0), "silence annonce par le pilote");
    assert!(samples[1920..].iter().all(|&s| s == 0.5));
}

#[test]
fn the_capture_thread_never_touches_the_heap_even_when_resampling() {
    let mut card = card();
    card.mix = WaveFormat::ieee_float(44100, 6);
    let (card, probe, input) = open(card, &settings());
    let input = input.unwrap();
    input.start().unwrap();
    for i in 0..60 {
        let frames = [441, 440, 17, 900][i % 4];
        lock(&card.packets).push_back((Some(vec![0; frames * 24]), frames));
        wait_until("bloc", || lock(&card.packets).is_empty());
    }
    wait_until("blocs", || probe.count() > 10);
    input.stop();
    assert_eq!(probe.heap_calls.load(SeqCst), 0);
}

#[test]
fn opening_errors_are_those_of_the_csharp() {
    let refused = |card, settings: AudioInputSettings| open(card, &settings).2.err().unwrap();
    let zero = AudioInputSettings {
        format: AudioFormat::new(0, 2),
        ..settings()
    };
    assert_eq!(refused(card(), zero), "Format d'entrée demandé invalide. (Parameter 'settings')");

    let unknown = AudioInputSettings {
        device_id: Some("absent".to_owned()),
        ..settings()
    };
    assert_eq!(refused(card(), unknown), "Périphérique d'entrée introuvable : « absent ».");

    let broken = card();
    broken.fail("mix_format", DEVICE_INVALIDATED);
    assert_eq!(
        refused(broken, settings()),
        "Impossible d'ouvrir l'entrée « Micro (USB) » : Exception from HRESULT: 0x88890004"
    );

    let beyond = AudioInputSettings {
        channel_offset: 2,
        channel_count: 2,
        ..settings()
    };
    let error = refused(card(), beyond);
    assert!(
        error.starts_with("L'entrée « Micro (USB) » n'a que 2 canaux : impossible de lire "),
        "{error}"
    );

    let mut odd = card();
    odd.mix = WaveFormat::pcm(48000, 8, 2);
    assert_eq!(
        refused(odd, settings()),
        "Format de capture de « Micro (USB) » non pris en charge : 8 bits Pcm."
    );

    let none = NAudioInputBackend::on(Arc::new(FakeDevices::default()));
    assert_eq!(
        none.open_input(&settings(), Arc::new(Probe::default())).err().unwrap().to_string(),
        "Aucun périphérique d'entrée par défaut : branchez un micro ou choisissez une entrée."
    );
}

/// En C#, l'arret du flux perdu levait dans le `finally` du thread de capture : l'exception arretait le programme entier.
#[test]
fn a_lost_device_stops_the_capture_and_says_why() {
    let (card, _, input) = open(card(), &settings());
    let input = input.unwrap();
    input.start().unwrap();
    card.lost.store(true, SeqCst);
    wait_until("fin de la capture", || !input.is_running());
    assert_eq!(input.last_error().unwrap(), "Exception from HRESULT: 0x88890004");
    card.lost.store(false, SeqCst);
    input.start().unwrap();
    assert!(input.is_running());
    assert_eq!(input.last_error(), None);
}

/// En C#, un premier depart rate laissait « Previous recording still in progress » a tous les suivants.
#[test]
fn a_failed_start_can_be_tried_again() {
    let (card, probe, input) = open(card(), &settings());
    let input = input.unwrap();
    card.fail("initialize", DEVICE_INVALIDATED);
    assert_eq!(
        input.start().unwrap_err().to_string(),
        "Démarrage de la capture sur « Micro (USB) » impossible : Exception from HRESULT: 0x88890004"
    );
    assert!(!input.is_running());
    input.start().unwrap();
    lock(&card.packets).push_back((Some(stereo(0.5, 10)), 10));
    wait_until("bloc", || probe.count() > 0);
}

/// En C#, ce depart etait refuse, ou la fin de l'ancien thread coupait la nouvelle capture en silence.
#[test]
fn capture_restarts_right_after_a_stop() {
    let (card, probe, input) = open(card(), &settings());
    let input = input.unwrap();
    for _ in 0..20 {
        input.start().unwrap();
        input.start().unwrap();
        let count = probe.count();
        lock(&card.packets).push_back((Some(stereo(0.5, 10)), 10));
        wait_until("bloc", || probe.count() > count);
        assert!(input.is_running());
        input.stop();
    }
}

#[test]
fn a_panicking_callback_is_counted_and_the_capture_goes_on() {
    let (card, probe, input) = open(card(), &settings());
    let input = input.unwrap();
    probe.panics.store(true, SeqCst);
    input.start().unwrap();
    for n in 1..=3 {
        lock(&card.packets).push_back((Some(stereo(0.5, 10)), 10));
        wait_until("panne comptee", || input.callback_faults() == n);
    }
    assert!(input.is_running());
}
