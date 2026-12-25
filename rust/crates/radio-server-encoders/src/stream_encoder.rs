use std::io;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use radio_audio::{MonotonicClock, TimeSpan, stopwatch};
use radio_contracts::{DateTime, EncoderProfileDto, EncoderState, EncoderStatusDto, MetadataMode, StreamCodec, StreamServerKind, text};
use tokio::runtime::Handle;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::Instrument;

use crate::ffmpeg_stream_encoder::FfmpegStreamEncoder;
use crate::pcm_pump::{PcmPump, PcmPumpOptions};
use crate::pcm_source::PcmSource;
use crate::stream_sinks::{SinkError, SinkFactory, SinkOptions, StreamSink, create_sink};
use crate::support::{ByteQueue, Event, io_message, lock, round1, spawn_blocking};

/// Reglages d'un encodeur.
#[derive(Clone)]
pub struct StreamEncoderOptions {
    pub connect_timeout: TimeSpan,
    pub max_backoff: TimeSpan,
    pub pump_ms: i32,
    pub queue_seconds: i32,
    /// Chien de garde (complement ADR-0013 du 2026-10-08) : un flux connecte qui n'envoie plus aucun octet, ou un FFmpeg que la pompe n'alimente
    /// plus, pendant ce delai est relance (nouvel FFmpeg, cadence remise a zero, nouvelle connexion) ; [`TimeSpan::ZERO`] le desactive.
    pub stall_timeout: TimeSpan,
    pub watchdog_period: TimeSpan,
    /// Horloge de la pompe et du chien de garde (tests de longue duree).
    pub clock: MonotonicClock,
    /// Attente des premiers octets de FFmpeg avant une connexion (voir [`StreamEncoder`]) ; au-dela, la connexion part quand meme.
    pub first_bytes_timeout: TimeSpan,
}

impl Default for StreamEncoderOptions {
    fn default() -> Self {
        StreamEncoderOptions {
            connect_timeout: TimeSpan::from_secs(10),
            max_backoff: TimeSpan::from_secs(60),
            pump_ms: 20,
            queue_seconds: 6,
            stall_timeout: TimeSpan::from_secs(5),
            watchdog_period: TimeSpan::from_secs(1),
            clock: MonotonicClock::default(),
            first_bytes_timeout: TimeSpan::from_secs(2),
        }
    }
}

/// Un flux : pompe PCM au rythme reel (prise de bus ou silence si le bus ne rend rien), FFmpeg, file d'octets bornee, connexion serveur avec
/// reconnexion a recul exponentiel (1, 2, 4... 60 s) sans jamais bloquer la pompe, metadonnees immediates ou differees. Rien ne remonte vers
/// l'antenne : tout finit dans le statut.
///
/// Chiens de garde (complement ADR-0013 du 2026-10-08, apres deux jours de flux mort sans alerte) : octets envoyes et alimentation de FFmpeg
/// surveilles chaque seconde (relance au-dela de [`StreamEncoderOptions::stall_timeout`], comptee dans `restarts`) ; fermeture de la connexion
/// par le serveur detectee tout de suite ([`StreamSink::closed`]) ; titres refuses par le serveur (« source inexistante ») verifies, puis
/// reconnexion.
///
/// Prise du montage (ADR-0051, complement du 2026-11-05) : une connexion fait basculer les auditeurs du flux de secours (fallback-override),
/// elle ne part donc qu'avec du son a envoyer. [`start`](Self::start) ne bloque jamais : sur une source qui n'a pas encore de son
/// ([`PcmSource::wait_for_sound`]), FFmpeg, la pompe et la connexion attendent en tache de fond (etat « connexion »), et la connexion attend
/// ensuite les premiers octets de FFmpeg. Ces deux attentes sont bornees.
///
/// A creer dans un runtime tokio a plusieurs fils : ses taches y tournent. Les autres appels se font de n'importe quel thread. L'abandonner
/// arrete tout, mais seul [`dispose`](Self::dispose) attend la fin.
pub struct StreamEncoder {
    core: Arc<Core>,
}

struct Core {
    profile: EncoderProfileDto,
    ffmpeg: String,
    source: Arc<dyn PcmSource>,
    sink_factory: SinkFactory,
    options: StreamEncoderOptions,
    clock: MonotonicClock,
    runtime: Handle,
    queue: Arc<ByteQueue>,
    stop: CancellationToken,
    status_changed: Event<EncoderStatusDto>,
    incident: Event<str>,
    status: Mutex<Status>,
    started: AtomicBool,
    tasks: Mutex<Tasks>,
    /// FFmpeg courant et son numero ; `replacing` est tenu pendant qu'on le remplace.
    encoder: Mutex<Option<(u64, Arc<FfmpegStreamEncoder>)>>,
    encoders: AtomicU64,
    replacing: Mutex<()>,
    pump: Mutex<Option<Arc<PcmPump>>>,
    metadata: Mutex<Option<CancellationToken>>,
    metadata_rejections: AtomicI32,
    bytes_sent: AtomicI64,
    pcm_bytes_fed: AtomicI64,
    restarts: AtomicI32,
    /// Connexion en cours (annulee par le chien de garde ou par la verification des titres) et raison de la coupure demandee.
    session: Mutex<Session>,
    streaming_since_ticks: AtomicI64,
    /// 0 = pas de blocage en cours ; sinon derniere progression avant le blocage.
    stall_from_ticks: AtomicI64,
    watchdog: Mutex<Watchdog>,
}

