//! Porte de `DhdRm2200dDevice.cs`. Les taches du C# sont ici des threads : un pour la liaison TCP, un pour l'ecoute UDP.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use chrono::Local;
use radio_audio::TimeSpan;
use radio_contracts::text::{eq_ignore_case, fixed, parse_int};
use radio_contracts::{ArgumentError, DateTime};
use socket2::{Domain, Protocol, Socket, Type};

use crate::clock::{Clock, DateTimeSpans, SystemClock};
use crate::event::Event;
use crate::remote::console_framing::{ConsoleFrame, ConsoleFrameReader, ConsoleFraming, console_hex};
use crate::remote::console_mapping::ConsoleMapping;
use crate::remote::console_message::ConsoleMessage;
use crate::remote::remote_control::RemoteControlDevice;
use crate::sync::{StopSignal, join_timeout, lock};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConsoleLinkState {
    Disconnected,
    Connecting,
    Connected,
}

/// Etat de la liaison avec la console, tel que la fenetre Parametres et la puce d'etat l'affichent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsoleLinkStatus {
    pub state: ConsoleLinkState,
    pub host: String,
    pub port: i32,
    pub bytes_received: i64,
    pub frames_received: i64,
    pub last_frame_hex: Option<String>,
    pub last_frame_utc: Option<DateTime>,
    pub last_error: Option<String>,
    pub attempts: i32,
    pub connected_since_utc: Option<DateTime>,
    pub next_attempt_utc: Option<DateTime>,
    pub resyncs: i64,
    pub discovery_error: Option<String>,
}

impl ConsoleLinkStatus {
    pub fn is_connected(&self) -> bool {
        self.state == ConsoleLinkState::Connected
    }

    pub fn idle(host: &str, port: i32) -> Self {
        ConsoleLinkStatus {
            state: ConsoleLinkState::Disconnected,
            host: host.to_owned(),
            port,
            bytes_received: 0,
            frames_received: 0,
            last_frame_hex: None,
            last_frame_utc: None,
            last_error: None,
            attempts: 0,
            connected_since_utc: None,
            next_attempt_utc: None,
            resyncs: 0,
            discovery_error: None,
        }
    }
}

/// Une source de diffusions UDP vue sur le port de decouverte (le RM2200D et son logiciel se cherchent en 2201).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsoleDiscovery {
    pub address: String,
    pub port: u16,
    pub first_seen_utc: DateTime,
    pub last_seen_utc: DateTime,
    pub datagrams: i32,
    pub sample_hex: String,
}

/// Liaison avec une console : ce que le poste utilise (le pilote reel, ou un double dans les tests).
pub trait ConsoleLink: Send + Sync {
    fn name(&self) -> &str;
    fn framing(&self) -> ConsoleFraming;
    fn status(&self) -> ConsoleLinkStatus;
    /// A chaque changement d'etat, et au plus quatre fois par seconde quand les compteurs bougent. Thread quelconque.
    fn status_changed(&self) -> &Event<ConsoleLinkStatus>;
    /// Chaque trame recue. Thread de lecture : ne pas toucher l'interface directement.
    fn frame_received(&self) -> &Event<ConsoleFrame>;
    fn capture_enabled(&self) -> bool;
    fn set_capture_enabled(&self, enabled: bool);
    fn capture_directory(&self) -> &Path;
    /// Fichier de capture en cours (`None` tant que la capture n'est pas active) ; par defaut pour les doubles de test.
    fn capture_file(&self) -> Option<PathBuf> {
        None
    }
    fn discovered(&self) -> Vec<ConsoleDiscovery>;
    fn start(&self);
    fn stop(&self);
}

#[derive(Clone, Debug)]
pub struct DhdRm2200dOptions {
    pub host: String,
    pub port: i32,
    pub framing: ConsoleFraming,
    /// Prefixe des cles de declenchement (« dhd:… »).
    pub name: String,
    /// Dossier des captures ; `None` = `%LocalAppData%\RadioPlayout\console`.
    pub capture_directory: Option<PathBuf>,
    pub capture_enabled: bool,
    pub enable_discovery: bool,
    pub discovery_port: u16,
    pub initial_backoff: TimeSpan,
    pub max_backoff: TimeSpan,
    pub connect_timeout: TimeSpan,
    /// Blocs de 16 seulement : silence du flux apres lequel un bloc sans marqueurs en attente est livre tel quel.
    pub idle_drain: TimeSpan,
}

