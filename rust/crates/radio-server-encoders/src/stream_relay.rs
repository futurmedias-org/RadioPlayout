use std::io;
use std::sync::atomic::{AtomicI32, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use radio_audio::{TimeSpan, stopwatch};
use radio_contracts::{ArgumentError, DateTime, EncoderProfileDto, EncoderState, EncoderStatusDto, MetadataMode, StreamCodec, text};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::{Child, ChildStderr, Command};
use tokio::runtime::Handle;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::Instrument;

use crate::ffmpeg_stream_encoder::FfmpegStreamEncoder;
use crate::pcm_source::BoxFuture;
use crate::stream_encoder::{metadata_delay, pause, profile_sinks, queue_for, retry_delay, send, target_text, utc_in};
use crate::stream_sinks::SinkFactory;
use crate::support::{ByteQueue, exit_code, io_message, kill_tree, lock, prepare, split_arguments, start_error};

/// Relais d'un point de montage vers une cible externe (ADR-0051), vu du processus de secours (`IStreamRelay`).
pub trait Relay: Send + Sync {
    fn target(&self) -> &EncoderProfileDto;
    fn status(&self) -> EncoderStatusDto;
    fn start(&self);
    /// Nouveau titre : tout de suite, apres le delai du profil, ou jamais, selon son mode. Un titre en attente est remplace.
    fn set_metadata(&self, song: &str);
    /// Arrete le relais et attend sa fin.
    fn dispose(&self) -> BoxFuture<'_, ()>;
}

/// Reglages d'un relais.
#[derive(Debug, Clone, PartialEq)]
pub struct StreamRelayOptions {
    pub connect_timeout: TimeSpan,
    /// 3 s : pendant la bascule d'une sortie ou d'un pod, la cible refuse (montage occupe) jusqu'au depart de l'ancienne source, et le trou se
    /// mesure en essais.
    pub max_backoff: TimeSpan,
    /// Pause entre deux lancements de ffmpeg.
    pub input_restart: TimeSpan,
    /// Sans un octet pendant ce delai, ffmpeg est relance.
    pub input_stall: TimeSpan,
    pub queue_seconds: i32,
}

impl Default for StreamRelayOptions {
    fn default() -> Self {
        StreamRelayOptions {
            connect_timeout: TimeSpan::from_secs(10),
            max_backoff: TimeSpan::from_secs(3),
            input_restart: TimeSpan::from_millis(500),
            input_stall: TimeSpan::from_secs(10),
            queue_seconds: 6,
        }
    }
}

/// Relais (ADR-0051) : `ffmpeg -i http://icecast/montage -c copy` vers la sortie standard, les octets partent vers la cible par les memes
/// connexions source que les encodeurs ([`StreamSink`](crate::StreamSink) : Icecast, SHOUTcast, mot de passe jamais sur une ligne de commande).
/// Rien n'est reencode : le flux relaye est celui du montage local, le serveur ou son secours selon le repli d'Icecast, et la cible n'a qu'une
/// connexion source qui ne tombe pas quand le serveur redemarre. Si ffmpeg s'arrete (Icecast relance), il est relance sans fermer la connexion
/// vers la cible : elle tient jusqu'au delai de son serveur. La connexion ne s'ouvre qu'une fois les premiers octets recus : une source muette ne
/// prend pas le montage.
///
/// A creer dans un runtime tokio.
pub struct StreamRelay {
    core: Arc<Core>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
}

struct Core {
    target: EncoderProfileDto,
    input_url: String,
    ffmpeg: String,
    sink_factory: SinkFactory,
    options: StreamRelayOptions,
    runtime: Handle,
    queue: ByteQueue,
    stop: CancellationToken,
    status: Mutex<Status>,
    metadata: Mutex<Option<CancellationToken>>,
    bytes_sent: AtomicI64,
    bytes_in: AtomicI64,
    input_restarts: AtomicI32,
}

struct Status {
    state: EncoderState,
    connected_since: Option<DateTime>,
    next_retry: Option<DateTime>,
    reconnects: i32,
    last_error: Option<String>,
    last_song: Option<String>,
}

impl StreamRelay {
    pub fn new(target: EncoderProfileDto, input_url: &str, ffmpeg_path: &str, options: StreamRelayOptions) -> Self {
        let sinks = profile_sinks(&target, options.connect_timeout);
        Self::with_sinks(target, input_url, ffmpeg_path, sinks, options)
    }

    /// Connexions fournies par `sink_factory` : une par tentative, une par titre.
    pub fn with_sinks(
        target: EncoderProfileDto,
        input_url: &str,
        ffmpeg_path: &str,
        sink_factory: SinkFactory,
        options: StreamRelayOptions,
    ) -> Self {
        StreamRelay {
            core: Arc::new(Core {
                queue: queue_for(&target, options.queue_seconds),
                target,
                input_url: input_url.to_owned(),
                ffmpeg: ffmpeg_path.to_owned(),
                sink_factory,
                options,
                runtime: Handle::current(),
                stop: CancellationToken::new(),
                status: Mutex::new(Status {
                    state: EncoderState::Stopped,
                    connected_since: None,
                    next_retry: None,
                    reconnects: 0,
                    last_error: None,
                    last_song: None,
                }),
                metadata: Mutex::new(None),
                bytes_sent: AtomicI64::new(0),
                bytes_in: AtomicI64::new(0),
                input_restarts: AtomicI32::new(0),
            }),
            tasks: Mutex::default(),
        }
    }

    pub fn input_url(&self) -> &str {
        &self.core.input_url
    }

    pub fn bytes_in(&self) -> i64 {
        self.core.bytes_in.load(Ordering::Acquire)
    }

    pub fn input_restarts(&self) -> i32 {
        self.core.input_restarts.load(Ordering::Acquire)
    }

    /// Arguments ffmpeg (publics pour les tests). -c copy : rien n'est reencode, codec, debit et frequence sont ceux du montage local ; -icy 0 :
    /// pas de titres melanges aux trames ; une petite sonde : un flux radio n'a rien d'autre a montrer et le premier octet part plus vite.
    pub fn build_arguments(input_url: &str, codec: StreamCodec) -> Result<String, ArgumentError> {
        let muxer = match codec {
            StreamCodec::Mp3 => "-f mp3 -write_xing 0 -id3v2_version 0",
            StreamCodec::Aac => "-f adts",
            _ => return Err(ArgumentError("le relais ne prend que MP3 et AAC (Parameter 'codec')".to_owned())),
        };
        Ok(format!(
            "-hide_banner -loglevel error -nostdin -user_agent RadioPlayout-relais/1.0 -icy 0 -probesize 16384 -analyzeduration 0 -i {input_url} -vn -map 0:a:0 -c copy {muxer} -flush_packets 1 pipe:1"
        ))
    }
}

impl Relay for StreamRelay {
    fn target(&self) -> &EncoderProfileDto {
        &self.core.target
    }

    fn status(&self) -> EncoderStatusDto {
        let (core, target) = (&self.core, &self.core.target);
        let s = lock(&core.status);
        EncoderStatusDto {
            name: target.name.clone(),
            state: s.state,
            target: target_text(target),
            format: format!("relais {}", FfmpegStreamEncoder::describe(target.codec, target.bitrate_kbps)),
            connected_since_utc: s.connected_since,
            bytes_sent: core.bytes_sent.load(Ordering::Acquire),
            reconnects: s.reconnects,
            dropped_blocks: core.queue.dropped(),
            last_error: s.last_error.clone(),
            last_metadata: s.last_song.clone(),
            next_retry_utc: s.next_retry,
            current_kbps: None,
            restarts: self.input_restarts(),
            stalled_seconds: None,
        }
    }

    fn start(&self) {
        let mut tasks = lock(&self.tasks);
        if !tasks.is_empty() || self.core.stop.is_cancelled() {
            return;
        }
        self.core.set_state(EncoderState::Connecting, None);
        let runtime = &self.core.runtime;
        tasks.push(runtime.spawn(Arc::clone(&self.core).input_loop().in_current_span()));
        tasks.push(runtime.spawn(Arc::clone(&self.core).network_loop().in_current_span()));
    }

    fn set_metadata(&self, song: &str) {
        lock(&self.core.status).last_song = Some(song.to_owned());
        if let Some(delay) = metadata_delay(&self.core.target) {
            self.core.schedule_metadata(song.to_owned(), delay);
        }
    }

    fn dispose(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            self.core.stop.cancel();
            self.core.queue.complete();
            let tasks = std::mem::take(&mut *lock(&self.tasks));
            for task in tasks {
                // Une tache qui a panique est une tache finie.
                drop(task.await);
            }
            self.core.set_state(EncoderState::Stopped, None);
        })
    }
}

