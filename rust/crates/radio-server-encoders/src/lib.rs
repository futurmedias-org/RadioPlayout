//! Portage de `Radio.Server.Encoders` : encodeurs, diffusion et enregistrement du serveur.
//!
//! - [`StreamEncoder`] : une prise de bus vers FFmpeg puis vers Icecast 2 / SHOUTcast, avec reconnexion, titres et chien de garde ;
//!   [`EncoderManager`] tient ceux d'une station et exporte le titre en cours.
//! - [`StreamRelay`] : un point de montage recopie vers une cible externe, sans reencoder.
//! - [`AudioLogger`] : un fichier par heure d'antenne ; [`AircheckCatalog`] les liste.
//! - [`processing`] : le routeur de signal et Stereo Tool, processus externe surveille et calibre.
//! - [`diagnostics`] : mini serveurs de streaming pour les tests et la ligne de commande.
//!
//! # Regles pour les appelants
//!
//! - **Runtime.** [`StreamEncoder`], [`EncoderManager`], [`StreamRelay`] et [`AudioLogger`] se creent dans un runtime tokio a plusieurs fils : ils
//!   gardent sa poignee, leurs autres methodes s'appellent ensuite de n'importe quel thread.
//! - **Appels bloquants.** `start` lance un processus (quelques millisecondes) ; [`AudioLogger::rotate`], [`processing::StereoToolEngine::dispose`]
//!   et [`processing::SignalRouter::dispose`] attendent un thread ou un processus : `spawn_blocking` depuis une tache async. Les `dispose` async
//!   s'en chargent eux-memes.
//! - **Arret.** Abandonner un objet arrete ce qu'il a lance, sans attendre ; `dispose` attend la fin (dernieres trames ecrites, connexions fermees).
//! - **Thread audio.** Rien ici ne tourne dessus : les prises ([`TapPcmSource`]) sont lues par des threads de ce crate.
//! - **Abonnes.** Appeles sur le thread qui leve l'evenement, sans verrou d'etat tenu : ils peuvent relire un statut, pas attendre un `dispose`.
//! - **Journal.** Par `tracing`, memes textes et memes niveaux que la version C#. Aucun mot de passe, aucune licence.
//! - **Cible `testing`** (fonctionnalite Cargo) : les membres « internal » de la version C# et le faux Stereo Tool (`testing`), pour les tests
//!   seulement.

mod aircheck_catalog;
mod audio_logger;
pub mod diagnostics;
mod encoder_manager;
mod ffmpeg_stream_encoder;
mod now_playing;
mod pcm_pump;
mod pcm_source;
pub mod processing;
mod stream_codecs;
pub mod stream_connection_tester;
mod stream_encoder;
mod stream_relay;
mod stream_sinks;
mod support;
#[cfg(feature = "testing")]
pub mod testing;

pub use aircheck_catalog::{
    AircheckCatalog, AircheckLocalHour, LoggerStatus, PLAUSIBLE_HOUR_BYTES, RemoteHours, RemoteSizes, free_bytes_for, hour_of_stem,
    same_path,
};
pub use audio_logger::{AudioLogger, AudioLoggerOptions, DEFAULT_RETENTION_DAYS, UtcNow};
pub use encoder_manager::{EncoderManager, SourceFactory};
pub use ffmpeg_stream_encoder::{EncodedHandler, FfmpegStreamEncoder};
pub use now_playing::{NowPlayingExporter, NowPlayingOptions, now_playing_formatter};
pub use pcm_pump::{PcmPump, PcmPumpOptions, PcmWriter, PumpErrorHandler};
pub use pcm_source::{BoxFuture, PcmSource, TapPcmSource, TonePcmSource};
pub use stream_codecs::{NAMES as STREAM_CODEC_NAMES, parse as parse_stream_codec, try_parse as try_parse_stream_codec};
pub use stream_encoder::{StreamEncoder, StreamEncoderOptions};
pub use stream_relay::{Relay, StreamRelay, StreamRelayOptions};
pub use stream_sinks::{IcecastSink, ShoutcastSink, SinkError, SinkFactory, SinkOptions, StreamSink, USER_AGENT, create_sink};