impl Default for DhdRm2200dOptions {
    fn default() -> Self {
        DhdRm2200dOptions {
            host: String::new(),
            port: ConsoleMapping::DEFAULT_PORT,
            framing: ConsoleFraming::Dhd,
            name: "dhd".to_owned(),
            capture_directory: None,
            capture_enabled: false,
            enable_discovery: true,
            discovery_port: ConsoleMapping::DISCOVERY_PORT as u16,
            initial_backoff: TimeSpan::from_secs(1),
            max_backoff: TimeSpan::from_secs(30),
            connect_timeout: TimeSpan::from_secs(5),
            idle_drain: TimeSpan::from_millis(100),
        }
    }
}

/// Annonce UDP du RM2200D sur le port 2201, toutes les 5 s : « DEADBEEF 00000326 24010898 C0A80A02 FFFFFF00 00000000 00000000 C0A80A02 » — l'adresse IP de la console
/// aux octets 12..15 (et repetee a la fin), son masque de sous-reseau aux octets 16..19.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DhdBeacon {
    pub address: Ipv4Addr,
    pub mask: Ipv4Addr,
}

impl DhdBeacon {
    pub const MAGIC: [u8; 4] = [0xDE, 0xAD, 0xBE, 0xEF];

    pub fn parse(datagram: &[u8]) -> Option<Self> {
        if datagram.len() < 20 || !datagram.starts_with(&Self::MAGIC) {
            return None;
        }
        let ip = |at: usize| Ipv4Addr::new(datagram[at], datagram[at + 1], datagram[at + 2], datagram[at + 3]);
        Some(DhdBeacon {
            address: ip(12),
            mask: ip(16),
        })
    }

    /// Depuis l'hexadecimal compact garde comme echantillon d'une source de decouverte.
    pub fn parse_hex(hex: Option<&str>) -> Option<Self> {
        Self::parse(&console_hex::try_parse(hex)?)
    }
}

/// Recul exponentiel des reconnexions : 1 s, 2 s, 4 s… plafonne (30 s), remis a zero a chaque connexion reussie.
#[derive(Clone, Debug)]
pub struct ReconnectBackoff {
    initial: TimeSpan,
    max: TimeSpan,
    current: TimeSpan,
    attempts: i32,
}

impl ReconnectBackoff {
    pub fn new(initial: TimeSpan, max: TimeSpan) -> Self {
        let initial = if initial <= TimeSpan::ZERO {
            TimeSpan::from_millis(1)
        } else {
            initial
        };
        ReconnectBackoff {
            initial,
            max: max.max(initial),
            current: TimeSpan::ZERO,
            attempts: 0,
        }
    }

    pub fn attempts(&self) -> i32 {
        self.attempts
    }

    /// Delai avant la prochaine tentative (double a chaque appel jusqu'au plafond).
    pub fn next_delay(&mut self) -> TimeSpan {
        self.attempts += 1;
        self.current = if self.current == TimeSpan::ZERO {
            self.initial
        } else {
            (self.current * 2).min(self.max)
        };
        self.current
    }

    pub fn reset(&mut self) {
        self.current = TimeSpan::ZERO;
        self.attempts = 0;
    }
}

/// Console DHD RM2200D (ADR-0038) : client TCP sur `<ip>:2200` (le port du logiciel RM2200D.exe), a sens unique — la console parle, le poste ecoute, rien n'est jamais
/// renvoye. Le flux est decoupe en messages « FD LEN charge utile » (protocole releve sur la capture du 2026-09-24 ; blocs de 16 et flux brut conserves pour les anciens
/// reglages), decodes par [`ConsoleMessage`]. Reconnexion a recul exponentiel (1 s → 30 s), compteurs, derniere trame, capture brute horodatee (les lectures TCP telles
/// quelles : la verite terrain), ecoute passive des diffusions UDP 2201 pour reperer l'adresse de la console. Comme peripherique de telecommande, chaque trame est un
/// declenchement `dhd:frame:<hex>` et les messages decodes en levent de types : `dhd:fader:<n>:open|close` (bit a l'antenne), `dhd:fader:<n>:on|off` (bit ON),
/// `dhd:key:<id hex 4>:down|up` et, pour une touche ON, `dhd:onkey:<n>:down|up`.
pub struct DhdRm2200dDevice {
    shared: Arc<Shared>,
    running: Mutex<Option<Running>>,
}