impl Drop for StreamRelay {
    fn drop(&mut self) {
        self.core.stop.cancel();
        self.core.queue.complete();
    }
}

/// ffmpeg lance : tue avec sa descendance des qu'on le lache.
struct Input(Child);

impl Drop for Input {
    fn drop(&mut self) {
        // Tant que l'enfant n'est pas recolte, son numero reste a nous ; recolte, `id` est vide.
        if let Some(pid) = self.0.id() {
            kill_tree(pid);
            // Deja mort : rien d'autre a faire.
            drop(self.0.start_kill());
        }
    }
}

impl Core {
    fn set_state(&self, state: EncoderState, error: Option<String>) {
        let mut s = lock(&self.status);
        s.state = state;
        if error.is_some() {
            s.last_error = error;
        }
    }

    // ------------------------------------------------------------------ entree : ffmpeg -c copy

    async fn input_loop(self: Arc<Self>) {
        let (name, url) = (&self.target.name, &self.input_url);
        while !self.stop.is_cancelled() {
            let before = self.bytes_in.load(Ordering::Acquire);
            let reason = tokio::select! {
                () = self.stop.cancelled() => return,
                reason = self.run_ffmpeg() => reason.unwrap_or_else(|error| io_message(&error)),
            };
            self.input_restarts.fetch_add(1, Ordering::AcqRel);
            // Journal sobre : un montage absent (Icecast relance) fait echouer ffmpeg en boucle jusqu'a son retour.
            if self.bytes_in.load(Ordering::Acquire) > before {
                tracing::warn!("Relais {name} : entree {url} interrompue ({reason}) ; nouvel essai");
            } else {
                tracing::debug!("Relais {name} : entree {url} indisponible ({reason})");
            }
            lock(&self.status).last_error = Some(format!("entrée : {reason}"));
            pause(self.options.input_restart, &self.stop).await;
        }
    }

