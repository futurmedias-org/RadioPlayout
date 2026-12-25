use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use radio_audio::{AudioDecoderFactory, AudioEngineOptions, AudioFormat, TimeSpan};
use radio_automation::{EntryStatus, Event, PlaylistEntry};
use radio_contracts::{DateTime, EncoderProfileDto, EncoderStatusDto, LockHolderKind, TimeZone};
use radio_server_encoders::{BoxFuture, NowPlayingOptions, PcmSource, Relay, StreamEncoderOptions, StreamRelayOptions};

use crate::encoders::HouseIcecastOptions;
use crate::error::Result;
use crate::support::lock;

/// Reglages du processus de secours (ADR-0051). Les delais par defaut sont ceux de la production ; les tests les raccourcissent.
#[derive(Clone)]
pub struct SecoursOptions {
    pub ffmpeg_path: String,
    /// Codes des stations couvertes ; `None` : toutes les stations actives de la base.
    pub station_codes: Option<Vec<String>>,
    /// Icecast maison (RADIO_ICECAST_*) : la sortie locale d'une station est celle qui le vise.
    pub icecast: Option<HouseIcecastOptions>,
    /// Frequence du moteur : la meme que le serveur (--rate de « run »), sans quoi le flux changerait de frequence au passage.
    pub sample_rate: u32,
    /// Gain du signal de secours en dB, limiteur compris (pas de Stereo Tool ici : le niveau se cale a l'oreille).
    pub gain_db: f64,
    pub poll_interval: Duration,
    pub snapshot_interval: Duration,
    pub stations_interval: Duration,
    pub plan_interval: Duration,
    /// Delai avant le retour au silence quand la source est revenue : une source qui retombe aussitot retrouve le titre en cours.
    pub return_delay: TimeSpan,
    pub return_fade: TimeSpan,
    /// Au demarrage du secours, attente de la source avant de la croire perdue (serveur et secours peuvent demarrer ensemble).
    pub initial_grace: TimeSpan,
    /// En attente de source depuis ce delai : un avertissement au journal, une seule fois par episode.
    pub waiting_warning: TimeSpan,
    /// Lecture d'un instantane frais a la perte de la source : au-dela, on joue ce qu'on a (la base a peut-etre disparu aussi).
    pub loss_refresh_timeout: Duration,
    /// Heures de log a venir gardees en memoire.
    pub log_hours: i32,
    pub check_files_exist: bool,
    /// A la perte de la source, temps qu'il doit rester avant le segue de la ligne a l'antenne pour la reprendre (1 s ; le serveur : 3 s). Le secours suit l'antenne
    /// sans couture : les dernieres secondes du titre passent, et la suite part a son segue, la ou le serveur de retour la reprendra (complement ADR-0051 du
    /// 2026-11-08).
    pub restart_resume_minimum: TimeSpan,
    /// Tests : moteur audio, decodeurs, encodeurs, relais.
    pub engine: AudioEngineOptions,
    pub decoders: Option<Arc<dyn AudioDecoderFactory>>,
    pub encoder: Option<StreamEncoderOptions>,
    pub relay: StreamRelayOptions,
}

impl SecoursOptions {
    /// Suffixe du montage de secours : /radio-secours pour /radio.
    pub const MOUNT_SUFFIX: &str = "-secours";

    pub fn new(ffmpeg_path: impl Into<String>) -> Self {
        SecoursOptions {
            ffmpeg_path: ffmpeg_path.into(),
            station_codes: None,
            icecast: None,
            sample_rate: 48000,
            gain_db: 0.0,
            poll_interval: Duration::from_millis(500),
            snapshot_interval: Duration::from_secs(1),
            stations_interval: Duration::from_secs(3),
            plan_interval: Duration::from_secs(30),
            return_delay: TimeSpan::from_secs(3),
            return_fade: TimeSpan::from_secs(1),
            initial_grace: TimeSpan::from_secs(10),
            waiting_warning: TimeSpan::from_secs(60),
            loss_refresh_timeout: Duration::from_millis(400),
            log_hours: 3,
            check_files_exist: true,
            restart_resume_minimum: TimeSpan::from_secs(1),
            engine: AudioEngineOptions::default(),
            decoders: None,
            encoder: None,
            relay: StreamRelayOptions::default(),
        }
    }