struct Running {
    stop: Arc<StopSignal>,
    threads: Vec<JoinHandle<()>>,
}

struct Shared {
    options: DhdRm2200dOptions,
    clock: Arc<dyn Clock>,
    capture_directory: PathBuf,
    capture: ConsoleCaptureLog,
    state: Mutex<State>,
    triggered: Event<str>,
    fault: Event<str>,
    frame_received: Event<ConsoleFrame>,
    status_changed: Event<ConsoleLinkStatus>,
}

struct State {
    status: ConsoleLinkStatus,
    last_status_raise: DateTime,
    status_dirty: bool,
    discovered: Vec<ConsoleDiscovery>,
    /// Dernier etat connu (a l'antenne, ON) de chaque fader pour ne lever qu'un declencheur par changement ; oublie a chaque connexion.
    fader_states: HashMap<i32, (bool, bool)>,
    /// Connexion en cours, pour l'interrompre.
    client: Option<TcpStream>,
}

const STATUS_THROTTLE: TimeSpan = TimeSpan::from_millis(250);
/// Une lecture bloquee regarde au moins aussi souvent si on lui demande de s'arreter.
const POLL: Duration = Duration::from_millis(250);

impl DhdRm2200dDevice {
    pub fn new(options: DhdRm2200dOptions) -> Self {
        Self::with_clock(options, Arc::new(SystemClock))
    }

    pub fn with_clock(options: DhdRm2200dOptions, clock: Arc<dyn Clock>) -> Self {
        let capture_directory = options
            .capture_directory
            .clone()
            .unwrap_or_else(ConsoleMapping::default_capture_directory);
        let capture = ConsoleCaptureLog::new(&capture_directory);
        capture.set_enabled(options.capture_enabled);
        DhdRm2200dDevice {
            shared: Arc::new(Shared {
                clock,
                capture_directory,
                capture,
                state: Mutex::new(State {
                    status: ConsoleLinkStatus::idle(&options.host, options.port),
                    last_status_raise: DateTime::MIN,
                    status_dirty: false,
                    discovered: Vec::new(),
                    fader_states: HashMap::new(),
                    client: None,
                }),
                options,
                triggered: Event::new(),
                fault: Event::new(),
                frame_received: Event::new(),
                status_changed: Event::new(),
            }),
            running: Mutex::new(None),
        }
    }

    /// « dhd:192.168.1.50 », « dhd:192.168.1.50:2200 » ou « 192.168.1.50:2200 » ; decoupage DHD par defaut, « :raw » en dernier segment force le flux brut, « :blocks16 »
    /// les anciens blocs de 16.
    pub fn from_spec(spec: &str) -> Result<Self, ArgumentError> {
        Self::parse_spec(spec).map(Self::new)
    }

    pub fn parse_spec(spec: &str) -> Result<DhdRm2200dOptions, ArgumentError> {
        let mut parts = spec.split(':').map(str::trim).filter(|p| !p.is_empty()).peekable();
        parts.next_if(|p| eq_ignore_case(p, "dhd"));
        let Some(host) = parts.next() else {
            return Err(ArgumentError("Console : adresse attendue, ex. dhd:192.168.1.50[:2200]".to_owned()));
        };
        let mut options = DhdRm2200dOptions {
            host: host.to_owned(),
            ..DhdRm2200dOptions::default()
        };
        for part in parts {
            if let Some(port) = parse_int(part).filter(|p| (1..=65535).contains(p)) {
                options.port = port;
            } else if eq_ignore_case(part, "raw") {
                options.framing = ConsoleFraming::Raw;
            } else if eq_ignore_case(part, "blocks16") {
                options.framing = ConsoleFraming::Blocks16;
            } else if eq_ignore_case(part, "dhd") {
                options.framing = ConsoleFraming::Dhd;
            } else {
                return Err(ArgumentError(format!(
                    "Console : segment « {part} » inconnu dans « {spec} » (port, dhd, raw ou blocks16)"
                )));
            }
        }
        Ok(options)
    }

