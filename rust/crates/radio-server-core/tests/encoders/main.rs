//! Sorties, auditeurs, Stereo Tool, compte rendu et chemins par station.

#[path = "../common/mod.rs"]
mod common;

mod aircheck_catalog;
mod encoder_profile_service;
mod house_icecast;
mod listener_poller;
mod relay;
mod report_service;
mod station_deletion;
mod station_encoder_runner;
mod station_paths;
mod stereo_tool;

use radio_contracts::{EncoderProfileDto, EncoderSignalSource, MetadataMode, StreamCodec, StreamServerKind};

/// Une sortie MP3 128 kb/s vers un Icecast (les valeurs que les tests du C# repetent).
fn output(name: &str, host: &str, mount: &str) -> EncoderProfileDto {
    EncoderProfileDto {
        id: 0,
        station_id: 1,
        name: name.into(),
        is_enabled: true,
        server_kind: StreamServerKind::Icecast2,
        host: host.into(),
        port: 8000,
        mount: mount.into(),
        user: "source".into(),
        password: "x".into(),
        codec: StreamCodec::Mp3,
        bitrate_kbps: 128,
        sample_rate: 48_000,
        channels: 2,
        stream_name: None,
        description: None,
        genre: None,
        url: None,
        is_public: false,
        metadata_mode: MetadataMode::Delayed,
        metadata_delay_seconds: 8,
        processor_command: None,
        extra_ffmpeg_args: None,
        metadata_mount: None,
        signal_source: EncoderSignalSource::Processed,
    }
}
