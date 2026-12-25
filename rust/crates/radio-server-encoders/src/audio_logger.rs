use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use chrono::{NaiveDateTime, TimeDelta};
use radio_audio::{MonotonicClock, TimeSpan};
use radio_contracts::{
    ArgumentError, AudioLoggerStatusDto, DateTime, DateTimeKind, HealthStatus, StreamCodec, TimeZone, aircheck_conventions, text,
};
use tokio::runtime::Handle;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::Instrument;

use crate::aircheck_catalog::{day_of, free_bytes_for, hour_at, station_time_to_utc, stem_for};
use crate::ffmpeg_stream_encoder::FfmpegStreamEncoder;
use crate::pcm_pump::{PcmPump, PcmPumpOptions};
use crate::pcm_source::PcmSource;
use crate::stream_encoder::pause;
use crate::support::{Event, io_message, lock, round1, spawn_blocking, with_path};

/// Trente jours : le minimum legal de conservation des piges en France ; reglable de 1 a 365 jours depuis le client.
pub const DEFAULT_RETENTION_DAYS: i32 = 30;

#[derive(Clone)]
pub struct AudioLoggerOptions {
    pub root_directory: PathBuf,
    pub station_code: String,
    pub codec: StreamCodec,
    /// Debit au demarrage, un des [`aircheck_conventions::BITRATE_CHOICES`]. Modifiable a chaud ([`AudioLogger::set_bitrate_kbps`]) : le fichier
    /// suivant le prend.
    pub bitrate_kbps: i32,
    /// Retention en jours au demarrage ; les fichiers plus anciens sont supprimes a chaque rotation. Modifiable a chaud
    /// ([`AudioLogger::set_retention_days`]).
    pub retention_days: i32,
    /// En dessous de cet espace libre, l'enregistrement s'arrete (incident) plutot que de remplir le disque.
    pub min_free_bytes: i64,
    /// Periode de rotation ; une heure en production, courte dans les tests.
    pub rotation: TimeSpan,
    pub time_zone: TimeZone,
    /// Chien de garde (complement ADR-0013 du 2026-10-08) : le fichier de l'heure qui n'avance plus pendant ce delai fait relancer
    /// l'enregistrement (incident) ; [`TimeSpan::ZERO`] le desactive.
    pub stall_timeout: TimeSpan,
    pub watchdog_period: TimeSpan,
    /// Horloge de la pompe et du chien de garde (tests de longue duree).
    pub clock: MonotonicClock,
}

impl AudioLoggerOptions {
    pub fn new(root_directory: impl Into<PathBuf>, station_code: &str) -> Self {
        AudioLoggerOptions {
            root_directory: root_directory.into(),
            station_code: station_code.to_owned(),
            codec: StreamCodec::Mp3,
            bitrate_kbps: aircheck_conventions::DEFAULT_BITRATE_KBPS,
            retention_days: DEFAULT_RETENTION_DAYS,
            min_free_bytes: 2 * 1024 * 1024 * 1024,
            rotation: TimeSpan::from_secs(3600),
            time_zone: TimeZone::UTC,
            stall_timeout: TimeSpan::from_secs(10),
            watchdog_period: TimeSpan::from_secs(1),
            clock: MonotonicClock::default(),
        }
    }
}

/// Heure du serveur, en UTC (tests : heure choisie).
pub type UtcNow = Arc<dyn Fn() -> DateTime + Send + Sync>;

/// Enregistreur d'antenne (audio logger) : la meme prise de bus que les encodeurs, un fichier par heure locale
/// (<racine>/<station>/<aaaa-MM-jj>/<HH>.mp3), rotation a la frontiere de l'heure sans perte (la prise tamponne pendant le redemarrage de
/// FFmpeg), purge par anciennete, arret propre si le disque manque. Obligation legale de conservation : la retention par defaut est d'un mois
/// (30 jours), modifiable a chaud depuis le client (reglage serveur persistant), comme la qualite (128 kb/s par defaut), lue a chaque rotation
/// pour l'encodeur du nouveau fichier.
///
/// Chien de garde (complement ADR-0013 du 2026-10-08, apres deux jours de fichiers vides sans alerte) : si le fichier de l'heure n'avance plus
/// pendant [`AudioLoggerOptions::stall_timeout`], incident « logger » et relance (nouvel FFmpeg sur le meme fichier, cadence de la pompe remise
/// a zero, thread neuf si l'ancien ne tourne plus).
///
/// A creer dans un runtime tokio (son chien de garde y tourne).
pub struct AudioLogger {
    core: Arc<Core>,
    watchdog: Mutex<Option<JoinHandle<()>>>,
}