    pub fn host(&self) -> &str {
        &self.shared.options.host
    }

    pub fn port(&self) -> i32 {
        self.shared.options.port
    }

    /// Compteurs en attente d'affichage (mis a jour entre deux publications) : vrai s'il reste quelque chose a publier.
    pub fn has_pending_status(&self) -> bool {
        lock(&self.shared.state).status_dirty
    }

    pub fn start(&self) {
        let mut running = lock(&self.running);
        if running.is_some() {
            return;
        }
        let stop = Arc::new(StopSignal::new());
        let mut threads = Vec::new();
        let mut spawn = |name: &str, body: fn(&Shared, &StopSignal)| {
            let (shared, stop) = (self.shared.clone(), stop.clone());
            let thread = std::thread::Builder::new()
                .name(format!("console-{name}"))
                .spawn(move || body(&shared, &stop));
            threads.push(thread.expect("le systeme refuse un thread"));
        };
        // Sans adresse, seule l'ecoute des annonces UDP tourne (bouton « Rechercher sur le reseau » avant toute configuration).
        if self.shared.options.host.trim().is_empty() {
            self.shared.update(true, |s| {
                s.state = ConsoleLinkState::Disconnected;
                s.last_error = Some("aucune adresse : écoute des annonces UDP seulement".to_owned());
            });
        } else {
            spawn("tcp", Shared::run_link);
        }
        if self.shared.options.enable_discovery {
            spawn("udp", Shared::run_discovery);
        }
        *running = Some(Running { stop, threads });
    }

    /// Un nouveau [`start`](Self::start) est possible ensuite. Attend les threads 2 s au plus.
    pub fn stop(&self) {
        let Some(running) = lock(&self.running).take() else {
            return;
        };
        running.stop.stop();
        if let Some(client) = lock(&self.shared.state).client.take() {
            let _ = client.shutdown(Shutdown::Both); // deja fermee par la console
        }
        let limit = Instant::now() + Duration::from_secs(2);
        for thread in running.threads {
            if thread.thread().id() != std::thread::current().id() {
                join_timeout(thread, limit.saturating_duration_since(Instant::now()));
            }
        }
        self.shared.capture.close(); // le fichier de capture se lit et se copie librement une fois la liaison arretee
        self.shared.update(true, ConsoleLinkStatus::set_stopped);
    }
}

impl ConsoleLinkStatus {
    fn set_stopped(&mut self) {
        self.state = ConsoleLinkState::Disconnected;
        self.connected_since_utc = None;
        self.next_attempt_utc = None;
    }
}

impl Drop for DhdRm2200dDevice {
    fn drop(&mut self) {
        self.stop();
    }
}

impl RemoteControlDevice for DhdRm2200dDevice {
    fn name(&self) -> &str {
        &self.shared.options.name
    }

    fn is_open(&self) -> bool {
        lock(&self.shared.state).status.is_connected()
    }

    fn triggered(&self) -> &Event<str> {
        &self.shared.triggered
    }

    fn fault(&self) -> &Event<str> {
        &self.shared.fault
    }

    fn start(&self) {
        self.start();
    }

    fn stop(&self) {
        self.stop();
    }
}

impl ConsoleLink for DhdRm2200dDevice {
    fn name(&self) -> &str {
        &self.shared.options.name
    }

    fn framing(&self) -> ConsoleFraming {
        self.shared.options.framing
    }

    fn status(&self) -> ConsoleLinkStatus {
        lock(&self.shared.state).status.clone()
    }

    fn status_changed(&self) -> &Event<ConsoleLinkStatus> {
        &self.shared.status_changed
    }

    fn frame_received(&self) -> &Event<ConsoleFrame> {
        &self.shared.frame_received
    }

    fn capture_enabled(&self) -> bool {
        self.shared.capture.enabled()
    }

    fn set_capture_enabled(&self, enabled: bool) {
        self.shared.capture.set_enabled(enabled);
    }

    fn capture_directory(&self) -> &Path {
        &self.shared.capture_directory
    }