struct Status {
    state: EncoderState,
    connected_since: Option<DateTime>,
    next_retry: Option<DateTime>,
    reconnects: i32,
    last_error: Option<String>,
    last_song: Option<String>,
    rate_ticks: i64,
    rate_bytes: i64,
    rate_kbps: f64,
}

#[derive(Default)]
struct Tasks {
    starting: Option<JoinHandle<()>>,
    network: Option<JoinHandle<()>>,
    watchdog: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct Session {
    current: Option<CancellationToken>,
    drop_reason: Option<String>,
}

#[derive(Default)]
struct Watchdog {
    sent: i64,
    sent_ticks: i64,
    fed: i64,
    fed_ticks: i64,
    grace_until_ticks: i64,
    next_restart_ticks: i64,
    restart_backoff_ticks: i64,
    episode_while_streaming: bool,
}

/// Fin d'une connexion.
enum SessionEnd {
    /// L'encodeur s'arrete.
    Stopped,
    /// Le serveur a ferme la connexion source (FIN ou reset).
    Closed(String),
    Failed(String),
}

impl StreamEncoder {
    /// Un flux vers le serveur du profil.
    pub fn new(profile: EncoderProfileDto, ffmpeg_path: &str, source: Arc<dyn PcmSource>, options: StreamEncoderOptions) -> Self {
        let sinks = profile_sinks(&profile, options.connect_timeout);
        Self::with_sinks(profile, ffmpeg_path, source, sinks, options)
    }

    /// Connexions fournies par `sink_factory` : une par tentative, une par titre.
    pub fn with_sinks(
        profile: EncoderProfileDto,
        ffmpeg_path: &str,
        source: Arc<dyn PcmSource>,
        sink_factory: SinkFactory,
        options: StreamEncoderOptions,
    ) -> Self {
        let queue = queue_for(&profile, options.queue_seconds);
        StreamEncoder {
            core: Arc::new(Core {
                ffmpeg: ffmpeg_path.to_owned(),
                source,
                sink_factory,
                clock: options.clock.clone(),
                options,
                runtime: Handle::current(),
                queue: Arc::new(queue),
                stop: CancellationToken::new(),
                status_changed: Event::new(),
                incident: Event::new(),
                status: Mutex::new(Status {
                    state: EncoderState::Stopped,
                    connected_since: None,
                    next_retry: None,
                    reconnects: 0,
                    last_error: None,
                    last_song: None,
                    rate_ticks: 0,
                    rate_bytes: 0,
                    rate_kbps: 0.0,
                }),
                started: AtomicBool::new(false),
                tasks: Mutex::default(),
                encoder: Mutex::new(None),
                encoders: AtomicU64::new(0),
                replacing: Mutex::new(()),
                pump: Mutex::new(None),
                metadata: Mutex::new(None),
                metadata_rejections: AtomicI32::new(0),
                bytes_sent: AtomicI64::new(0),
                pcm_bytes_fed: AtomicI64::new(0),
                restarts: AtomicI32::new(0),
                session: Mutex::default(),
                streaming_since_ticks: AtomicI64::new(0),
                stall_from_ticks: AtomicI64::new(0),
                watchdog: Mutex::default(),
                profile,
            }),
        }
    }

    pub fn profile(&self) -> &EncoderProfileDto {
        &self.core.profile
    }

    pub fn on_status_changed(&self, handler: impl Fn(&EncoderStatusDto) + Send + Sync + 'static) {
        self.core.status_changed.subscribe(handler);
    }

    /// Blocage detecte hors connexion (FFmpeg plus alimente pendant une reconnexion) : le flux connecte, lui, passe en reconnexion et l'hote leve
    /// l'incident « flux coupe » sur ce changement d'etat. Message pret a afficher.
    pub fn on_incident(&self, handler: impl Fn(&str) + Send + Sync + 'static) {
        self.core.incident.subscribe(handler);
    }

    /// Octets PCM donnes a FFmpeg depuis le demarrage (diagnostic du chien de garde).
    pub fn pcm_bytes_fed(&self) -> i64 {
        self.core.pcm_bytes_fed.load(Ordering::Acquire)
    }

    /// Relances par le chien de garde.
    pub fn restarts(&self) -> i32 {
        self.core.restarts.load(Ordering::Acquire)
    }