/// Fichier d'une heure : ferme (`None`), les octets qui arrivent encore sont perdus, pas ecrits ailleurs.
type HourFile = Arc<Mutex<Option<BufWriter<File>>>>;

struct Core {
    options: AudioLoggerOptions,
    ffmpeg: String,
    source: Arc<dyn PcmSource>,
    utc_now: UtcNow,
    clock: MonotonicClock,
    runtime: Handle,
    stop: CancellationToken,
    incident: Event<str>,
    /// Tenu par la rotation et par la relance, le temps d'arreter un FFmpeg : ni la pompe ni les fils de FFmpeg ne le prennent.
    recording: Mutex<Recording>,
    encoder: Mutex<Option<Arc<FfmpegStreamEncoder>>>,
    pump: Mutex<Option<Arc<PcmPump>>>,
    last_error: Arc<Mutex<Option<String>>>,
    next_rotation_ticks: AtomicI64,
    bytes: Arc<AtomicI64>,
    retention_days: AtomicI32,
    bitrate_kbps: AtomicI32,
    paused: AtomicBool,
    /// La derniere rotation n'a pas pu ouvrir son fichier.
    reopening: AtomicBool,
    restarts: AtomicI32,
    grace_until_ticks: AtomicI64,
    /// 0 = pas de blocage ; sinon derniere progression avant le blocage.
    stall_from_ticks: AtomicI64,
    watchdog: Mutex<Watchdog>,
}

#[derive(Default)]
struct Recording {
    file: Option<HourFile>,
    path: Option<PathBuf>,
    started_utc: Option<DateTime>,
    bitrate_kbps: i32,
    files_kept: i32,
}

#[derive(Default)]
struct Watchdog {
    bytes: i64,
    bytes_ticks: i64,
    next_restart_ticks: i64,
    restart_backoff_ticks: i64,
}

/// Attente au plus de la fin de l'encodage du fichier qu'on ferme (rotation, arret) : FFmpeg rend ce qu'il tient encore.
const CLOSE_DRAIN: Duration = Duration::from_secs(3);

/// Entre deux essais d'ouvrir le fichier de l'heure.
const REOPEN_SECONDS: i64 = 10;

const RETENTION_MESSAGE: &str = "Rétention entre 1 et 365 jours.";

fn out_of_range(parameter: &str, value: i32, message: &str) -> ArgumentError {
    ArgumentError(format!("{message} (Parameter '{parameter}')\nActual value was {value}."))
}

fn check_retention(parameter: &str, days: i32) -> Result<(), ArgumentError> {
    if aircheck_conventions::is_valid_retention(days) {
        Ok(())
    } else {
        Err(out_of_range(parameter, days, RETENTION_MESSAGE))
    }
}

fn check_bitrate(parameter: &str, kbps: i32) -> Result<(), ArgumentError> {
    if aircheck_conventions::is_valid_bitrate(kbps) {
        return Ok(());
    }
    let choices: Vec<String> = aircheck_conventions::BITRATE_CHOICES.iter().map(ToString::to_string).collect();
    Err(out_of_range(
        parameter,
        kbps,
        &format!("Qualité parmi {} kb/s.", choices.join(", ")),
    ))
}

impl AudioLogger {
    /// En erreur si la retention, la qualite ou le codec ne conviennent pas.
    pub fn new(options: AudioLoggerOptions, ffmpeg_path: &str, source: Arc<dyn PcmSource>) -> Result<Self, ArgumentError> {
        Self::with_time(options, ffmpeg_path, source, Arc::new(DateTime::utc_now))
    }