    fn capture_file(&self) -> Option<PathBuf> {
        self.shared.capture.current_file()
    }

    fn discovered(&self) -> Vec<ConsoleDiscovery> {
        lock(&self.shared.state).discovered.clone()
    }

    fn start(&self) {
        self.start();
    }

    fn stop(&self) {
        self.stop();
    }
}

impl Shared {
    fn source(&self) -> String {
        format!("Console {}", self.options.name)
    }

    // ------------------------------------------------------------------ TCP

    fn run_link(&self, stop: &StopSignal) {
        let o = &self.options;
        let mut reader = ConsoleFrameReader::new(o.framing);
        let mut backoff = ReconnectBackoff::new(o.initial_backoff, o.max_backoff);
        while !stop.is_stopped() {
            self.update(true, |s| {
                s.state = ConsoleLinkState::Connecting;
                s.attempts += 1;
                s.next_attempt_utc = None;
            });
            let mut connected = false;
            let message = match self.connect(stop) {
                Ok(stream) => {
                    connected = true;
                    backoff.reset();
                    self.on_connected(&mut reader);
                    let message = self.read_link(stream, &mut reader, stop);
                    lock(&self.state).client = None;
                    message
                }
                Err(message) => message,
            };
            if stop.is_stopped() {
                break;
            }
            self.capture.write("DISCONNECT", &message);
            if connected {
                tracing::warn!("{} : liaison perdue ({message})", self.source());
                self.fault.raise_guarded(&message, &self.source());
            } else if backoff.attempts() == 0 {
                tracing::warn!(
                    "{} : {}:{} injoignable ({message}) ; nouveaux essais en recul exponentiel",
                    self.source(),
                    o.host,
                    o.port
                );
            }
            for frame in reader.flush() {
                self.emit(frame);
            }
            let delay = backoff.next_delay();
            let next = self.clock.utc_now().plus(delay);
            self.update(true, |s| {
                s.set_stopped();
                s.last_error = Some(message);
                s.next_attempt_utc = Some(next);
            });
            stop.wait(delay.to_duration());
        }
        self.update(true, ConsoleLinkStatus::set_stopped);
    }