    /// Secondes sans octet envoye quand le flux est BLOQUE (detecte par le chien de garde), `None` sinon.
    pub fn stalled_seconds(&self) -> Option<f64> {
        self.core.stalled_seconds()
    }

    pub fn status(&self) -> EncoderStatusDto {
        self.core.status_of(&mut lock(&self.core.status))
    }

    /// Demarre le flux, sans jamais attendre : une source sans son encore retient FFmpeg, la pompe et la connexion, pas l'appelant. En erreur si
    /// FFmpeg ne se lance pas.
    pub fn start(&self) -> io::Result<()> {
        let core = &self.core;
        if core.started.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        let Some(sound) = core.source.wait_for_sound() else {
            return core.start_now();
        };
        let (name, target) = (&core.profile.name, target_text(&core.profile));
        tracing::info!("Encodeur {name} : attend le premier son de sa prise avant de prendre {target}");
        core.set_state(EncoderState::Connecting, None);
        let waiting = Arc::clone(core);
        lock(&core.tasks).starting = Some(
            core.runtime.spawn(
                async move {
                    tokio::select! {
                        () = waiting.stop.cancelled() => return, // arrete avant d'avoir commence
                        () = sound => {}
                    }
                    if let Err(error) = waiting.start_now() {
                        let error = io_message(&error);
                        tracing::error!("Encodeur {} : demarrage impossible : {error}", waiting.profile.name);
                        waiting.set_state(EncoderState::Failed, Some(&format!("démarrage impossible : {error}")));
                    }
                }
                .in_current_span(),
            ),
        );
        Ok(())
    }

    /// Nouveau titre : envoye tout de suite, apres le delai du profil, ou jamais selon `metadata_mode`. Un titre en attente est remplace.
    pub fn set_metadata(&self, song: &str) {
        lock(&self.core.status).last_song = Some(song.to_owned());
        if let Some(delay) = metadata_delay(&self.core.profile) {
            self.core.schedule_metadata(song.to_owned(), delay);
        }
    }

    /// Un tour du chien de garde.
    #[cfg(any(test, feature = "testing"))]
    pub fn check_liveness(&self) -> io::Result<()> {
        self.core.check_liveness()
    }

    /// Arrete le flux et attend la fin de tout ce qu'il a lance.
    pub async fn dispose(&self) {
        let core = Arc::clone(&self.core);
        core.stop.cancel();
        core.queue.complete();
        // Une tache qui a panique est une tache finie.
        let starting = lock(&core.tasks).starting.take();
        if let Some(task) = starting {
            drop(task.await);
        }
        let running = std::mem::take(&mut *lock(&core.tasks));
        for task in [running.network, running.watchdog].into_iter().flatten() {
            drop(task.await);
        }
        drop(spawn_blocking(move || core.stop_audio()).await);
        self.core.set_state(EncoderState::Stopped, None);
    }
}

impl Drop for StreamEncoder {
    fn drop(&mut self) {
        self.core.stop.cancel();
        self.core.queue.complete();
    }
}

impl Core {
    fn status_of(&self, s: &mut Status) -> EncoderStatusDto {
        // Debit reel (contrat 1.7) : octets envoyes depuis la lecture precedente, echantillonne au plus une fois par seconde.
        let (now, bytes) = (stopwatch::timestamp(), self.bytes_sent.load(Ordering::Acquire));
        let elapsed = (now - s.rate_ticks) as f64 / stopwatch::FREQUENCY as f64;
        if s.rate_ticks == 0 {
            s.rate_ticks = now;
            s.rate_bytes = bytes;
        } else if elapsed >= 1.0 {
            s.rate_kbps = ((bytes - s.rate_bytes) * 8) as f64 / elapsed / 1000.0;
            s.rate_ticks = now;
            s.rate_bytes = bytes;
        }
        EncoderStatusDto {
            name: self.profile.name.clone(),
            state: s.state,
            target: target_text(&self.profile),
            format: FfmpegStreamEncoder::describe(self.profile.codec, self.profile.bitrate_kbps),
            connected_since_utc: s.connected_since,
            bytes_sent: bytes,
            reconnects: s.reconnects,
            dropped_blocks: self.queue.dropped(),
            last_error: s.last_error.clone(),
            last_metadata: s.last_song.clone(),
            next_retry_utc: s.next_retry,
            current_kbps: (s.state == EncoderState::Streaming).then(|| round1(s.rate_kbps)),
            restarts: self.restarts.load(Ordering::Acquire),
            stalled_seconds: self.stalled_seconds(),
        }
    }

    fn stalled_seconds(&self) -> Option<f64> {
        match self.stall_from_ticks.load(Ordering::Acquire) {
            0 => None,
            from => Some(round1(self.clock.seconds_since(from))),
        }
    }

