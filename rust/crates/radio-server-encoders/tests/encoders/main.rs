//! Tests des encodeurs, repris un pour un de `tests/Radio.Tests/Encoders` (memes noms, memes seuils) : vrai FFmpeg, mini-serveurs Icecast et
//! SHOUTcast en boucle locale, faux Stereo Tool. Sans FFmpeg sur la machine, les tests qui en ont besoin ne verifient rien, comme en C#.

#[path = "../common/mod.rs"]
mod common;

mod aircheck_catalog;
mod audio_logger;
mod corrected;
mod output_first_sound;
mod output_watchdog;
mod relay;
mod stereo_tool_calibration;
mod stereo_tool_chain;
mod stereo_tool_output_level;
mod stream_connection_tester;
mod stream_encoder;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use radio_audio::AudioFormat;
use radio_audio::decoding::FfmpegDecoderFactory;
use radio_contracts::{EncoderProfileDto, EncoderSignalSource, MetadataMode, StreamCodec, StreamServerKind};
use radio_server_encoders::PcmSource;

/// 48 kHz stereo.
fn format() -> AudioFormat {
    AudioFormat::new(48000, 2)
}

fn ffmpeg() -> Option<String> {
    let found = FfmpegDecoderFactory::locate().map(|p| p.to_string_lossy().into_owned());
    if found.is_none() {
        println!("ffmpeg introuvable : test saute");
    }
    found
}

/// Le chemin de FFmpeg, ou la fin du test s'il n'y en a pas.
macro_rules! ffmpeg_or_skip {
    () => {
        match crate::ffmpeg() {
            Some(path) => path,
            None => return,
        }
    };
}
use ffmpeg_or_skip;

fn secs(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

async fn pause_ms(ms: u64) {
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

/// MP3 96 kb/s vers `/live` d'un mini Icecast local, titres immediats.
fn profile(port: u16) -> EncoderProfileDto {
    EncoderProfileDto {
        id: 1,
        station_id: 1,
        name: "test".to_owned(),
        is_enabled: true,
        server_kind: StreamServerKind::Icecast2,
        host: "127.0.0.1".to_owned(),
        port: i32::from(port),
        mount: "/live".to_owned(),
        user: "source".to_owned(),
        password: "hackme".to_owned(),
        codec: StreamCodec::Mp3,
        bitrate_kbps: 96,
        sample_rate: 48000,
        channels: 2,
        stream_name: Some("Radio Test".to_owned()),
        description: Some("Flux de test".to_owned()),
        genre: Some("Pop".to_owned()),
        url: Some("https://example.test".to_owned()),
        is_public: false,
        metadata_mode: MetadataMode::Immediate,
        metadata_delay_seconds: 0,
        processor_command: None,
        extra_ffmpeg_args: None,
        metadata_mount: None,
        signal_source: EncoderSignalSource::Processed,
    }
}

/// Source vivante qui ne rend jamais rien : la pompe n'ecrit rien, FFmpeg ne produit rien (le flux est muet sur le reseau).
struct StarvedSource;

impl PcmSource for StarvedSource {
    fn format(&self) -> AudioFormat {
        format()
    }

    fn read(&self, _: &mut [f32]) -> usize {
        0
    }

    fn is_live(&self) -> bool {
        true
    }
}

/// Valeurs recues par un abonne, dans l'ordre.
struct Seen<T>(Arc<Mutex<Vec<T>>>);

impl<T> Clone for Seen<T> {
    fn clone(&self) -> Self {
        Seen(Arc::clone(&self.0))
    }
}

impl<T: Clone> Seen<T> {
    fn new() -> Self {
        Seen(Arc::default())
    }

    fn push(&self, value: T) {
        self.0.lock().unwrap().push(value);
    }

    fn all(&self) -> Vec<T> {
        self.0.lock().unwrap().clone()
    }
}