    /// Resolution du nom et connexion, sur un thread a part : ni l'une ni l'autre ne s'interrompt, un arret demande entre-temps les laisse finir seules.
    fn connect(&self, stop: &StopSignal) -> Result<TcpStream, String> {
        let (host, port, timeout) = (self.options.host.clone(), self.options.port, self.options.connect_timeout);
        let late = format!("pas de réponse de {host}:{port} en {} s", fixed(timeout.total_seconds(), 0));
        let limit = Instant::now() + timeout.to_duration();
        let (send, receive) = mpsc::channel();
        let attempt = move || {
            let _ = send.send(connect_any(&host, port, limit)); // plus personne n'attend : la connexion se ferme
        };
        std::thread::Builder::new()
            .name("console-connect".to_owned())
            .spawn(attempt)
            .map_err(|e| os_message(&e))?;
        loop {
            match receive.recv_timeout(Duration::from_millis(20)) {
                Ok(Ok(stream)) => return Ok(stream),
                Ok(Err(Some(error))) => return Err(socket_message(&error)),
                Ok(Err(None)) | Err(mpsc::RecvTimeoutError::Disconnected) => return Err(late),
                Err(mpsc::RecvTimeoutError::Timeout) if stop.is_stopped() => return Err(String::new()),
                Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() >= limit => return Err(late),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }

    fn on_connected(&self, reader: &mut ConsoleFrameReader) {
        let o = &self.options;
        reader.reset();
        lock(&self.state).fader_states.clear(); // nouvelle connexion : l'etat des faders est inconnu
        let now = self.clock.utc_now();
        self.update(true, |s| {
            s.state = ConsoleLinkState::Connected;
            s.last_error = None;
            s.connected_since_utc = Some(now);
            s.next_attempt_utc = None;
        });
        self.capture.write("CONNECT", &format!("{}:{} {}", o.host, o.port, o.framing));
        tracing::info!("{} : reliee a {}:{} ({})", self.source(), o.host, o.port, o.framing);
    }

    /// Lit jusqu'a la fin de la liaison ; rend sa cause.
    fn read_link(&self, mut stream: TcpStream, reader: &mut ConsoleFrameReader, stop: &StopSignal) -> String {
        let _ = stream.set_nodelay(true); // sans importance : rien n'est envoye
        match stream.try_clone() {
            Ok(client) => lock(&self.state).client = Some(client),
            Err(e) => return read_failure(&e),
        }
        let mut buffer = [0; 4096];
        while !stop.is_stopped() {
            // Blocs de 16 seulement : un bloc sans marqueurs attend une decision ; apres un court silence du flux, il est livre tel quel. En DHD, un message n'est livre
            // que complet (le FD suivant recale de lui-meme).
            let draining = self.options.framing == ConsoleFraming::Blocks16 && reader.buffered() >= ConsoleFrameReader::BLOCK_SIZE;
            let wait = if draining {
                self.options.idle_drain.to_duration().max(Duration::from_millis(1))
            } else {
                POLL
            };
            if let Err(e) = stream.set_read_timeout(Some(wait)) {
                return read_failure(&e);
            }
            match stream.read(&mut buffer) {
                Ok(0) => return "connexion fermée par la console".to_owned(),
                Ok(n) => self.process_chunk(&buffer[..n], reader),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    if draining {
                        for frame in reader.drain() {
                            self.emit(frame);
                        }
                    }
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return read_failure(&e),
            }
        }
        String::new()
    }

    fn process_chunk(&self, chunk: &[u8], reader: &mut ConsoleFrameReader) {
        self.capture.write("RX", &console_hex::compact(chunk));
        let resyncs_before = reader.resyncs();
        let frames = reader.push(chunk);
        if reader.resyncs() != resyncs_before {
            let text = format!("recalage, {} octet(s) jetes au total", reader.discarded_bytes());
            self.capture.write("SYNC", &text);
        }
        self.update(false, |s| {
            s.bytes_received += chunk.len() as i64;
            s.resyncs = reader.resyncs();
        });
        for frame in frames {
            self.emit(frame);
        }
    }

    fn emit(&self, bytes: Vec<u8>) {
        let frame = ConsoleFrame {
            utc: self.clock.utc_now(),
            bytes,
            framing: self.options.framing,
        };
        self.update(false, |s| {
            s.frames_received += 1;
            s.last_frame_hex = Some(frame.hex());
            s.last_frame_utc = Some(frame.utc);
        });
        self.frame_received.raise_guarded(&frame, &self.source());
        self.trigger(&format!("frame:{}", frame.compact_hex()));
        for key in self.typed_trigger_keys(ConsoleMessage::parse(&frame.bytes)) {
            self.trigger(&key);
        }
    }

    /// Declencheurs types d'un message decode : etat de tranche → « fader:n:open|close » (bit a l'antenne) et « fader:n:on|off » (bit ON), un par changement (le premier
    /// etat vu est toujours signale, meme ferme : un STOP inoffensif) ; touche → « key:xxxx:down|up » et, pour la touche ON d'une tranche, « onkey:n:down|up ». Rien pour
    /// les mesureurs, les valeurs de fader et les types inconnus.
    fn typed_trigger_keys(&self, message: Option<ConsoleMessage>) -> Vec<String> {
        let mut keys = Vec::new();
        match message {
            Some(ConsoleMessage::FaderState(state)) => {
                let (on_air, on) = (state.is_on_air(), state.is_on());
                let previous = lock(&self.state).fader_states.insert(state.fader, (on_air, on));
                if previous.map(|p| p.0) != Some(on_air) {
                    keys.push(format!("fader:{}:{}", state.fader, if on_air { "open" } else { "close" }));
                }
                if previous.map(|p| p.1) != Some(on) {
                    keys.push(format!("fader:{}:{}", state.fader, if on { "on" } else { "off" }));
                }
            }
            Some(ConsoleMessage::Key(key)) => {
                let edge = if key.pressed { "down" } else { "up" };
                keys.push(format!("key:{:04X}:{edge}", key.id));
                if let Some(fader) = key.fader().filter(|_| key.is_on_key()) {
                    keys.push(format!("onkey:{fader}:{edge}"));
                }
            }
            _ => {}
        }
        keys
    }

    fn trigger(&self, key: &str) {
        self.triggered
            .raise_guarded(&format!("{}:{key}", self.options.name), &self.source());
    }

    /// `force` : publie tout de suite ; sinon au plus toutes les [`STATUS_THROTTLE`].
    fn update(&self, force: bool, change: impl FnOnce(&mut ConsoleLinkStatus)) {
        let snapshot = {
            let mut state = lock(&self.state);
            change(&mut state.status);
            let now = self.clock.utc_now();
            let raise = force || now.since(state.last_status_raise) >= STATUS_THROTTLE;
            state.status_dirty = !raise;
            if !raise {
                return;
            }
            state.last_status_raise = now;
            state.status.clone()
        };
        self.status_changed.raise_guarded(&snapshot, &self.source());
    }

    // ------------------------------------------------------------------ UDP 2201

    fn run_discovery(&self, stop: &StopSignal) {
        let port = self.options.discovery_port;
        let socket = match listen_udp(port) {
            Ok(socket) => socket,
            Err(e) => {
                let message = format!(
                    "écoute UDP {port} impossible ({}) : la recherche sur le réseau est indisponible sur ce poste (RM2200D.exe ouvert ?)",
                    os_message(&e)
                );
                tracing::warn!("{} : {message}", self.source());
                self.update(true, |s| s.discovery_error = Some(message));
                return;
            }
        };
        let mut buffer = vec![0; 65536];
        while !stop.is_stopped() {
            let Ok((n, from)) = socket.recv_from(&mut buffer) else {
                continue; // rien recu, ou une erreur passagere du reseau
            };
            let datagram = &buffer[..n];
            let now = self.clock.utc_now();
            let address = from.ip().to_string();
            let sample_hex = console_hex::compact(&datagram[..n.min(32)]);
            {
                let mut state = lock(&self.state);
                match state.discovered.iter_mut().find(|d| d.address == address) {
                    Some(d) => {
                        d.last_seen_utc = now;
                        d.datagrams += 1;
                        d.sample_hex = sample_hex;
                    }
                    None => state.discovered.push(ConsoleDiscovery {
                        address,
                        port: from.port(),
                        first_seen_utc: now,
                        last_seen_utc: now,
                        datagrams: 1,
                        sample_hex,
                    }),
                }
            }
            self.capture.write("UDP", &format!("{from} {}", console_hex::compact(datagram)));
            self.update(true, |_| {});
        }
    }
}

fn listen_udp(port: u16) -> io::Result<UdpSocket> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    socket.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)).into())?;
    socket.set_broadcast(true)?;
    socket.set_read_timeout(Some(POLL))?;
    Ok(socket.into())
}

