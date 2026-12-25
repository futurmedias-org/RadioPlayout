//! Essais sur un vrai Windows. Ceux qui touchent une carte son sont ignores par defaut ; ils ne rendent que du silence, en partage :
//! `cargo test -p radio-client-audio windows -- --ignored --nocapture --test-threads=1`

use std::sync::Arc;
use std::sync::atomic::Ordering::SeqCst;
use std::time::Duration;

use radio_audio::recording::{AudioInput, AudioInputSettings};
use radio_audio::{AudioApi, AudioBackend, AudioDecoderFactory, AudioFormat, AudioOutputSettings, AudioRenderCallback};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};

use super::decoder_tests::{TempFile, read_all, wav};
use super::fakes::Probe;
use crate::naudio::wave_format::WaveFormat;
use crate::{NAudioBackend, NAudioDecoderFactory, NAudioInputBackend};

/// Compte les blocs et ne rend que du silence.
#[derive(Default)]
struct Silence(Probe);

impl AudioRenderCallback for Silence {
    fn render(&self, interleaved: &mut [f32], frames: usize) {
        self.0.render(interleaved, frames);
        interleaved.fill(0.0);
    }
}

/// Le codec mu-law fait partie de Windows.
#[test]
fn a_mu_law_wav_is_decoded_by_the_windows_codec() {
    let format = WaveFormat {
        tag: 7,
        ..WaveFormat::pcm(48000, 8, 1)
    };
    let file = TempFile::new("wav", &wav(&format, &[0xFF, 0x80, 0x00].repeat(1000)));
    let mut decoder = NAudioDecoderFactory.open(file.path(), AudioFormat::new(48000, 1)).unwrap();
    let samples = read_all(&mut *decoder);
    assert_eq!(samples.len(), 3000);
    assert!(
        samples
            .as_chunks::<3>()
            .0
            .iter()
            .all(|s| s[0] == 0.0 && s[1] > 0.95 && s[2] < -0.95)
    );
}

/// `RADIO_TEST_MEDIA` : un fichier MP3, M4A ou WMA.
#[test]
#[ignore = "fichier audio a fournir"]
fn a_compressed_file_is_decoded_by_media_foundation() {
    let path = std::env::var("RADIO_TEST_MEDIA").expect("RADIO_TEST_MEDIA : chemin d'un fichier audio");
    let mut decoder = NAudioDecoderFactory.open(&path, AudioFormat::new(48000, 2)).unwrap();
    let total = decoder.total_duration().unwrap().total_seconds();
    let samples = read_all(&mut *decoder);
    let seconds = samples.len() as f64 / 96_000.0;
    println!("{path} : annoncé {total:.3} s, lu {seconds:.3} s");
    assert!((seconds - total).abs() < 0.2);
    assert!(samples.iter().any(|s| s.abs() > 0.01));
}

#[test]
#[ignore = "vraie carte son"]
fn real_devices_are_listed_and_the_default_output_renders_silence() {
    let backend = NAudioBackend::new();
    for d in backend.output_devices().unwrap() {
        println!(
            "  sortie {} {:?} {} · {}",
            if d.is_default { "*" } else { " " },
            d.api,
            d.name,
            d.id
        );
    }
    for d in NAudioInputBackend::new().input_devices().unwrap() {
        let mark = if d.is_default { "*" } else { " " };
        println!(
            "  entrée {mark} {} · {} canaux, {} Hz · {}",
            d.name, d.channels, d.sample_rate, d.id
        );
    }
    let mix = backend.shared_mix_format(None).unwrap();
    let settings = AudioOutputSettings {
        api: AudioApi::WasapiShared,
        device_id: None,
        format: AudioFormat::new(mix.sample_rate, 2),
        latency_ms: 20,
        channel_offset: 0,
    };
    let silence = Arc::new(Silence::default());
    let output = backend.open_output(&settings, silence.clone()).unwrap();
    for _ in 0..2 {
        let before = silence.0.count();
        output.start().unwrap();
        std::thread::sleep(Duration::from_millis(1500));
        output.stop();
        println!(
            "{} blocs, dernier de {:?} frames",
            silence.0.count() - before,
            output.observed_callback_frames()
        );
        assert!(silence.0.count() - before > 40);
        assert_eq!(silence.0.heap_calls.load(SeqCst), 0, "le thread de lecture n'alloue pas");
    }
}

#[test]
#[ignore = "vraie carte son"]
fn the_default_input_delivers_blocks() {
    let probe = Arc::new(Probe::default());
    let settings = AudioInputSettings::new(AudioApi::WasapiShared, None, AudioFormat::new(48000, 2), 20);
    let input = NAudioInputBackend::new().open(&settings, probe.clone()).unwrap();
    input.start().unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    input.stop();
    println!("{} : {}, {} blocs", input.device_name(), input.device_format(), probe.count());
    assert!(probe.count() > 40);
    assert_eq!(input.last_error(), None);
}

/// Ouvre chaque pilote ASIO installe et rend du silence une seconde. Un pilote peut refuser (carte debranchee) : il le dit.
#[test]
#[ignore = "vrais pilotes ASIO"]
fn every_installed_asio_driver_opens_or_says_why() {
    // SAFETY: thread de test, encore sans COM ; il reste en STA jusqu'a sa fin.
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.unwrap();
    let backend = NAudioBackend::new();
    for device in NAudioBackend::asio_output_devices().unwrap() {
        let silence = Arc::new(Silence::default());
        let settings = AudioOutputSettings {
            api: AudioApi::Asio,
            device_id: Some(device.id.clone()),
            format: AudioFormat::new(48000, 2),
            latency_ms: 20,
            channel_offset: 0,
        };
        match backend.open_output(&settings, silence.clone()) {
            Err(e) => println!("{} : {e}", device.id),
            Ok(output) => {
                output.start().unwrap();
                std::thread::sleep(Duration::from_secs(1));
                output.stop();
                println!(
                    "{} : latence {} frames, {} blocs",
                    device.id,
                    output.buffer_frames(),
                    silence.0.count()
                );
                assert!(silence.0.count() > 5);
                assert_eq!(silence.0.heap_calls.load(SeqCst), 0, "le thread du pilote n'alloue pas");
            }
        }
    }
}