    /// Heure du serveur choisie (tests).
    pub fn with_time(
        options: AudioLoggerOptions,
        ffmpeg_path: &str,
        source: Arc<dyn PcmSource>,
        utc_now: UtcNow,
    ) -> Result<Self, ArgumentError> {
        check_retention("options", options.retention_days)?;
        check_bitrate("options", options.bitrate_kbps)?;
        // Les piges sont compressees (28 Mo/h a 64 kb/s, dimensionnement disque et seuil `PLAUSIBLE_HOUR_BYTES`) : le FLAC (environ 500 Mo/h) n'y a
        // pas sa place.
        if FfmpegStreamEncoder::is_lossless(options.codec) {
            return Err(ArgumentError(
                "Le logger d'antenne n'enregistre pas en FLAC : piges en MP3, AAC ou Opus (le FLAC sert à alimenter Stereo Tool, ADR-0040). (Parameter 'options')"
                    .to_owned(),
            ));
        }
        Ok(AudioLogger {
            core: Arc::new(Core {
                ffmpeg: ffmpeg_path.to_owned(),
                source,
                utc_now,
                clock: options.clock.clone(),
                runtime: Handle::current(),
                stop: CancellationToken::new(),
                incident: Event::new(),
                recording: Mutex::default(),
                encoder: Mutex::new(None),
                pump: Mutex::new(None),
                last_error: Arc::default(),
                next_rotation_ticks: AtomicI64::new(0),
                bytes: Arc::new(AtomicI64::new(0)),
                retention_days: AtomicI32::new(options.retention_days),
                bitrate_kbps: AtomicI32::new(options.bitrate_kbps),
                paused: AtomicBool::new(false),
                reopening: AtomicBool::new(false),
                restarts: AtomicI32::new(0),
                grace_until_ticks: AtomicI64::new(0),
                stall_from_ticks: AtomicI64::new(0),
                watchdog: Mutex::default(),
                options,
            }),
            watchdog: Mutex::new(None),
        })
    }

    pub fn on_incident(&self, handler: impl Fn(&str) + Send + Sync + 'static) {
        self.core.incident.subscribe(handler);
    }

    pub fn options(&self) -> &AudioLoggerOptions {
        &self.core.options
    }

    pub fn retention_days(&self) -> i32 {
        self.core.retention_days.load(Ordering::Acquire)
    }

    /// Retention en jours (1 a 365), lue par chaque purge : un changement depuis l'API prend effet a la prochaine rotation (heure ronde), jamais en
    /// cours d'heure, pour laisser le temps de corriger une saisie trop courte.
    pub fn set_retention_days(&self, value: i32) -> Result<(), ArgumentError> {
        check_retention("value", value)?;
        self.core.retention_days.store(value, Ordering::Release);
        tracing::info!("Logger d'antenne : retention {value} jours (appliquee a la prochaine rotation)");
        Ok(())
    }

    pub fn bitrate_kbps(&self) -> i32 {
        self.core.bitrate_kbps.load(Ordering::Acquire)
    }

    /// Qualite en kb/s (un des [`aircheck_conventions::BITRATE_CHOICES`]), lue par chaque rotation quand l'encodeur du nouveau fichier est cree : un
    /// changement depuis l'API vaut pour le fichier suivant (heure ronde), le fichier en cours garde son debit d'un bout a l'autre (un MP3 qui
    /// change de debit en cours de route reste lisible mais trompe les lecteurs sur la duree).
    pub fn set_bitrate_kbps(&self, value: i32) -> Result<(), ArgumentError> {
        check_bitrate("value", value)?;
        self.core.bitrate_kbps.store(value, Ordering::Release);
        tracing::info!("Logger d'antenne : qualite {value} kb/s (appliquee au prochain fichier, a la prochaine rotation)");
        Ok(())
    }

    /// Relances de l'enregistrement par le chien de garde.
    pub fn restarts(&self) -> i32 {
        self.core.restarts.load(Ordering::Acquire)
    }

    /// Secondes sans que le fichier de l'heure avance, quand le chien de garde l'a vu BLOQUE ; `None` sinon.
    pub fn stalled_seconds(&self) -> Option<f64> {
        match self.core.stall_from_ticks.load(Ordering::Acquire) {
            0 => None,
            from => Some(round1(self.core.clock.seconds_since(from))),
        }
    }