    fn state(&self) -> EncoderState {
        lock(&self.status).state
    }

    fn set_state(&self, state: EncoderState, error: Option<&str>) {
        let status = {
            let mut s = lock(&self.status);
            s.state = state;
            if let Some(error) = error {
                s.last_error = Some(error.to_owned());
            }
            self.status_of(&mut s)
        };
        self.status_changed.raise(&status);
    }

    fn set_error(&self, error: String) {
        lock(&self.status).last_error = Some(error);
    }

    fn start_now(self: &Arc<Self>) -> io::Result<()> {
        let now = self.clock.now();
        {
            let mut w = lock(&self.watchdog);
            w.sent_ticks = now;
            w.fed_ticks = now;
            w.grace_until_ticks = now + self.clock.ticks_for(self.options.stall_timeout);
        }
        self.start_ffmpeg()?;
        let rate = self.source.format().sample_rate as i32;
        let frames_per_tick = (rate * self.options.pump_ms / 1000).max(64) as usize;
        let (writer, failed) = (Arc::downgrade(self), Arc::downgrade(self));
        let pump = Arc::new(PcmPump::new(
            &self.profile.name,
            Arc::clone(&self.source),
            Box::new(move |pcm| {
                if let Some(core) = Weak::upgrade(&writer) {
                    core.write(pcm);
                }
            }),
            PcmPumpOptions {
                read_frames: frames_per_tick * 4,
                silence_frames: frames_per_tick,
                sleep_ms: (self.options.pump_ms / 2).max(1) as u64,
                clock: self.clock.clone(),
                before_tick: None,
                on_error: Some(Box::new(move |error| {
                    if let Some(core) = Weak::upgrade(&failed) {
                        core.set_error(format!("pompe : {error}"));
                    }
                })),
            },
        ));
        *lock(&self.pump) = Some(Arc::clone(&pump));
        pump.start()?;
        let mut tasks = lock(&self.tasks);
        tasks.network = Some(self.runtime.spawn(Arc::clone(self).network_loop().in_current_span()));
        if self.options.stall_timeout > TimeSpan::ZERO {
            tasks.watchdog = Some(self.runtime.spawn(Arc::clone(self).watchdog_loop().in_current_span()));
        }
        drop(tasks);
        self.set_state(EncoderState::Connecting, None);
        Ok(())
    }

    fn start_ffmpeg(self: &Arc<Self>) -> io::Result<()> {
        let p = &self.profile;
        let queue = Arc::clone(&self.queue);
        // Copie : le tampon de lecture est reutilise par le thread lecteur.
        let on_encoded = Arc::new(move |data: &[u8]| queue.write(data.to_vec()));
        let encoder = Arc::new(FfmpegStreamEncoder::new(
            &self.ffmpeg,
            self.source.format(),
            p.codec,
            p.bitrate_kbps,
            on_encoded,
            p.processor_command.as_deref(),
            p.extra_ffmpeg_args.as_deref(),
        ));
        let id = self.encoders.fetch_add(1, Ordering::AcqRel) + 1;
        let core = Arc::downgrade(self);
        encoder.on_exited(move |reason| {
            if let Some(core) = Weak::upgrade(&core) {
                core.ffmpeg_exited(id, reason);
            }
        });
        encoder.start()?;
        *lock(&self.encoder) = Some((id, encoder));
        Ok(())
    }

    /// FFmpeg s'est arrete de lui-meme (sur le thread qui attend sa fin) : un neuf dans une seconde.
    fn ffmpeg_exited(self: &Arc<Self>, id: u64, reason: &str) {
        if self.stop.is_cancelled() {
            return;
        }
        tracing::warn!("Encodeur {} : {reason} ; redemarrage", self.profile.name);
        self.set_error(reason.to_owned());
        let core = Arc::clone(self);
        self.runtime.spawn(
            async move {
                if !pause(TimeSpan::from_secs(1), &core.stop).await {
                    return;
                }
                let replacing = spawn_blocking(move || {
                    if let Err(error) = core.replace_ffmpeg(Some(id)) {
                        core.set_error(format!("ffmpeg : {}", io_message(&error)));
                    }
                });
                drop(replacing.await);
            }
            .in_current_span(),
        );
    }

    /// Arrete l'FFmpeg courant et en demarre un neuf. `expected` : seulement si c'est encore lui le courant (redemarrage apres sa sortie, qui ne
    /// doit pas tuer celui qu'une relance du chien de garde vient de lancer) ; `None` : quel qu'il soit.
    fn replace_ffmpeg(self: &Arc<Self>, expected: Option<u64>) -> io::Result<()> {
        let _replacing = lock(&self.replacing);
        let current = lock(&self.encoder).clone();
        if expected.is_some() && current.as_ref().map(|(id, _)| *id) != expected {
            return Ok(());
        }
        if let Some((_, encoder)) = current {
            encoder.stop();
        }
        if self.stop.is_cancelled() {
            return Ok(());
        }
        self.start_ffmpeg()
    }