/// Essaie chaque adresse du nom jusqu'a `limit`. `Err(None)` : le temps est ecoule.
fn connect_any(host: &str, port: i32, limit: Instant) -> Result<TcpStream, Option<io::Error>> {
    let port = u16::try_from(port).map_err(|_| Some(io::Error::from(ErrorKind::InvalidInput)))?;
    let not_found = || Some(io::Error::from(ErrorKind::NotFound));
    let addresses = (host, port).to_socket_addrs().map_err(|_| not_found())?;
    let mut last = not_found();
    for address in addresses {
        let left = limit.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(None);
        }
        match TcpStream::connect_timeout(&address, left) {
            Ok(stream) => return Ok(stream),
            // Le systeme peut abandonner de lui-meme avant la limite : c'est alors sa panne qui compte.
            Err(e) if e.kind() == ErrorKind::TimedOut && Instant::now() >= limit => return Err(None),
            Err(e) => last = Some(e),
        }
    }
    Err(last)
}

fn socket_message(error: &io::Error) -> String {
    let text = match error.kind() {
        ErrorKind::ConnectionRefused => "connexion refusée (port 2200 fermé : la console est-elle allumée ?)",
        ErrorKind::HostUnreachable | ErrorKind::NetworkUnreachable => "console injoignable sur le réseau",
        ErrorKind::TimedOut => "pas de réponse de la console",
        ErrorKind::NotFound => "adresse introuvable",
        ErrorKind::ConnectionReset => "connexion coupée par la console",
        _ => return os_message(error),
    };
    text.to_owned()
}