    /// Attend la fin d'une rotation en cours (quelques secondes au plus).
    pub fn status(&self) -> AudioLoggerStatusDto {
        let core = &self.core;
        let recording = lock(&core.recording);
        AudioLoggerStatusDto {
            is_recording: lock(&core.encoder).is_some() && !core.paused(),
            current_file: recording.path.as_ref().map(|p| p.display().to_string()),
            current_file_started_utc: recording.started_utc,
            bytes_written: core.bytes.load(Ordering::Acquire),
            files_kept: recording.files_kept,
            free_disk_bytes: free_bytes_for(&core.options.root_directory),
            last_error: lock(&core.last_error).clone(),
            restarts: self.restarts(),
            stalled_seconds: self.stalled_seconds(),
        }
    }

    /// Ce qui ne va pas, pour la sante et la ligne OnAir : « BLOQUÉ (05.mp3 immobile depuis 12 s, relance n° 1) », ou la raison d'un arret (disque) ;
    /// `None` quand il enregistre.
    pub fn problem(s: &AudioLoggerStatusDto) -> Option<String> {
        if let Some(seconds) = s.stalled_seconds {
            let file = s.current_file.as_deref().map(|f| file_name(Path::new(f))).unwrap_or_default();
            let restarts = if s.restarts > 0 {
                format!(", relance n° {}", s.restarts)
            } else {
                String::new()
            };
            return Some(format!("BLOQUÉ ({file} immobile depuis {seconds:.0} s{restarts})"));
        }
        if !s.is_recording {
            let error = s.last_error.as_deref().filter(|e| !text::is_blank(Some(e)));
            return Some(format!("arrêté{}", error.map(|e| format!(" : {e}")).unwrap_or_default()));
        }
        None
    }

    /// Controle de sante « logger » : degrade quand il est bloque ou arrete (le poste ecrit alors LOGGER COUPÉ).
    pub fn health(s: &AudioLoggerStatusDto) -> (HealthStatus, String) {
        match Self::problem(s) {
            Some(problem) => (HealthStatus::Degraded, problem),
            None => (HealthStatus::Ok, s.last_error.clone().unwrap_or_else(|| "enregistre".to_owned())),
        }
    }

    pub fn current_path_for(&self, utc: DateTime) -> PathBuf {
        self.core.current_path_for(utc)
    }

    /// Prochaine frontiere de rotation (heure locale ronde en production).
    pub fn next_boundary(&self, utc: DateTime) -> DateTime {
        self.core.next_boundary(utc)
    }

    /// Ouvre le premier fichier et lance l'enregistrement. Bloque le temps de lancer FFmpeg.
    pub fn start(&self) -> io::Result<()> {
        let core = &self.core;
        if lock(&core.pump).is_some() {
            return Ok(());
        }
        let now = core.clock.now();
        lock(&core.watchdog).bytes_ticks = now;
        core.grace_until_ticks.store(now + core.stall_ticks(), Ordering::Release);
        core.rotate((core.utc_now)())?;
        let frames = core.source.format().sample_rate as usize / 10;
        let (writer, rotating, failed) = (Arc::downgrade(core), Arc::downgrade(core), Arc::downgrade(core));
        let pump = Arc::new(PcmPump::new(
            "audio-logger",
            Arc::clone(&core.source),
            Box::new(move |pcm| {
                if let Some(core) = Weak::upgrade(&writer) {
                    core.write(pcm);
                }
            }),
            PcmPumpOptions {
                read_frames: frames,
                silence_frames: frames,
                sleep_ms: 20,
                clock: core.clock.clone(),
                before_tick: Some(Box::new(move || {
                    let Some(core) = Weak::upgrade(&rotating) else { return Ok(()) };
                    core.rotate_if_due((core.utc_now)())
                })),
                on_error: Some(Box::new(move |error| {
                    if let Some(core) = Weak::upgrade(&failed) {
                        core.set_error(error.to_owned());
                    }
                })),
            },
        ));
        *lock(&core.pump) = Some(Arc::clone(&pump));
        pump.start()?;
        if core.options.stall_timeout > TimeSpan::ZERO {
            *lock(&self.watchdog) = Some(core.runtime.spawn(Arc::clone(core).watchdog_loop().in_current_span()));
        }
        Ok(())
    }

