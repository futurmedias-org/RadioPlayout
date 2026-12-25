//! Canaux choisis sur un peripherique multicanal (matrice virtuelle, Dante, VBAN) : la stereo du moteur deposee a `channel_offset`, les
//! autres canaux muets, et une paire au-dela du peripherique refusee a l'ouverture avec une phrase claire.

use radio_audio::{AudioApi, AudioError, AudioFormat, AudioOutput, AudioOutputSettings};

use super::test_support::{RenderProbe, refused, require_native};
use crate::MiniaudioBackend;
use crate::miniaudio_backend::route;

fn settings(channel_offset: usize) -> AudioOutputSettings {
    AudioOutputSettings {
        api: AudioApi::WasapiShared,
        device_id: None,
        format: AudioFormat::new(48000, 2),
        latency_ms: 20,
        channel_offset,
    }
}

#[test]
fn stereo_lands_on_the_chosen_pair_and_the_other_channels_stay_silent() {
    let engine = [0.1f32, 0.2, 0.3, 0.4, 0.5, 0.6]; // 3 frames stereo
    let mut device = [9f32; 3 * 8]; // ce qui restait du bloc precedent
    route(&engine, &mut device, 3, 2, 8, 2);
    for (f, frame) in device.chunks(8).enumerate() {
        assert_eq!(frame, [0.0, 0.0, engine[f * 2], engine[f * 2 + 1], 0.0, 0.0, 0.0, 0.0]);
    }
}

#[test]
fn the_last_pair_of_the_device_is_reachable() {
    let mut device = [0f32; 64];
    route(&[1.0, -1.0], &mut device, 1, 2, 64, 62);
    assert_eq!(device[62..], [1.0, -1.0]);
    assert!(device[..62].iter().all(|&v| v == 0.0));
}

#[test]
fn a_pair_beyond_the_device_is_refused_when_opening() {
    require_native!();
    let backend = MiniaudioBackend::null().unwrap();
    // Le peripherique null n'annonce pas ses canaux (0) ; une carte reelle a 2 canaux dirait « n'a que 2 canaux ».
    let error = refused(backend.open(&settings(2), RenderProbe::new()));
    assert!(matches!(error, AudioError::InvalidOperation(_)), "{error:?}");
    assert_eq!(
        error.to_string(),
        "La sortie par défaut n'annonce pas son nombre de canaux : impossible de jouer sur les canaux 3-4 (choisir 1-2, ou le pilote ASIO de la carte)."
    );
}

#[test]
fn channels_one_and_two_open_as_before() {
    require_native!();
    let backend = MiniaudioBackend::null().unwrap();
    let output = backend.open(&settings(0), RenderProbe::new()).unwrap();
    assert_eq!(output.channel_offset(), 0);
    assert_eq!(output.format(), AudioFormat::new(48000, 2));
}