    pub fn format(&self) -> AudioFormat {
        AudioFormat::new(self.sample_rate, 2)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SecoursStationInfo {
    pub id: i32,
    pub code: String,
    pub name: String,
    pub time_zone: TimeZone,
}

/// Ce que le secours lit en base toutes les secondes : playlist en cours, verrou d'antenne, sorties. Gardee en memoire si la base disparait.
#[derive(Debug, Clone)]
pub struct SecoursLive {
    pub lines: Vec<PlaylistEntry>,
    pub profiles: Vec<EncoderProfileDto>,
    /// Montage recopie, par sortie relayee.
    pub relays: BTreeMap<i64, String>,
    pub lock_kind: LockHolderKind,
    pub lock_holder: Option<String>,
    pub lock_until_utc: Option<DateTime>,
    pub read_at_utc: DateTime,
}

impl SecoursLive {
    /// La ligne a l'antenne d'apres la base : la plus recente, pendant un enchainement celle qui entre.
    pub fn on_air_line(&self) -> Option<&PlaylistEntry> {
        self.lines
            .iter()
            .rfind(|l| l.status == EntryStatus::Playing && l.started_at_utc.is_some())
    }

    /// Un studio tient l'antenne, bail en cours : le serveur n'y etait pas, le secours n'a rien a reprendre.
    pub fn studio_holds(&self, now_utc: DateTime) -> bool {
        self.lock_kind == LockHolderKind::Client && self.lock_until_utc.is_some_and(|until| until > now_utc)
    }
}

/// Une heure de log a venir, pas encore chargee dans la playlist par le serveur.
#[derive(Debug, Clone)]
pub struct SecoursLogHour {
    pub hour_start_utc: DateTime,
    pub entries: Vec<PlaylistEntry>,
    pub is_free: bool,
}

/// Ce que le secours lit moins souvent : titres (gabarit) et heures du log a venir.
#[derive(Debug, Clone)]
pub struct SecoursPlan {
    pub now_playing: NowPlayingOptions,
    pub hours: Vec<SecoursLogHour>,
    pub read_at_utc: DateTime,
    /// Heures libres recentes ou a venir, chargees ou non : le secours suit la regle de l'heure libre.
    pub free_hours: Vec<DateTime>,
}

/// Source PCM commutable d'un encodeur permanent : silence au rythme reel tant que rien n'est branche (la pompe de l'encodeur s'en charge, source muette), la prise du
/// moteur quand le secours joue. Rien a resynchroniser ni a relancer : FFmpeg et la connexion ne voient qu'un flux continu.
pub struct SwitchablePcmSource {
    format: AudioFormat,
    inner: Mutex<Option<Arc<dyn PcmSource>>>,
}

impl SwitchablePcmSource {
    pub fn new(format: AudioFormat) -> Self {
        SwitchablePcmSource {
            format,
            inner: Mutex::new(None),
        }
    }

    pub fn attach(&self, source: Option<Arc<dyn PcmSource>>) {
        *lock(&self.inner) = source;
    }

    fn inner(&self) -> Option<Arc<dyn PcmSource>> {
        lock(&self.inner).clone()
    }
}

impl PcmSource for SwitchablePcmSource {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn read(&self, destination: &mut [f32]) -> usize {
        self.inner().map_or(0, |source| source.read(destination))
    }

    fn is_live(&self) -> bool {
        self.inner().is_some_and(|source| source.is_live())
    }
}

/// L'encodeur permanent d'une station vers son montage de secours.
pub trait SecoursOutput: Send + Sync {
    fn profile(&self) -> &EncoderProfileDto;
    fn status(&self) -> EncoderStatusDto;
    fn start(&self) -> Result<()>;
    fn attach(&self, source: Option<Arc<dyn PcmSource>>);
    /// N'attend jamais.
    fn set_metadata(&self, song: &str);
    fn dispose(&self) -> BoxFuture<'_, ()>;
}

/// Depart d'une ligne, position comprise pour une reprise.
#[derive(Debug, Clone)]
pub struct LineStarted {
    pub entry: PlaylistEntry,
    pub position: TimeSpan,
}

/// Le moteur du secours, le temps d'une coupure.
pub trait SecoursPlayout: Send + Sync {
    /// Leve sur la boucle du moteur : un abonne ne doit jamais attendre.
    fn line_started(&self) -> &Event<LineStarted>;
    fn pcm(&self) -> Arc<dyn PcmSource>;
    fn current(&self) -> Option<PlaylistEntry>;
    fn position(&self) -> TimeSpan;
    fn start(&self, live: &Arc<SecoursLive>, plan: Option<&Arc<SecoursPlan>>) -> Result<()>;
    /// Heures du log pas encore dans la playlist (sans effet sur une heure deja la).
    fn add_hours(&self, hours: &[SecoursLogHour]);
    fn fade_out(&self, fade: TimeSpan);
    fn dispose(&self) -> BoxFuture<'_, ()>;
}

pub trait SecoursFactory: Send + Sync {
    fn create_output(&self, station: &SecoursStationInfo, secours_profile: EncoderProfileDto) -> Arc<dyn SecoursOutput>;
    fn create_playout(&self, station: &SecoursStationInfo) -> Result<Arc<dyn SecoursPlayout>>;
    fn create_relay(&self, station: &SecoursStationInfo, target: EncoderProfileDto, input_url: &str) -> Arc<dyn Relay>;
}