    /// Thread de la pompe.
    fn write(&self, pcm: &[u8]) {
        let encoder = lock(&self.encoder).as_ref().map(|(_, e)| Arc::clone(e));
        let Some(encoder) = encoder.filter(|e| e.is_running()) else {
            return;
        };
        // En erreur : FFmpeg en cours de redemarrage, le bloc est perdu, sa sortie s'en charge.
        if encoder.write_pcm(pcm).is_ok() {
            self.pcm_bytes_fed.fetch_add(pcm.len() as i64, Ordering::AcqRel);
        }
    }

    fn stop_audio(&self) {
        let pump = lock(&self.pump).take();
        if let Some(pump) = pump {
            pump.dispose();
        }
        let _replacing = lock(&self.replacing);
        let encoder = lock(&self.encoder).take();
        if let Some((_, encoder)) = encoder {
            encoder.stop();
        }
    }

    // ------------------------------------------------------------------
    // Connexion
    // ------------------------------------------------------------------

    async fn network_loop(self: Arc<Self>) {
        let name = &self.profile.name;
        let mut attempt = 0;
        let mut nothing_stale = true;
        loop {
            // Une source muette ne prend pas le montage : les auditeurs resteraient sans rien entre la bascule du repli et les premiers octets de
            // FFmpeg. Attente bornee : un FFmpeg muet finit connecte, ou le chien de garde des octets le voit et le relance.
            tokio::select! {
                () = self.stop.cancelled() => {}
                _ = tokio::time::timeout(self.options.first_bytes_timeout.to_duration(), self.queue.wait_to_read()) => {}
            }
            if self.stop.is_cancelled() {
                break;
            }
            let session = self.stop.child_token();
            let mut connected_at = None;
            let end = self.run_session(&session, &mut connected_at, &mut nothing_stale).await;
            let (message, closed) = match end {
                SessionEnd::Stopped => break,
                SessionEnd::Closed(reason) => (reason, true),
                SessionEnd::Failed(reason) => (reason, false),
            };
            nothing_stale = false;
            // Coupure demandee (chien de garde, titres refuses) ou fermeture par le serveur apres une vraie session : reconnexion immediate.
            let requested = {
                let mut current = lock(&self.session);
                current.current = None;
                current.drop_reason.take().filter(|_| connected_at.is_some())
            };
            let immediate = connected_at.is_some_and(|at| requested.is_some() || (closed && self.clock.ms_since(at) >= 5000));
            if connected_at.is_some() {
                attempt = 0;
            }
            attempt = if immediate { 0 } else { attempt + 1 };
            let message = requested.unwrap_or(message);
            let delay = if immediate {
                TimeSpan::ZERO
            } else {
                retry_delay(attempt, self.options.max_backoff)
            };
            {
                let mut s = lock(&self.status);
                if s.state == EncoderState::Streaming {
                    s.reconnects += 1;
                }
                s.connected_since = None;
                s.next_retry = Some(utc_in(delay));
            }
            self.set_state(EncoderState::Retrying, Some(&message));
            if immediate {
                tracing::warn!("Encodeur {name} : {message} ; reconnexion immediate");
            } else {
                tracing::warn!("Encodeur {name} : {message} ; nouvel essai dans {} s", delay.total_seconds());
            }
            if !pause(delay, &self.stop).await {
                break;
            }
        }
        self.set_state(EncoderState::Stopped, None);
    }

    /// Une connexion, de la poignee de main a sa fin ; `connected_at` : instant de la connexion reussie.
    async fn run_session(
        self: &Arc<Self>,
        session: &CancellationToken,
        connected_at: &mut Option<i64>,
        nothing_stale: &mut bool,
    ) -> SessionEnd {
        let mut sink = (self.sink_factory)();
        self.set_state(EncoderState::Connecting, None);
        let connection = tokio::select! {
            () = self.stop.cancelled() => return SessionEnd::Stopped,
            connection = sink.connect() => connection,
        };
        if let Err(error) = connection {
            return SessionEnd::Failed(error.to_string());
        }
        *connected_at = Some(self.clock.now());
        *lock(&self.session) = Session {
            current: Some(session.clone()),
            drop_reason: None,
        };
        {
            let mut s = lock(&self.status);
            s.connected_since = Some(DateTime::utc_now());
            s.next_retry = None;
        }
        self.streaming_since_ticks.store(self.clock.now(), Ordering::Release);
        self.set_state(EncoderState::Streaming, None);
        tracing::info!("Encodeur {} connecte a {}", self.profile.name, sink.target());
        // Purge ce qui s'est accumule pendant la coupure : on repart du direct. Premiere connexion, du premier coup : rien n'est perime, et ces
        // premiers octets, attendus avant de se connecter, portent les en-tetes d'un flux Ogg.
        if !*nothing_stale {
            while self.queue.try_read().is_some() {}
        }
        *nothing_stale = false;
        let song = lock(&self.status).last_song.clone();
        if let Some(song) = song.filter(|_| self.profile.metadata_mode != MetadataMode::Off) {
            self.schedule_metadata(song, TimeSpan::from_secs(2));
        }
        // Envoi des octets, et en meme temps guet de la fermeture par le serveur : sans rien a envoyer (FFmpeg muet), une ecriture n'echoue jamais
        // et la socket resterait en CLOSE-WAIT (incident du 2026-10-06).
        let closed = sink.closed();
        tokio::select! {
            biased;
            () = self.stop.cancelled() => SessionEnd::Stopped,
            () = session.cancelled() => SessionEnd::Failed("The operation was canceled.".to_owned()),
            reason = closed => SessionEnd::Closed(reason),
            sent = send(&self.queue, sink.as_mut(), &self.bytes_sent) => match sent {
                Ok(()) => SessionEnd::Stopped, // file fermee : l'encodeur s'arrete
                Err(error) => SessionEnd::Failed(error.to_string()),
            },
        }
    }