    /// Ferme le fichier courant et en ouvre un nouveau pour l'instant donne. Purge les anciens. Public pour les tests.
    pub fn rotate(&self, now_utc: DateTime) -> io::Result<()> {
        self.core.rotate(now_utc)
    }

    /// Un tour du chien de garde.
    #[cfg(any(test, feature = "testing"))]
    pub fn check_liveness(&self) -> io::Result<()> {
        self.core.check_liveness()
    }

    /// Supprime les dossiers-jours plus vieux que la retention courante. Rend le nombre de fichiers gardes. Public pour les tests.
    pub fn purge(&self) -> io::Result<i32> {
        self.core.purge(&mut lock(&self.core.recording))
    }

    /// Arrete l'enregistrement, ecrit la fin du fichier et le ferme.
    pub async fn dispose(&self) {
        self.core.stop.cancel();
        let watchdog = lock(&self.watchdog).take();
        if let Some(watchdog) = watchdog {
            // Une tache qui a panique est une tache finie.
            drop(watchdog.await);
        }
        let core = Arc::clone(&self.core);
        let closing = spawn_blocking(move || {
            let pump = lock(&core.pump).take();
            if let Some(pump) = pump {
                pump.dispose();
            }
            core.close_current(&mut lock(&core.recording));
        });
        drop(closing.await);
    }
}

