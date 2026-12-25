use std::sync::Arc;

use radio_audio::recording::{AudioInputBackend, AudioInputSettings};
use radio_audio::{AudioApi, AudioBackend, AudioFormat};

use super::fakes::{FakeAsio, FakeCard, FakeDevices, Probe, settings};
use crate::backends::{buffer_frames, candidate_formats, driver_name};
use crate::naudio::core_audio::{DeviceError, ShareMode};
use crate::{NAudioBackend, NAudioInputBackend};

fn devices(default: Option<usize>) -> Arc<FakeDevices> {
    let mut jack = FakeCard::new("{0.0.1.00000000}.{b}", "Écouteurs (Realtek)");
    jack.mix.sample_rate = 44100;
    Arc::new(FakeDevices {
        cards: vec![
            Arc::new(FakeCard::new("{0.0.0.00000000}.{a}", "Haut-parleurs (Realtek)")),
            Arc::new(jack),
        ],
        default,
    })
}

fn backend(default: Option<usize>) -> NAudioBackend {
    NAudioBackend::on(devices(default), FakeAsio::default().install().1)
}

#[test]
fn outputs_are_listed_shared_then_exclusive_then_asio_with_their_identifiers() {
    let list: Vec<_> = backend(Some(1))
        .output_devices()
        .unwrap()
        .into_iter()
        .map(|d| (d.id, d.name, d.api, d.is_default, d.channels))
        .collect();
    let wasapi = |id: &str, name: &str, api, default| (id.to_owned(), name.to_owned(), api, default, 0);
    use AudioApi::*;
    assert_eq!(
        list,
        [
            wasapi("{0.0.0.00000000}.{a}", "Haut-parleurs (Realtek)", WasapiShared, false),
            wasapi("{0.0.0.00000000}.{a}", "Haut-parleurs (Realtek)", WasapiExclusive, false),
            wasapi("{0.0.1.00000000}.{b}", "Écouteurs (Realtek)", WasapiShared, true),
            wasapi("{0.0.1.00000000}.{b}", "Écouteurs (Realtek)", WasapiExclusive, true),
            wasapi("asio:Carte", "Carte", Asio, false),
            wasapi("asio:Autre", "Autre", Asio, false),
        ]
    );
    assert!(backend(None).output_devices().unwrap().iter().all(|d| !d.is_default));
}

#[test]
fn a_device_is_found_by_exact_identifier_then_by_part_of_its_name() {
    let backend = backend(Some(0));
    let rate = |wanted| backend.shared_mix_format(wanted).map(|f| f.sample_rate);
    assert_eq!(rate(None).unwrap(), 48000);
    assert_eq!(rate(Some("  ")).unwrap(), 48000);
    assert_eq!(rate(Some("{0.0.1.00000000}.{b}")).unwrap(), 44100);
    assert_eq!(rate(Some("éCOUTEURS")).unwrap(), 44100);
    assert_eq!(rate(Some("realtek")).unwrap(), 48000, "le premier");
    assert_eq!(
        rate(Some("{0.0.1.00000000}.{B}")).unwrap_err().to_string(),
        "Peripherique de sortie introuvable : '{0.0.1.00000000}.{B}'."
    );
}

#[test]
fn unusable_apis_are_refused_with_the_messages_of_the_csharp() {
    let error = |api| {
        let probe = Arc::new(Probe::default());
        backend(Some(0)).open_output(&settings(api, None), probe).err().unwrap().to_string()
    };
    assert_eq!(error(AudioApi::Null), "Utiliser NullAudioBackend pour la sortie logicielle.");
    assert_eq!(
        error(AudioApi::CoreAudio),
        "API inconnue (Parameter 'settings')\nActual value was CoreAudio."
    );

    let input = NAudioInputBackend::on(devices(Some(0)));
    let error = |api| {
        let settings = AudioInputSettings::new(api, None, AudioFormat::new(48000, 2), 20);
        input.open_input(&settings, Arc::new(Probe::default())).err().unwrap().to_string()
    };
    assert_eq!(error(AudioApi::Null), "Utiliser NullAudioInputBackend pour l'entrée logicielle.");
    assert_eq!(
        error(AudioApi::Asio),
        "La capture ASIO n'est pas prise en charge : utiliser l'entrée WASAPI du périphérique."
    );
}

#[test]
fn every_asio_prefix_is_removed_from_an_identifier() {
    assert_eq!(driver_name("asio:Focusrite USB ASIO"), "Focusrite USB ASIO");
    assert_eq!(driver_name("ASIO:asio:X"), "X");
    assert_eq!(driver_name("Mon asio:Pilote"), "Mon Pilote");
    assert_eq!(driver_name("Pilote é"), "Pilote é");
    assert_eq!(driver_name(""), "");
}

#[test]
fn candidates_go_from_float_to_plain_16_bits() {
    let names = |mode| -> Vec<String> {
        let formats = candidate_formats(48000, 2, mode);
        formats
            .iter()
            .map(|f| format!("{}{}", f.encoding_name(), f.bits_per_sample))
            .collect()
    };
    assert_eq!(names(ShareMode::Shared), ["IeeeFloat32"]);
    assert_eq!(
        names(ShareMode::Exclusive),
        ["IeeeFloat32", "Extensible32", "Extensible24", "Extensible16", "Pcm16"]
    );
    assert_eq!(buffer_frames(44100, 20), 882);
    assert_eq!(buffer_frames(48000, 0), 32);
}

#[test]
fn device_errors_read_like_com_exceptions() {
    let text = |code: u32, system| DeviceError::from_code(code as i32, system).to_string();
    assert_eq!(text(0x88890004, ""), "Exception from HRESULT: 0x88890004");
    assert_eq!(text(0x80070005, "Accès refusé.\r\n"), "Accès refusé. (0x80070005)");
}

/// Hors de Windows, listes vides et refus explicites.
#[cfg(not(windows))]
#[test]
fn without_windows_the_lists_are_empty_and_opening_is_refused() {
    let backend = NAudioBackend::new();
    assert!(backend.enumerate_output_devices().is_empty());
    assert!(NAudioInputBackend::new().enumerate_input_devices().is_empty());
    assert!(NAudioBackend::asio_output_devices().is_err());
    for api in [AudioApi::WasapiShared, AudioApi::Asio] {
        assert!(backend.open_output(&settings(api, None), Arc::new(Probe::default())).is_err());
    }
}