    /// Coupe la connexion en cours (s'il y en a une) : la boucle reseau se reconnecte tout de suite, avec cette raison dans le statut.
    fn drop_session(&self, reason: &str) {
        let mut session = lock(&self.session);
        if let Some(current) = session.current.clone() {
            session.drop_reason = Some(reason.to_owned());
            current.cancel();
        }
    }

    // ------------------------------------------------------------------
    // Chien de garde (complement ADR-0013 du 2026-10-08)
    // ------------------------------------------------------------------

    async fn watchdog_loop(self: Arc<Self>) {
        while pause(self.options.watchdog_period, &self.stop).await {
            let core = Arc::clone(&self);
            // Une relance arrete FFmpeg : elle peut durer.
            if let Ok(Err(error)) = spawn_blocking(move || core.check_liveness()).await {
                tracing::warn!("Encodeur {} : chien de garde : {}", self.profile.name, io_message(&error));
            }
        }
    }

    /// Un tour du chien de garde : progression des octets envoyes (flux connecte) et de l'alimentation de FFmpeg (toujours : la pompe donne du
    /// silence quand le bus se tait, elle ne s'arrete jamais d'elle-meme). Au-dela du delai : relance.
    fn check_liveness(self: &Arc<Self>) -> io::Result<()> {
        if self.stop.is_cancelled() {
            return Ok(());
        }
        let mut w = lock(&self.watchdog);
        let now = self.clock.now();
        let stall_ticks = self.clock.ticks_for(self.options.stall_timeout);
        let (sent, fed) = (self.bytes_sent.load(Ordering::Acquire), self.pcm_bytes_fed.load(Ordering::Acquire));
        let streaming = self.state() == EncoderState::Streaming;
        let (sent_moved, fed_moved) = (sent != w.sent, fed != w.fed);
        if sent_moved {
            w.sent = sent;
            w.sent_ticks = now;
        }
        if fed_moved {
            w.fed = fed;
            w.fed_ticks = now;
        }
        // Grace apres une relance : FFmpeg et la connexion repartent ; les octets de la fin de l'ancien FFmpeg ne prouvent rien.
        let in_grace = now < w.grace_until_ticks;

        // Fin d'un blocage : le flux connecte envoie de nouveau (ou, pour un blocage hors connexion, FFmpeg est de nouveau alimente).
        let stalled_from = self.stall_from_ticks.load(Ordering::Acquire);
        let moving = (streaming && sent_moved) || (!w.episode_while_streaming && !streaming && fed_moved);
        if !in_grace && stalled_from != 0 && moving {
            let seconds = self.clock.seconds_since(stalled_from);
            self.stall_from_ticks.store(0, Ordering::Release);
            w.restart_backoff_ticks = 0;
            w.next_restart_ticks = 0;
            tracing::info!(
                "Encodeur {} : le flux avance de nouveau apres {seconds:.0} s de blocage ({} relance(s) au total)",
                self.profile.name,
                self.restarts.load(Ordering::Acquire)
            );
        }

        if in_grace {
            return Ok(());
        }
        let streaming_ref = w.sent_ticks.max(self.streaming_since_ticks.load(Ordering::Acquire));
        let (what, last_progress) = if streaming && now - streaming_ref > stall_ticks {
            ("aucun octet envoyé", streaming_ref)
        } else if now - w.fed_ticks > stall_ticks {
            ("FFmpeg n'est plus alimenté", w.fed_ticks)
        } else {
            return Ok(());
        };

        let new_episode = self.stall_from_ticks.load(Ordering::Acquire) == 0;
        if new_episode {
            self.stall_from_ticks.store(last_progress, Ordering::Release);
            w.episode_while_streaming = streaming;
        }
        if now < w.next_restart_ticks {
            return Ok(()); // relance recente sans effet : on espace les suivantes
        }
        self.restart(&mut w, what, now - last_progress, streaming, new_episode)
    }