    /// Un lancement de ffmpeg : rend la raison de sa fin. Le lecteur a sa propre minuterie : un ffmpeg qui ne rend plus rien est tue.
    async fn run_ffmpeg(&self) -> io::Result<String> {
        let arguments = self.arguments()?;
        let mut command = prepare(&self.ffmpeg);
        command.args(split_arguments(&arguments));
        for pipe in [
            std::process::Command::stdin,
            std::process::Command::stdout,
            std::process::Command::stderr,
        ] {
            pipe(&mut command, std::process::Stdio::piped());
        }
        let mut command = Command::from(command);
        let child = command.spawn().map_err(|e| start_error(&self.ffmpeg, command.as_std(), &e))?;
        let mut input = Input(child);
        let (Some(mut stdout), Some(stderr)) = (input.0.stdout.take(), input.0.stderr.take()) else {
            return Err(io::Error::other("ffmpeg n'a pas demarre"));
        };
        let last_error = tokio::spawn(last_line(stderr));
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            let stall = self.options.input_stall;
            let Ok(read) = tokio::time::timeout(stall.to_duration(), stdout.read(&mut buf)).await else {
                return Ok(format!("aucun octet depuis {:.0} s", stall.total_seconds()));
            };
            match read? {
                0 => {
                    let ended = async { (input.0.wait().await, last_error.await) };
                    let (status, last_error) = tokio::time::timeout(Duration::from_secs(2), ended)
                        .await
                        .map_err(|_| io::Error::other("The operation has timed out."))?;
                    return match last_error.unwrap_or_default() {
                        line if line.is_empty() => Ok(format!("ffmpeg termine (code {})", exit_code(status?))),
                        line => Ok(line),
                    };
                }
                n => {
                    self.bytes_in.fetch_add(n as i64, Ordering::AcqRel);
                    self.queue.write(buf[..n].to_vec());
                }
            }
        }
    }

    fn arguments(&self) -> io::Result<String> {
        StreamRelay::build_arguments(&self.input_url, self.target.codec).map_err(|e| io::Error::other(e.0))
    }

    // ------------------------------------------------------------------ sortie : connexion source vers la cible

    async fn network_loop(self: Arc<Self>) {
        let name = &self.target.name;
        let mut attempt = 0;
        while !self.stop.is_cancelled() {
            let mut connected_at = None;
            let end = tokio::select! {
                () = self.stop.cancelled() => break,
                end = self.run_session(&mut connected_at) => end,
            };
            let Some(message) = end else { break };
            let immediate = connected_at.is_some_and(|at| stopwatch::elapsed(at).total_seconds() >= 5.0);
            if connected_at.is_some() {
                attempt = 0;
            }
            attempt = if immediate { 0 } else { attempt + 1 };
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
            self.set_state(EncoderState::Retrying, Some(message.clone()));
            tracing::warn!("Relais {name} : {message} ; nouvel essai dans {} s", delay.total_seconds());
            pause(delay, &self.stop).await;
        }
        self.set_state(EncoderState::Stopped, None);
    }

    /// Une connexion, de la poignee de main a sa fin : pourquoi elle s'est arretee, `None` si le relais s'arrete.
    async fn run_session(self: &Arc<Self>, connected_at: &mut Option<i64>) -> Option<String> {
        // Pas de source muette : la connexion attend les premiers octets de l'entree.
        if !self.queue.wait_to_read().await {
            return None;
        }
        let mut sink = (self.sink_factory)();
        self.set_state(EncoderState::Connecting, None);
        if let Err(error) = sink.connect().await {
            return Some(error.to_string());
        }
        *connected_at = Some(stopwatch::timestamp());
        let song = {
            let mut s = lock(&self.status);
            s.connected_since = Some(DateTime::utc_now());
            s.next_retry = None;
            s.state = EncoderState::Streaming;
            s.last_song.clone()
        };
        tracing::info!("Relais {} : {} -> {}", self.target.name, self.input_url, sink.target());
        // Ce qui s'est accumule pendant la coupure part a la trappe : on repart du direct, comme un encodeur.
        while self.queue.try_read().is_some() {}
        if let Some(song) = song.filter(|_| self.target.metadata_mode != MetadataMode::Off) {
            self.schedule_metadata(song, TimeSpan::from_secs(2));
        }
        let closed = sink.closed();
        tokio::select! {
            biased;
            reason = closed => Some(reason),
            sent = send(&self.queue, sink.as_mut(), &self.bytes_sent) => sent.err().map(|error| error.to_string()),
        }
    }

    // ------------------------------------------------------------------ titres : le meme appel que les encodeurs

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
        let name = &self.target.name;
        if delay > TimeSpan::ZERO {
            tokio::time::sleep(delay.to_duration()).await;
        }
        if lock(&self.status).state != EncoderState::Streaming {
            return; // renvoye a la connexion
        }
        match (self.sink_factory)().update_metadata(song).await {
            Ok(()) => tracing::info!("Relais {name} : titre « {song} »"),
            Err(error) => {
                lock(&self.status).last_error = Some(format!("metadonnees : {error}"));
                tracing::warn!("Relais {name} : metadonnees non envoyees : {error}");
            }
        }
    }
}

/// Derniere ligne non vide du journal d'erreurs de ffmpeg, lu jusqu'a sa fin.
async fn last_line(stderr: ChildStderr) -> String {
    let mut reader = BufReader::new(stderr);
    let mut last = String::new();
    let mut line = Vec::new();
    while matches!(reader.read_until(b'\n', &mut line).await, Ok(n) if n > 0) {
        let current = String::from_utf8_lossy(&line);
        let current = current.trim_end_matches(['\r', '\n']);
        if !text::is_blank(Some(current)) {
            last = current.to_owned();
        }
        line.clear();
    }
    last
}