impl Drop for AudioLogger {
    fn drop(&mut self) {
        self.core.stop.cancel();
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

impl Core {
    fn paused(&self) -> bool {
        self.paused.load(Ordering::Acquire)
    }

    fn set_error(&self, error: String) {
        *lock(&self.last_error) = Some(error);
    }

    fn stall_ticks(&self) -> i64 {
        self.clock.ticks_for(self.options.stall_timeout)
    }

    fn seconds(&self, ticks: i64) -> f64 {
        ticks as f64 / self.clock.frequency() as f64
    }

    fn local(&self, utc: DateTime) -> NaiveDateTime {
        utc.in_zone(self.options.time_zone).naive()
    }

    fn current_path_for(&self, utc: DateTime) -> PathBuf {
        let local = self.local(utc);
        let extension = match self.options.codec {
            StreamCodec::Aac => "aac",
            StreamCodec::Opus | StreamCodec::Flac => "ogg",
            _ => "mp3",
        };
        let hourly = self.options.rotation >= TimeSpan::from_secs(3600);
        let name = if hourly {
            let (date, hour) = hour_at(utc, self.options.time_zone);
            stem_for(date, hour, self.options.time_zone)
        } else {
            local.format("%H%M%S").to_string()
        };
        self.options
            .root_directory
            .join(&self.options.station_code)
            .join(local.format("%Y-%m-%d").to_string())
            .join(format!("{name}.{extension}"))
    }

    fn next_boundary(&self, utc: DateTime) -> DateTime {
        let period = self.options.rotation.ticks();
        let local = DateTime::new(self.local(utc), DateTimeKind::Unspecified);
        // Au temps qui passe, pas a l'heure affichee : au passage a l'heure d'hiver, l'heure repetee a deux fichiers (le C# en mettait deux heures dans un).
        if period <= TimeSpan::from_secs(3600).ticks() {
            return DateTime::from_ticks(utc.ticks() + period - local.ticks() % period, utc.kind());
        }
        let next = DateTime::from_ticks((local.ticks() / period + 1) * period, DateTimeKind::Unspecified);
        station_time_to_utc(next.naive(), self.options.time_zone)
            .unwrap_or_else(|| DateTime::from_ticks(utc.ticks() + period - utc.ticks() % period, utc.kind()))
    }

    /// Thread de la pompe.
    fn write(&self, pcm: &[u8]) {
        if self.paused() {
            return;
        }
        let encoder = lock(&self.encoder).clone();
        if let Some(encoder) = encoder.filter(|e| e.is_running()) {
            // En erreur : FFmpeg s'est arrete, le chien de garde s'en charge.
            drop(encoder.write_pcm(pcm));
        }
    }

    /// Thread de la pompe, a chaque tour. Une rotation qui n'a pas pu ouvrir son fichier (disque en lecture seule un instant, droits, partage
    /// absent) se reessaie toutes les [`REOPEN_SECONDS`] : la version C# attendait l'heure suivante, sans rien enregistrer ni rien dire au
    /// journal (le chien de garde ne juge qu'un fichier ouvert).
    fn rotate_if_due(&self, now_utc: DateTime) -> io::Result<()> {
        if now_utc.ticks() < self.next_rotation_ticks.load(Ordering::Acquire) {
            return Ok(());
        }
        let Err(error) = self.rotate(now_utc) else {
            if self.reopening.swap(false, Ordering::AcqRel) && !self.paused() {
                tracing::info!("Logger d'antenne : fichier ouvert, reprise");
                *lock(&self.last_error) = None;
            }
            return Ok(());
        };
        // Fichier ouvert mais FFmpeg absent : le chien de garde s'en charge.
        if lock(&self.recording).file.is_none() {
            let retry = now_utc.ticks() + REOPEN_SECONDS * TimeSpan::TICKS_PER_SECOND;
            self.next_rotation_ticks.fetch_min(retry, Ordering::AcqRel);
            if !self.reopening.swap(true, Ordering::AcqRel) {
                tracing::warn!(
                    "Logger d'antenne : {} ; nouvel essai toutes les {REOPEN_SECONDS} s",
                    io_message(&error)
                );
            }
        }
        Err(error)
    }

    fn rotate(&self, now_utc: DateTime) -> io::Result<()> {
        let mut recording = lock(&self.recording);
        self.close_current(&mut recording);
        self.next_rotation_ticks
            .store(self.next_boundary(now_utc).ticks(), Ordering::Release);
        self.purge(&mut recording)?;
        let free = free_bytes_for(&self.options.root_directory);
        let minimum = self.options.min_free_bytes;
        if free >= 0 && free < minimum {
            // Un seul incident par episode : on reessaie a chaque rotation, en silence tant que rien ne change.
            let was_paused = self.paused.swap(true, Ordering::AcqRel);
            const MB: i64 = 1024 * 1024;
            let message = format!(
                "Logger d'antenne suspendu : {} Mo libres sous le minimum ({} Mo)",
                free / MB,
                minimum / MB
            );
            self.set_error(message.clone());
            if !was_paused {
                tracing::error!("{message}");
                self.incident.raise(&message);
            }
            return Ok(());
        }
        if self.paused.swap(false, Ordering::AcqRel) {
            tracing::info!("Logger d'antenne : espace disque retabli, reprise");
            *lock(&self.last_error) = None;
        }
        let path = self.current_path_for(now_utc);
        if let Some(directory) = path.parent() {
            with_path(directory, std::fs::create_dir_all(directory))?;
        }
        let opened = with_path(&path, OpenOptions::new().append(true).create(true).open(&path))?;
        let file: HourFile = Arc::new(Mutex::new(Some(BufWriter::with_capacity(64 * 1024, opened))));
        recording.file = Some(Arc::clone(&file));
        recording.path = Some(path.clone());
        recording.started_utc = Some(now_utc);
        recording.bitrate_kbps = self.bitrate_kbps.load(Ordering::Acquire); // la qualite du moment, figee pour toute la duree de ce fichier
        self.start_encoder(&file, recording.bitrate_kbps)?;
        // Le nouveau FFmpeg a le temps de rendre sa premiere trame avant que le chien de garde ne juge.
        self.grace_until_ticks
            .fetch_max(self.clock.now() + self.stall_ticks(), Ordering::AcqRel);
        tracing::info!(
            "Logger d'antenne : {} ({})",
            path.display(),
            FfmpegStreamEncoder::describe(self.options.codec, recording.bitrate_kbps)
        );
        Ok(())
    }

    /// Encodeur du fichier courant, au debit du fichier (sous `recording`). Il n'ecrit que dans ce fichier-la : ses dernieres trames, rendues
    /// pendant son arret a la rotation, ne peuvent pas atterrir au debut du fichier suivant.
    fn start_encoder(&self, file: &HourFile, bitrate_kbps: i32) -> io::Result<()> {
        let (file, bytes, last_error) = (Arc::clone(file), Arc::clone(&self.bytes), Arc::clone(&self.last_error));
        let on_encoded = Arc::new(move |data: &[u8]| {
            // Fichier deja ferme (vidange trop longue) : les octets sont perdus, pas ecrits ailleurs.
            let mut file = lock(&file);
            let Some(file) = file.as_mut() else { return };
            match file.write_all(data) {
                Ok(()) => {
                    bytes.fetch_add(data.len() as i64, Ordering::AcqRel);
                }
                Err(error) => *lock(&last_error) = Some(io_message(&error)),
            }
        });
        let encoder = Arc::new(FfmpegStreamEncoder::new(
            &self.ffmpeg,
            self.source.format(),
            self.options.codec,
            bitrate_kbps,
            on_encoded,
            None,
            None,
        ));
        let (stop, last_error) = (self.stop.clone(), Arc::clone(&self.last_error));
        encoder.on_exited(move |reason| {
            if !stop.is_cancelled() {
                *lock(&last_error) = Some(reason.to_owned());
                tracing::warn!("Logger d'antenne : {reason}");
            }
        });
        encoder.start()?;
        *lock(&self.encoder) = Some(encoder);
        Ok(())
    }

    fn close_current(&self, recording: &mut Recording) {
        // Fin propre : les dernieres trames du fichier (jusqu'a 1 s de son retenue par le FFmpeg 5.1 de Debian) y sont ecrites avant sa fermeture.
        let encoder = lock(&self.encoder).take();
        if let Some(encoder) = encoder {
            encoder.stop_after(CLOSE_DRAIN);
        }
        let file = recording.file.take().and_then(|f| lock(&f).take());
        if let Some(mut file) = file {
            // Disque plein ou en panne : rien d'autre a faire, la suite s'en apercevra.
            drop(file.flush().and_then(|()| file.get_ref().sync_all()));
        }
    }

    // ------------------------------------------------------------------ chien de garde (complement ADR-0013 du 2026-10-08)

    async fn watchdog_loop(self: Arc<Self>) {
        while pause(self.options.watchdog_period, &self.stop).await {
            let core = Arc::clone(&self);
            // Une relance arrete FFmpeg : elle peut durer.
            if let Ok(Err(error)) = spawn_blocking(move || core.check_liveness()).await {
                tracing::warn!("Logger d'antenne : chien de garde : {}", io_message(&error));
            }
        }
    }

    /// Un tour du chien de garde : les octets rendus par FFmpeg pour le fichier de l'heure doivent avancer (la pompe donne du silence quand le bus
    /// se tait : le fichier grossit toujours). Suspendu pour disque plein : rien a juger (incident deja leve).
    fn check_liveness(&self) -> io::Result<()> {
        if self.stop.is_cancelled() {
            return Ok(());
        }
        let mut w = lock(&self.watchdog);
        let now = self.clock.now();
        let stall_ticks = self.stall_ticks();
        let bytes = self.bytes.load(Ordering::Acquire);
        // Pendant la grace qui suit une relance, des octets peuvent encore venir de l'ancien FFmpeg (fin de son encodage a l'arret) : ils ne
        // prouvent pas que l'enregistrement est reparti.
        let in_grace = now < self.grace_until_ticks.load(Ordering::Acquire);
        if bytes != w.bytes {
            w.bytes = bytes;
            w.bytes_ticks = now;
            let from = self.stall_from_ticks.load(Ordering::Acquire);
            if !in_grace && from != 0 {
                self.stall_from_ticks.store(0, Ordering::Release);
                w.restart_backoff_ticks = 0;
                w.next_restart_ticks = 0;
                let file = lock(&self.recording).path.as_deref().map(file_name).unwrap_or_default();
                let message = format!(
                    "Logger d'antenne rétabli : {file} avance de nouveau après {:.0} s de blocage ({} relance(s) au total)",
                    self.seconds(now - from),
                    self.restarts.load(Ordering::Acquire)
                );
                tracing::info!("{message}");
                *lock(&self.last_error) = None;
                self.incident.raise(&message);
            }
            return Ok(());
        }
        let (active, file) = {
            let recording = lock(&self.recording);
            (
                !self.paused() && recording.file.is_some(),
                recording.path.as_deref().map(file_name).unwrap_or_default(),
            )
        };
        if !active {
            w.bytes_ticks = now;
            return Ok(());
        }
        if in_grace || now - w.bytes_ticks <= stall_ticks {
            return Ok(());
        }

        let new_episode = self
            .stall_from_ticks
            .compare_exchange(0, w.bytes_ticks, Ordering::AcqRel, Ordering::Acquire)
            .is_ok();
        if now < w.next_restart_ticks {
            return Ok(()); // relance recente sans effet : on espace les suivantes
        }
        let n = self.restarts.fetch_add(1, Ordering::AcqRel) + 1;
        let message = format!(
            "Logger d'antenne BLOQUÉ : {file} n'avance plus depuis {:.0} s ; relance n° {n} de l'enregistrement",
            self.seconds(now - w.bytes_ticks)
        );
        tracing::warn!("{message}");
        self.set_error(message.clone());
        if new_episode {
            self.incident.raise(&message);
        }
        self.restart_pipeline()?;
        let after = self.clock.now();
        self.grace_until_ticks.store(after + stall_ticks, Ordering::Release);
        w.restart_backoff_ticks = match w.restart_backoff_ticks {
            0 => 2 * stall_ticks,
            backoff => (backoff * 2).min(self.clock.ticks_for(TimeSpan::from_secs(60))),
        };
        w.next_restart_ticks = after + w.restart_backoff_ticks;
        Ok(())
    }

    /// Pompe remise a zero (thread neuf si l'ancien ne tourne plus) et FFmpeg neuf sur le meme fichier, au debit du fichier.
    fn restart_pipeline(&self) -> io::Result<()> {
        let pump = lock(&self.pump).clone();
        if let Some(pump) = pump {
            pump.resync();
            let age = pump.beat_age_ms();
            if age as f64 > self.options.stall_timeout.total_milliseconds() {
                tracing::error!("Logger d'antenne : la pompe PCM ne tourne plus depuis {age} ms : nouveau thread");
                pump.replace_thread()?;
            }
        }
        let recording = lock(&self.recording);
        let Some(file) = recording.file.as_ref().filter(|_| !self.paused() && !self.stop.is_cancelled()) else {
            return Ok(());
        };
        let old = lock(&self.encoder).take();
        if let Some(old) = old {
            old.stop();
        }
        if let Some(open) = lock(file).as_mut() {
            // Disque en panne : les prochaines ecritures le diront.
            drop(open.flush());
        }
        // Le fichier est ouvert en ajout : les trames du nouvel FFmpeg suivent celles de l'ancien.
        if let Err(error) = self.start_encoder(file, recording.bitrate_kbps) {
            self.set_error(format!("ffmpeg : {}", io_message(&error)));
        }
        Ok(())
    }

    fn purge(&self, recording: &mut Recording) -> io::Result<i32> {
        let root = self.options.root_directory.join(&self.options.station_code);
        let mut kept = 0;
        if root.is_dir() {
            let retention = self.retention_days.load(Ordering::Acquire);
            let limit = self.local((self.utc_now)()).date() - TimeDelta::days(retention.into());
            for entry in with_path(&root, std::fs::read_dir(&root))? {
                let directory = with_path(&root, entry)?.path();
                if !directory.is_dir() {
                    continue;
                }
                if day_of(&directory).is_some_and(|day| day < limit) {
                    match with_path(&directory, std::fs::remove_dir_all(&directory)) {
                        Ok(()) => tracing::info!("Logger d'antenne : purge de {}", directory.display()),
                        Err(error) => self.set_error(format!("purge : {error}")),
                    }
                    continue;
                }
                let files = with_path(&directory, std::fs::read_dir(&directory))?;
                kept += files.flatten().filter(|f| !f.path().is_dir()).count() as i32;
            }
        }
        recording.files_kept = kept;
        Ok(kept)
    }
}