    fn restart(self: &Arc<Self>, w: &mut Watchdog, what: &str, stalled_ticks: i64, streaming: bool, new_episode: bool) -> io::Result<()> {
        let name = &self.profile.name;
        let n = self.restarts.fetch_add(1, Ordering::AcqRel) + 1;
        let seconds = stalled_ticks as f64 / self.clock.frequency() as f64;
        let message = format!("BLOQUÉ : {what} depuis {seconds:.0} s ; relance n° {n} (nouvel FFmpeg, nouvelle connexion)");
        tracing::warn!("Encodeur {name} : {message}");
        if streaming {
            // L'hote leve l'incident « flux coupe » sur ce passage en reconnexion, avec ce message ; « retabli » quand il repart.
            lock(&self.status).next_retry = Some(DateTime::utc_now());
            self.set_state(EncoderState::Retrying, Some(&message));
        } else {
            self.set_error(message.clone());
            if new_episode {
                self.incident.raise(&format!("Flux « {name} » {message}"));
            }
        }

        let stall_ticks = self.clock.ticks_for(self.options.stall_timeout);
        // 1. Connexion neuve (en parallele de la suite : la boucle reseau se reconnecte tout de suite).
        self.drop_session(&message);
        // 2. Pompe : cadence remise a zero et arriere jete ; thread neuf si l'ancien ne tourne plus.
        let pump = lock(&self.pump).clone();
        if let Some(pump) = pump {
            pump.resync();
            let age = pump.beat_age_ms();
            if age as f64 > self.options.stall_timeout.total_milliseconds() {
                tracing::error!("Encodeur {name} : la pompe PCM ne tourne plus depuis {age} ms : nouveau thread");
                pump.replace_thread()?;
            }
        }
        // 3. FFmpeg neuf (l'arret de l'ancien debloque aussi une ecriture coincee sur son entree).
        if let Err(error) = self.replace_ffmpeg(None) {
            self.set_error(format!("ffmpeg : {}", io_message(&error)));
        }

        let now = self.clock.now();
        w.grace_until_ticks = now + stall_ticks;
        w.restart_backoff_ticks = match w.restart_backoff_ticks {
            0 => 2 * stall_ticks,
            backoff => (backoff * 2).min(self.clock.ticks_for(self.options.max_backoff)),
        };
        w.next_restart_ticks = now + w.restart_backoff_ticks;
        w.fed_ticks = now;
        Ok(())
    }

    // ------------------------------------------------------------------
    // Metadonnees
    // ------------------------------------------------------------------

    fn schedule_metadata(self: &Arc<Self>, song: String, delay: TimeSpan) {
        let cancel = self.stop.child_token();
        if let Some(previous) = lock(&self.metadata).replace(cancel.clone()) {
            previous.cancel();
        }
        let core = Arc::clone(self);
        self.runtime.spawn(
            async move {
                tokio::select! {
                    () = cancel.cancelled() => {}
                    () = core.send_metadata(&song, delay) => {}
                }
            }
            .in_current_span(),
        );
    }

    async fn send_metadata(&self, song: &str, delay: TimeSpan) {
        let name = &self.profile.name;
        if delay > TimeSpan::ZERO {
            tokio::time::sleep(delay.to_duration()).await;
        }
        if self.state() != EncoderState::Streaming {
            return; // renvoye a la reconnexion
        }
        let sent = (self.sink_factory)().update_metadata(song).await;
        let Err(error) = sent else {
            self.metadata_rejections.store(0, Ordering::Release);
            let mount = self.profile.metadata_mount.as_deref().filter(|m| !text::is_blank(Some(m)));
            tracing::info!(
                "Encodeur {name} : titre « {song} »{}",
                mount.map(|m| format!(" -> {m}")).unwrap_or_default()
            );
            return;
        };
        self.set_error(format!("métadonnées : {error}"));
        tracing::warn!("Encodeur {name} : metadonnees non envoyees : {error}");
        if let SinkError::MetadataRejected { status, .. } = &error {
            self.check_after_rejected_title(*status, &error).await;
        }
    }