/// Panne de lecture, dans les termes de .NET : une phrase anglaise autour du message du systeme.
fn read_failure(error: &io::Error) -> String {
    format!("Unable to read data from the transport connection: {}.", os_message(error))
}

/// Message du systeme, sans le « (os error N) » que Rust ajoute.
fn os_message(error: &io::Error) -> String {
    let text = error.to_string();
    match text.rfind(" (os error ") {
        Some(end) => text[..end].to_owned(),
        None => text,
    }
}

/// Capture brute horodatee : un fichier par jour (`capture-<date>.log`, suite -2, -3… au-dela de 20 Mo), une ligne par lecture TCP (« RX »), par connexion, recalage ou
/// diffusion UDP. C'est ce fichier que l'on envoie pour decoder le protocole de la console.
#[derive(Debug)]
pub struct ConsoleCaptureLog {
    directory: PathBuf,
    enabled: AtomicBool,
    inner: Mutex<Capture>,
}

#[derive(Debug, Default)]
struct Capture {
    /// Fichier ouvert, son nom et sa taille.
    writer: Option<(File, u64)>,
    day: String,
    part: i32,
    failed: bool,
}

const MAX_CAPTURE_BYTES: u64 = 20 * 1024 * 1024;

impl ConsoleCaptureLog {
    pub fn new(directory: &Path) -> Self {
        ConsoleCaptureLog {
            directory: directory.to_owned(),
            enabled: AtomicBool::new(false),
            inner: Mutex::default(),
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Acquire)
    }

    pub fn set_enabled(&self, enabled: bool) {
        {
            let mut capture = lock(&self.inner);
            let was = self.enabled.swap(enabled, Ordering::AcqRel);
            capture.failed = false;
            if !enabled {
                capture.writer = None;
                return;
            }
            if was && capture.writer.is_some() {
                return;
            }
        }
        // Le fichier existe des que la case est cochee (l'operateur le voit tout de suite dans le dossier), sans attendre la premiere trame.
        self.write("INFO", "capture activee");
    }

    pub fn current_file(&self) -> Option<PathBuf> {
        let capture = lock(&self.inner);
        capture.writer.as_ref()?;
        Some(self.directory.join(Self::file_name(&capture.day, capture.part)))
    }

    pub fn file_name(day: &str, part: i32) -> String {
        if part <= 1 {
            format!("capture-{day}.log")
        } else {
            format!("capture-{day}-{part}.log")
        }
    }

    pub fn write(&self, kind: &str, text: &str) {
        let mut capture = lock(&self.inner);
        if !self.enabled() || capture.failed {
            return;
        }
        let now = Local::now();
        let line = format!("{} {kind} {text}", now.format("%Y-%m-%dT%H:%M:%S%.3f%:z"));
        if let Err(e) = capture.append(&self.directory, now.format("%Y%m%d").to_string(), &line) {
            capture.failed = true;
            tracing::warn!(
                "Capture console : ecriture impossible dans {} ({e}) ; capture suspendue",
                self.directory.display()
            );
        }
    }

    /// Ferme le fichier courant (il se rouvre en ajout a la prochaine ligne) : lisible par d'autres outils entre-temps.
    pub fn close(&self) {
        lock(&self.inner).writer = None;
    }
}

impl Capture {
    fn append(&mut self, directory: &Path, day: String, line: &str) -> io::Result<()> {
        let mut writer = self.writer.take().filter(|_| day == self.day);
        if writer.is_none() {
            self.day = day;
            self.part = 1;
        } else if writer.as_ref().is_some_and(|(_, written)| *written > MAX_CAPTURE_BYTES) {
            writer = None;
            self.part += 1;
        }
        let (mut file, written) = match writer {
            Some(open) => open,
            None => {
                std::fs::create_dir_all(directory)?;
                let path = directory.join(ConsoleCaptureLog::file_name(&self.day, self.part));
                let file = OpenOptions::new().append(true).create(true).open(path)?;
                let written = file.metadata()?.len();
                (file, written)
            }
        };
        let end = if cfg!(windows) { "\r\n" } else { "\n" };
        file.write_all(format!("{line}{end}").as_bytes())?;
        self.writer = Some((file, written + line.len() as u64 + 2));
        Ok(())
    }
}
