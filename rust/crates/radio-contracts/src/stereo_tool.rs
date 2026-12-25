//! Porté de `StereoTool.cs`.

use crate::encoders::{EncoderSignalSource, EncoderStatusDto, MetadataMode, StreamCodec, StreamServerKind};
use crate::time::DateTime;
use crate::{record, wire_enum};

wire_enum! {
    /// Etat du traitement Stereo Tool integre au serveur (ADR-0041), tel que l'entendent les encodeurs « traité » :
    /// - `Off` : traitement integre desactive (les encodeurs prennent le bus tel quel).
    /// - `Processed` : TRAITÉ, la sortie de Stereo Tool part a l'antenne.
    /// - `Bypass` : BYPASS demande par un operateur, le brut (aligne) part a l'antenne, Stereo Tool continue de tourner.
    /// - `Failsafe` : SECOURS BRUT automatique, Stereo Tool absent, arrete, bloque ou desaligne ; il est relance.
    /// - `Starting` : demarrage ou redemarrage voulu (preset, licence) : brut le temps que Stereo Tool soit pret et mesure.
    pub enum ProcessingState {
        Off = 0,
        Processed = 1,
        Bypass = 2,
        Failsafe = 3,
        Starting = 4,
    }
}

record! {
    /// Un preset Stereo Tool (.sts) garde par le serveur : nom d'origine, fichier stocke, depot, taille, empreinte SHA-256.
    pub struct StereoToolStsDto {
        pub name: String,
        pub file_name: String,
        pub uploaded_at_utc: DateTime,
        pub uploaded_by: Option<String>,
        pub size_bytes: i64,
        pub sha256: String,
        pub is_active: bool,
    }
}

record! {
    /// Etat du traitement Stereo Tool integre (GET S/stereotool, message WebSocket « stereotool »). La licence n'est jamais renvoyee :
    /// `licence_suffix` = ses quatre derniers caracteres, `licence_text` = la phrase a afficher.
    pub struct StereoToolStatusDto {
        pub enabled: bool,
        pub state: ProcessingState,
        /// « TRAITÉ », « BYPASS », « SECOURS BRUT », « DÉMARRAGE », « DÉSACTIVÉ ».
        pub state_label: String,
        /// Phrase d'explication (« Stereo Tool ne répond plus : redémarrage en cours »).
        pub detail: String,
        pub bypass_requested: bool,
        pub process_running: bool,
        pub binary_found: bool,
        pub binary_path: Option<String>,
        pub web_port: Option<i32>,
        pub ui_available: bool,
        pub latency_ms: Option<f64>,
        pub output_delay_ms: f64,
        pub margin_ms: Option<f64>,
        pub restarts: i32,
        pub state_since_utc: Option<DateTime>,
        pub last_error: Option<String>,
        pub active_sts: Option<StereoToolStsDto>,
        pub licence_registered: bool,
        pub licence_suffix: Option<String>,
        pub licence_updated_utc: Option<DateTime>,
        pub licence_text: String,
    }
}

record! {
    /// Bypass du traitement (POST S/stereotool/bypass) : vrai = brut a l'antenne, Stereo Tool continue de tourner.
    pub struct StereoToolBypassRequest {
        pub bypass: bool,
    }
}

record! {
    /// Licence Stereo Tool (PUT S/stereotool/licence) : ecriture seule, jamais relue.
    pub struct StereoToolLicenceRequest {
        pub key: String,
    }
}

record! {
    /// Resultat du depot d'un preset : le preset garde, les avertissements de la verification (indulgente), la phrase a afficher.
    pub struct StereoToolStsUploadResultDto {
        pub sts: StereoToolStsDto,
        pub warnings: Vec<String>,
        pub message: String,
    }
}

record! {
    /// Ticket a usage unique de l'interface web de Stereo Tool (POST S/stereotool/ui-ticket) : `url` (relative a la base de l'API)
    /// contient le ticket ; ouverte dans le navigateur integre du poste, elle l'echange contre un cookie de session (HttpOnly, Secure, limite au chemin).
    pub struct StereoToolUiTicketDto {
        pub url: String,
        pub expires_utc: DateTime,
    }
}

record! {
    /// Une sortie de diffusion (Icecast 2 / SHOUTcast) vue du poste (GET S/outputs) : le profil d'encodeur sans son mot de passe
    /// (`password_set` dit seulement s'il y en a un), et l'etat du flux quand le serveur le fait tourner.
    pub struct BroadcastOutputDto {
        pub id: i64,
        pub name: String,
        pub is_enabled: bool,
        pub server_kind: StreamServerKind,
        pub host: String,
        pub port: i32,
        pub mount: String,
        pub user: String,
        pub password_set: bool,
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
        pub metadata_mount: Option<String>,
        pub signal_source: EncoderSignalSource,
        pub status: Option<EncoderStatusDto>,
    }
}

record! {
    /// Creation ou modification d'une sortie (PUT S/outputs, POST S/outputs/test) : `password` null = inchange (ou celui de la sortie
    /// `id` pour un test), sinon remplace. Les reglages avances de la ligne de commande (processeur externe, arguments FFmpeg) sont gardes.
    pub struct BroadcastOutputUpsertDto {
        pub id: i64,
        pub name: String,
        pub is_enabled: bool,
        pub server_kind: StreamServerKind,
        pub host: String,
        pub port: i32,
        pub mount: String,
        pub user: String,
        pub password: Option<String>,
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
        pub metadata_mount: Option<String>,
        pub signal_source: EncoderSignalSource,
    }
}

wire_enum! {
    /// Issue d'un test de connexion a un serveur de diffusion.
    pub enum OutputTestOutcome {
        Ok = 0,
        AuthRefused = 1,
        MountInUse = 2,
        DnsFailure = 3,
        Timeout = 4,
        ConnectionRefused = 5,
        Rejected = 6,
        Unexpected = 7,
        AlreadyStreaming = 8,
        Invalid = 9,
    }
}

record! {
    /// Resultat d'un test de connexion : la phrase a afficher (francais), le detail technique, la duree.
    pub struct OutputTestResultDto {
        pub success: bool,
        pub outcome: OutputTestOutcome,
        pub message: String,
        pub detail: Option<String>,
        pub elapsed_ms: i32,
    }
}