    /// Titre refuse par le serveur (HTTP 400 / 404) sur le mount que cet encodeur alimente : le serveur ne connait peut-etre plus notre source
    /// (incident observe : « metadata on non-existent source /live » pendant deux jours, et rien d'autre). Verification : le serveur dit que la
    /// source n'existe pas, ou plus aucun octet ne part, ou deux refus de suite pour un codec dont le serveur accepte les titres (MP3, AAC) :
    /// reconnexion. Un refus isole sur un flux Ogg qui avance (titres ignores par Icecast) ne coupe rien.
    async fn check_after_rejected_title(&self, status: i32, error: &SinkError) {
        let (name, p) = (&self.profile.name, &self.profile);
        if !matches!(status, 400 | 404) {
            return; // 401 / 403 : identifiants d'administration, rien a voir avec la connexion source
        }
        if p.metadata_mount
            .as_deref()
            .is_some_and(|m| !text::is_blank(Some(m)) && !same_mount(m, &p.mount))
        {
            return; // titres sur un autre mount (ADR-0040)
        }
        let rejections = self.metadata_rejections.fetch_add(1, Ordering::AcqRel) + 1;
        if self.state() != EncoderState::Streaming {
            return;
        }
        let before = self.bytes_sent.load(Ordering::Acquire);
        tokio::time::sleep(Duration::from_millis(1500)).await;
        if self.state() != EncoderState::Streaming {
            return;
        }
        let flowing = self.bytes_sent.load(Ordering::Acquire) > before;
        let accepts_titles = matches!(p.codec, StreamCodec::Mp3 | StreamCodec::Aac);
        let why = if error.source_missing() {
            "le serveur ne connaît plus la source".to_owned()
        } else if !flowing {
            "plus aucun octet envoyé".to_owned()
        } else if accepts_titles && rejections >= 2 {
            format!("{rejections} refus de suite")
        } else {
            tracing::info!("Encodeur {name} : titre refuse, verification de la connexion : le flux avance, connexion gardee");
            return;
        };
        let message = format!("titres refusés par le serveur ({error}) : {why} ; reconnexion");
        tracing::warn!("Encodeur {name} : {message}");
        self.drop_session(&message);
    }
}

fn same_mount(a: &str, b: &str) -> bool {
    a.trim().trim_start_matches('/') == b.trim().trim_start_matches('/')
}

// ------------------------------------------------------------------ communs aux encodeurs et aux relais

/// Connexions vers le serveur d'un profil.
pub(crate) fn profile_sinks(profile: &EncoderProfileDto, connect_timeout: TimeSpan) -> SinkFactory {
    let (kind, options) = (profile.server_kind, SinkOptions::from_profile(profile));
    Arc::new(move || create_sink(kind, options.clone(), Some(connect_timeout)))
}

/// File bornee a `seconds` : dimensionnee sur le debit du profil, ou sur le pire cas d'un codec sans perte.
pub(crate) fn queue_for(profile: &EncoderProfileDto, seconds: i32) -> ByteQueue {
    let bytes_per_second = FfmpegStreamEncoder::nominal_bitrate_kbps(profile.codec, profile.bitrate_kbps) * 1000 / 8;
    ByteQueue::new((bytes_per_second * seconds / 4096).max(16) as usize)
}

/// Adresse affichee d'un flux, sans identifiants.
pub(crate) fn target_text(p: &EncoderProfileDto) -> String {
    let (host, port) = (&p.host, p.port);
    if p.server_kind == StreamServerKind::Shoutcast {
        return format!("shoutcast://{host}:{port}");
    }
    let slash = if p.mount.starts_with('/') { "" } else { "/" };
    format!("icecast://{host}:{port}{slash}{}", p.mount)
}

/// Attente avant le titre selon le mode du profil ; `None` : pas de titres.
pub(crate) fn metadata_delay(p: &EncoderProfileDto) -> Option<TimeSpan> {
    match p.metadata_mode {
        MetadataMode::Off => None,
        MetadataMode::Delayed => Some(TimeSpan::from_secs(p.metadata_delay_seconds.max(0).into())),
        _ => Some(TimeSpan::ZERO),
    }
}

/// Recul exponentiel apres `attempt` echecs de suite : 1, 2, 4… secondes, au plus `max`.
pub(crate) fn retry_delay(attempt: i32, max: TimeSpan) -> TimeSpan {
    TimeSpan::from_secs_f64(max.total_seconds().min(2f64.powi((attempt - 1).min(10))))
}

/// Attend `delay` ; faux si l'arret est demande.
pub(crate) async fn pause(delay: TimeSpan, stop: &CancellationToken) -> bool {
    if delay > TimeSpan::ZERO {
        tokio::select! {
            () = stop.cancelled() => {}
            () = tokio::time::sleep(delay.to_duration()) => {}
        }
    }
    !stop.is_cancelled()
}

pub(crate) fn utc_in(delay: TimeSpan) -> DateTime {
    let now = DateTime::utc_now();
    DateTime::from_ticks(now.ticks() + delay.ticks(), now.kind())
}

/// Envoie la file jusqu'a sa fermeture.
pub(crate) async fn send(queue: &ByteQueue, sink: &mut dyn StreamSink, sent: &AtomicI64) -> Result<(), SinkError> {
    while let Some(chunk) = queue.read().await {
        sink.write(&chunk).await?;
        sent.fetch_add(chunk.len() as i64, Ordering::AcqRel);
    }
    Ok(())
}
