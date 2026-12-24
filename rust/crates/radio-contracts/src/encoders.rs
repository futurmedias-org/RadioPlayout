//! Porté de `Encoders.cs`.

use crate::media::ItemKind;
use crate::time::DateTime;
use crate::{record, wire_enum};

wire_enum! {
    pub enum StreamServerKind {
        /// Icecast 2 (SOURCE / PUT, authentification Basic, /admin/metadata).
        Icecast2 = 0,
        /// SHOUTcast v1 (port + 1, mot de passe puis en-tetes icy-*) et v2 en mode compatible (mot de passe:#id).
        Shoutcast = 1,
    }
}

wire_enum! {
    /// Codec du flux. Flac : sans perte, conteneur Ogg, le debit du profil est ignore ; sert a alimenter un traitement externe
    /// (Stereo Tool) par un mount Icecast intermediaire, jamais un flux public (ADR-0040).
    pub enum StreamCodec {
        Mp3 = 0,
        Aac = 1,
        Opus = 2,
        Flac = 3,
    }
}

wire_enum! {
    pub enum EncoderState {
        Stopped = 0,
        Connecting = 1,
        Streaming = 2,
        Retrying = 3,
        Failed = 4,
    }
}

wire_enum! {
    /// Quand envoyer le titre au serveur de streaming : jamais, tout de suite, ou apres le delai de mise en memoire tampon.
    pub enum MetadataMode {
        Off = 0,
        Immediate = 1,
        Delayed = 2,
    }
}

wire_enum! {
    /// Signal que prend un encodeur quand le traitement Stereo Tool integre est actif (ADR-0041) : traite (sortie de Stereo Tool, ou le brut
    /// pendant un bypass ou un secours) ou brut (le bus d'antenne sans traitement, aligne dans le temps). Sans traitement integre, les deux sont le bus.
    pub enum EncoderSignalSource {
        Processed = 0,
        Dry = 1,
    }
}

record! {
    /// Profil d'encodeur d'une station. ProcessorCommand : traitement externe en ligne de commande (PCM f32le stdin -> stdout), ex. un traitement en ligne de commande.
    /// MetadataMount : point de montage Icecast qui recoit les titres (/admin/metadata) quand ce n'est pas celui que l'encodeur alimente,
    /// ex. le mount public /live tenu par un traitement externe alors que l'encodeur lui pousse /live-in en FLAC ; null = le mount alimente.
    /// SignalSource (contrat 1.7) : traite ou brut quand Stereo Tool est integre au serveur (ADR-0041) ; traite par defaut.
    pub struct EncoderProfileDto {
        pub id: i64,
        pub station_id: i32,
        pub name: String,
        pub is_enabled: bool,
        pub server_kind: StreamServerKind,
        pub host: String,
        pub port: i32,
        pub mount: String,
        pub user: String,
        pub password: String,
        pub codec: StreamCodec,
        pub bitrate_kbps: i32,
        pub sample_rate: i32,
        pub channels: i32,
        pub stream_name: Option<String>,
        pub description: Option<String>,
        pub genre: Option<String>,
        pub url: Option<String>,
        pub is_public: bool,
        pub metadata_mode: MetadataMode,
        pub metadata_delay_seconds: i32,
        pub processor_command: Option<String>,
        pub extra_ffmpeg_args: Option<String>,
        pub metadata_mount: Option<String>,
        pub signal_source: EncoderSignalSource = EncoderSignalSource::Processed,
    }
}

record! {
    /// Etat d'un flux. CurrentKbps (contrat 1.7, facultatif) : debit reellement envoye sur les dernieres secondes. Restarts (contrat 1.8) : relances
    /// par le chien de garde (pipeline bloque : nouvel FFmpeg, nouvelle connexion). StalledSeconds (contrat 1.8) : le flux est BLOQUE, aucun octet
    /// envoye depuis tant de secondes ; null quand il avance (complement ADR-0013 du 2026-10-08).
    pub struct EncoderStatusDto {
        pub name: String,
        pub state: EncoderState,
        pub target: String,
        pub format: String,
        pub connected_since_utc: Option<DateTime>,
        pub bytes_sent: i64,
        pub reconnects: i32,
        pub dropped_blocks: i64,
        pub last_error: Option<String>,
        pub last_metadata: Option<String>,
        pub next_retry_utc: Option<DateTime>,
        pub current_kbps: Option<f64>,
        pub restarts: i32,
        pub stalled_seconds: Option<f64>,
    }
}

record! {
    /// Titre en cours tel qu'exporte (fichiers now-playing, webhook, metadonnees de flux).
    pub struct NowPlayingDto {
        pub station_id: i32,
        pub station_code: String,
        pub started_at_utc: DateTime,
        pub kind: ItemKind,
        pub title: String,
        pub artist: String,
        pub duration_ms: i32,
        pub display: String,
    }
}
