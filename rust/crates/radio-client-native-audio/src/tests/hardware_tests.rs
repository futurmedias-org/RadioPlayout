//! Essais sur le vrai pilote du systeme : enumeration des sorties et des entrees, et ouverture de la sortie par defaut EN PARTAGE, en ne
//! rendant que du silence, le temps de compter les callbacks. Jamais de son audible, jamais de mode exclusif, jamais de capture.
//!
//! Ignores par defaut : `cargo test -p radio-client-native-audio hardware -- --ignored --nocapture` sur une machine avec une carte son.

use std::time::Duration;

use radio_audio::{AudioBackend, AudioFormat, AudioOutput, AudioOutputSettings};

use super::test_support::{RenderProbe, require_native};
use crate::{MiniaudioBackend, MiniaudioContext, MiniaudioLibrary, NativeAudioBackend};

#[test]
#[ignore = "vrai pilote audio"]
fn system_driver_enumerates_outputs_and_inputs_with_their_mix_format() {
    require_native!();
    let context = MiniaudioContext::new().unwrap();
    use NativeAudioBackend::*;
    assert!(matches!(context.backend(), Wasapi | CoreAudio | PulseAudio | Alsa));
    let version = MiniaudioLibrary::miniaudio_version().unwrap();
    println!("Pilote : {} ({:?}), miniaudio {version}", context.backend_name(), context.backend());
    let outputs = context.devices(false, true).unwrap();
    let inputs = context.devices(true, true).unwrap();
    for (kind, d) in outputs.iter().map(|d| ("sortie", d)).chain(inputs.iter().map(|d| ("entrée", d))) {
        let mark = if d.is_default { "*" } else { " " };
        println!(
            "  {kind} {mark} {} · {} canaux, {} Hz · {}",
            d.name, d.channels, d.sample_rate, d.id
        );
    }

    assert!(outputs.iter().filter(|d| d.is_default).count() <= 1);
    if !outputs.is_empty() {
        let (channels, rate) = context.mix_format(false, None).unwrap();
        println!("Format de mixage de la sortie par défaut : {channels} canaux, {rate} Hz");
        assert!(rate > 0 && channels > 0);
        assert!(outputs.iter().all(|d| !d.id.is_empty() && !d.name.is_empty()));
    }
}

#[test]
#[ignore = "vrai pilote audio"]
fn default_output_opens_shared_and_is_called_back_while_rendering_silence() {
    require_native!();
    let backend = MiniaudioBackend::new().unwrap();
    if backend.enumerate_output_devices().is_empty() {
        println!("aucune sortie sur ce poste");
        return;
    }
    let mix = backend.shared_mix_format(None).unwrap();
    let format = AudioFormat::new(mix.sample_rate, 2);
    let probe = RenderProbe::new(); // rend du silence
    let api = backend.context().shared_api();
    let settings = AudioOutputSettings {
        api,
        device_id: None,
        format,
        latency_ms: 20,
        channel_offset: 0,
    };
    let output = backend.open(&settings, probe.clone()).unwrap();
    assert_eq!(output.effective_api(), api, "toujours en partage");
    output.start().unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    output.stop();
    println!(
        "{} : moteur {format}, périphérique {}, blocs de {} frames (période du pilote {}), {} callbacks en 1,5 s, {:?}",
        output.device_name(),
        output.device_format(),
        output.buffer_frames(),
        output.device_period_frames(),
        probe.count(),
        output.effective_api()
    );
    assert_eq!(
        output.device_format().sample_rate,
        format.sample_rate,
        "le moteur tourne a la frequence de mixage du peripherique : aucun reechantillonnage"
    );
    assert!(
        (40..=110).contains(&probe.count()),
        "20 ms par bloc : environ 75 callbacks en 1,5 s"
    );
    assert_eq!(output.observed_callback_frames(), Some(output.buffer_frames()));
    assert!(probe.samples().iter().all(|&s| s == output.buffer_frames() * 2));
    assert_eq!(
        probe.heap_calls_between(10, probe.last_recorded()),
        0,
        "le thread du pilote n'alloue pas"
    );
}

/// Les reglages gardent ces identifiants : ceux de miniaudio doivent etre ceux de Windows, que NAudio donne aussi.
#[cfg(windows)]
#[test]
#[ignore = "vrai pilote audio"]
fn wasapi_ids_are_the_endpoint_ids_naudio_gives() {
    use std::collections::BTreeSet;

    use radio_audio::AudioApi;
    use radio_client_audio::{NAudioBackend, NAudioInputBackend};

    require_native!();
    let context = MiniaudioContext::new().unwrap();
    let native = |capture| -> BTreeSet<_> {
        let devices = context.devices(capture, false).unwrap();
        devices.into_iter().map(|d| (d.id, d.name, d.is_default)).collect()
    };
    let outputs = NAudioBackend::new().output_devices().unwrap();
    let outputs = outputs.into_iter().filter(|d| d.api == AudioApi::WasapiShared);
    assert_eq!(native(false), outputs.map(|d| (d.id, d.name, d.is_default)).collect());
    let inputs = NAudioInputBackend::new().input_devices().unwrap();
    assert_eq!(native(true), inputs.into_iter().map(|d| (d.id, d.name, d.is_default)).collect());
}
