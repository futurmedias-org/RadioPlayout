//! Encodeurs et now-playing.

use radio_contracts::{DateTime, EncoderProfileDto, EncoderSignalSource, MetadataMode, StreamCodec, StreamServerKind};

use crate::sync_versions;

entity! {
    /// Profil d'encodeur de flux d'une station (voir Radio.Contracts.EncoderProfileDto).
    pub struct EncoderProfileRow, table = "EncoderProfiles", auto = (id), sync = sync_versions::note_encoder_profile
    {
        pub id: i64,
        pub station_id: i32,
        pub name: String,
        pub is_enabled: bool = true,
        pub server_kind: StreamServerKind,
        pub host: String = "localhost".into(),
        pub port: i32 = 8000,
        pub mount: String = "/live".into(),
        pub user: String = "source".into(),
        pub password: String,
        pub codec: StreamCodec = StreamCodec::Mp3,
        pub bitrate_kbps: i32 = 128,
        pub sample_rate: i32 = 48000,
        pub channels: i32 = 2,
        pub stream_name: Option<String>,
        pub description: Option<String>,
        pub genre: Option<String>,
        pub url: Option<String>,
        pub is_public: bool,
        pub metadata_mode: MetadataMode = MetadataMode::Delayed,
        pub metadata_delay_seconds: i32 = 8,
        pub processor_command: Option<String>,
        pub extra_ffmpeg_args: Option<String>,
        /// Mount Icecast qui recoit les titres quand ce n'est pas celui alimente (ADR-0040) ; null = le mount alimente.
        pub metadata_mount: Option<String>,
        /// Signal pris quand Stereo Tool est integre (ADR-0041) : traite (0, defaut, valeur de la base pour les anciennes lignes) ou brut (1).
        pub signal_source: EncoderSignalSource = EncoderSignalSource::Processed,
        /// Sortie relayee (ADR-0051) : point de montage de l'Icecast local recopie tel quel (ffmpeg -c copy) vers cette cible par le processus de
        /// secours ; le serveur ne lance plus cet encodeur. Null = encodeur normal. Hors du contrat du poste : `apply` n'y touche pas, une
        /// modification de la sortie depuis le poste ne defait pas le relais.
        pub relay_from_mount: Option<String>,
        pub updated_at_utc: DateTime = DateTime::utc_now(),
    }
}

entity! {
    /// Reglages now-playing d'une station (une ligne par station ; valeurs par defaut sinon).
    pub struct NowPlayingSettingsRow, table = "NowPlayingSettings", auto = (station_id), sync = sync_versions::note_now_playing_settings
    {
        pub station_id: i32,
        pub title_format: String = "{artist} - {title}".into(),
        pub default_display: Option<String>,
        /// Types d'elements qui mettent a jour le titre, separes par des virgules (Music par defaut).
        pub kinds: String = "Music".into(),
        pub reset_on_other_kinds: bool,
        pub text_file: Option<String>,
        pub json_file: Option<String>,
        pub xml_file: Option<String>,
        pub webhook_url: Option<String>,
        pub updated_at_utc: DateTime = DateTime::utc_now(),
    }
}

impl EncoderProfileRow {
    pub fn to_dto(&self) -> EncoderProfileDto {
        EncoderProfileDto {
            id: self.id,
            station_id: self.station_id,
            name: self.name.clone(),
            is_enabled: self.is_enabled,
            server_kind: self.server_kind,
            host: self.host.clone(),
            port: self.port,
            mount: self.mount.clone(),
            user: self.user.clone(),
            password: self.password.clone(),
            codec: self.codec,
            bitrate_kbps: self.bitrate_kbps,
            sample_rate: self.sample_rate,
            channels: self.channels,
            stream_name: self.stream_name.clone(),
            description: self.description.clone(),
            genre: self.genre.clone(),
            url: self.url.clone(),
            is_public: self.is_public,
            metadata_mode: self.metadata_mode,
            metadata_delay_seconds: self.metadata_delay_seconds,
            processor_command: self.processor_command.clone(),
            extra_ffmpeg_args: self.extra_ffmpeg_args.clone(),
            metadata_mount: self.metadata_mount.clone(),
            signal_source: self.signal_source,
        }
    }

    pub fn apply(&mut self, d: &EncoderProfileDto) {
        self.name.clone_from(&d.name);
        self.is_enabled = d.is_enabled;
        self.server_kind = d.server_kind;
        self.host.clone_from(&d.host);
        self.port = d.port;
        self.mount.clone_from(&d.mount);
        self.user.clone_from(&d.user);
        self.password.clone_from(&d.password);
        self.codec = d.codec;
        self.bitrate_kbps = d.bitrate_kbps;
        self.sample_rate = d.sample_rate;
        self.channels = d.channels;
        self.stream_name.clone_from(&d.stream_name);
        self.description.clone_from(&d.description);
        self.genre.clone_from(&d.genre);
        self.url.clone_from(&d.url);
        self.is_public = d.is_public;
        self.metadata_mode = d.metadata_mode;
        self.metadata_delay_seconds = d.metadata_delay_seconds;
        self.processor_command.clone_from(&d.processor_command);
        self.extra_ffmpeg_args.clone_from(&d.extra_ffmpeg_args);
        self.metadata_mount.clone_from(&d.metadata_mount);
        self.signal_source = d.signal_source;
        self.updated_at_utc = DateTime::utc_now();
    }
}
