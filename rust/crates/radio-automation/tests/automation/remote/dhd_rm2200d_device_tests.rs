//! Pilote DHD RM2200D contre un serveur TCP local : trames livrees et comptees, capture ecrite, reconnexion a recul exponentiel apres une coupure, arret propre, ecoute UDP de decouverte,
//! analyse de la specification de ligne de commande.

use std::io::Write;
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use radio_audio::TimeSpan;
use radio_automation::Event;
use radio_automation::remote::*;
use regex::Regex;

use super::{block, hex};
use crate::common::{assert_contains, ms, sleep_ms, wait_until};

/// Dossier de capture propre au test, efface a la fin.
struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let name = format!(
            "radio-console-tests-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let dir = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }

    fn options(&self, port: u16, framing: ConsoleFraming) -> DhdRm2200dOptions {
        DhdRm2200dOptions {
            host: "127.0.0.1".to_owned(),
            port: port.into(),
            framing,
            enable_discovery: false,
            capture_directory: Some(self.0.clone()),
            capture_enabled: true,
            initial_backoff: ms(50),
            max_backoff: ms(200),
            idle_drain: ms(50),
            connect_timeout: TimeSpan::from_secs(2),
            ..Default::default()
        }
    }

    fn files(&self) -> Vec<PathBuf> {
        std::fs::read_dir(&self.0).unwrap().map(|f| f.unwrap().path()).collect()
    }

    /// Le seul fichier de capture du dossier.
    fn capture(&self) -> (PathBuf, String) {
        let files = self.files();
        let [file] = &files[..] else {
            panic!("un seul fichier attendu : {files:?}")
        };
        (file.clone(), read(file))
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

fn listen() -> (TcpListener, u16) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    (listener, port)
}

/// La prochaine connexion du pilote, attendue 5 s au plus.
fn accept(listener: &TcpListener) -> TcpStream {
    listener.set_nonblocking(true).unwrap();
    let mut accepted = None;
    wait_until(
        || {
            accepted = accepted.take().or_else(|| listener.accept().ok());
            accepted.is_some()
        },
        5.0,
        "connexion du pilote",
    );
    let (stream, _) = accepted.unwrap();
    stream.set_nonblocking(false).unwrap();
    stream.set_nodelay(true).unwrap();
    stream
}

type Seen<T> = Arc<Mutex<Vec<T>>>;

fn record<T: ?Sized + ToOwned>(event: &Event<T>) -> Seen<T::Owned>
where
    T::Owned: Send + 'static,
{
    let seen = Seen::default();
    let into: Seen<T::Owned> = seen.clone();
    event.subscribe(move |value| into.lock().unwrap().push(value.to_owned()));
    seen
}

struct Bench {
    device: DhdRm2200dDevice,
    frames: Seen<ConsoleFrame>,
    keys: Seen<String>,
    statuses: Seen<ConsoleLinkStatus>,
    faults: Seen<String>,
}

impl Bench {
    fn start(options: DhdRm2200dOptions) -> Self {
        let device = DhdRm2200dDevice::new(options);
        let bench = Bench {
            frames: record(device.frame_received()),
            keys: record(device.triggered()),
            statuses: record(device.status_changed()),
            faults: record(device.fault()),
            device,
        };
        bench.device.start();
        bench
    }

    fn status(&self) -> ConsoleLinkStatus {
        self.device.status()
    }

    fn wait_connected(&self) {
        wait_until(|| self.status().is_connected(), 8.0, "connexion");
    }

    fn wait_frames(&self, count: usize) {
        wait_until(|| self.frames.lock().unwrap().len() == count, 8.0, "trames");
    }

    fn frame_hex(&self) -> Vec<String> {
        self.frames.lock().unwrap().iter().map(ConsoleFrame::hex).collect()
    }
}

#[test]
fn spec_parses_host_port_and_framing() {
    let parse = |spec| DhdRm2200dDevice::parse_spec(spec).unwrap();
    let o = parse("dhd:192.168.1.50");
    assert_eq!((o.host.as_str(), o.port), ("192.168.1.50", 2200));
    assert_eq!(o.framing, ConsoleFraming::Dhd, "le protocole decode est le defaut");
    let raw = parse("192.168.1.50:2210:raw");
    assert_eq!((raw.port, raw.framing), (2210, ConsoleFraming::Raw));
    let blocks = parse("dhd:console-regie:blocks16");
    assert_eq!((blocks.host.as_str(), blocks.framing), ("console-regie", ConsoleFraming::Blocks16));
    assert_eq!(parse("dhd:192.168.10.2:2200:dhd").framing, ConsoleFraming::Dhd);
    assert_eq!(DhdRm2200dOptions::default().framing, ConsoleFraming::Dhd);
    assert!(DhdRm2200dDevice::parse_spec("dhd:").is_err());
    assert_contains(
        DhdRm2200dDevice::parse_spec("dhd:1.2.3.4:xyz").err().as_ref().map(|e| e.0.as_str()),
        "xyz",
    );
    let device = DhdRm2200dDevice::from_spec("dhd:10.0.0.9:2200").unwrap();
    assert_eq!((ConsoleLink::name(&device), device.host()), ("dhd", "10.0.0.9"));
    assert_eq!(device.status().state, ConsoleLinkState::Disconnected);
}

#[test]
fn backoff_doubles_from_one_second_to_thirty_and_resets() {
    let mut b = ReconnectBackoff::new(TimeSpan::from_secs(1), TimeSpan::from_secs(30));
    let delays: Vec<_> = (0..7).map(|_| b.next_delay()).collect();
    assert_eq!(delays, [1, 2, 4, 8, 16, 30, 30].map(TimeSpan::from_secs));
    assert_eq!(b.attempts(), 7);
    b.reset();
    assert_eq!(b.next_delay(), TimeSpan::from_secs(1));
    assert_eq!(b.attempts(), 1);
}

#[test]
fn frames_from_a_local_listener_are_delivered_counted_captured_and_turned_into_trigger_keys() {
    let dir = Dir::new();
    let (listener, port) = listen();
    let b = Bench::start(dir.options(port, ConsoleFraming::Blocks16));
    let mut client = accept(&listener);
    b.wait_connected();
    assert!(b.device.is_open());
    let sent = [block(2, 0x110E_0001, &[1, 1]), block(2, 0x110E_0001, &[1, 0]), vec![0x77; 16]];
    client.write_all(&sent[..2].concat()).unwrap();
    client.write_all(&sent[2]).unwrap(); // bloc sans marqueurs, seul : livre apres le silence de 50 ms

    b.wait_frames(3);
    for (frame, bytes) in b.frames.lock().unwrap().iter().zip(&sent) {
        assert_eq!((&frame.bytes, frame.framing), (bytes, ConsoleFraming::Blocks16));
    }
    let keys = sent.each_ref().map(|bytes| format!("dhd:frame:{}", console_hex::compact(bytes)));
    wait_until(|| b.keys.lock().unwrap().len() == 3, 2.0, "declencheurs");
    assert_eq!(*b.keys.lock().unwrap(), keys);
    let counted = || (b.status().frames_received, b.status().bytes_received) == (3, 48);
    wait_until(counted, 2.0, "compteurs");
    let status = b.status();
    assert_eq!(status.last_frame_hex, Some(console_hex::format(&sent[2])));
    assert!(status.connected_since_utc.is_some());
    assert_eq!(status.last_error, None);
    let states: Vec<_> = b.statuses.lock().unwrap().iter().map(|s| s.state).collect();
    assert!(states.contains(&ConsoleLinkState::Connecting) && states.contains(&ConsoleLinkState::Connected));

    b.device.stop();
    assert_eq!(b.status().state, ConsoleLinkState::Disconnected);
    let (_, text) = dir.capture();
    assert_contains(Some(&text), &format!(" CONNECT 127.0.0.1:{port}"));
    // Une ligne RX par lecture TCP : selon le systeme, les deux ecritures du test arrivent en une ou deux lectures.
    let rx: String = text.lines().filter_map(|l| l.split_once(" RX ")).map(|(_, bytes)| bytes).collect();
    assert_eq!(
        rx,
        console_hex::compact(&sent.concat()),
        "tous les octets recus sont captures, dans l'ordre"
    );
}

#[test]
fn link_reconnects_with_backoff_after_the_console_closes_the_connection() {
    let dir = Dir::new();
    let (listener, port) = listen();
    let b = Bench::start(dir.options(port, ConsoleFraming::Blocks16));
    let bytes = block(1, 0x110E_0002, &[1]);
    let mut first = accept(&listener);
    first.write_all(&bytes).unwrap();
    b.wait_frames(1);
    drop(first); // la console coupe

    let mut second = accept(&listener);
    wait_until(|| b.status().is_connected() && b.status().attempts >= 2, 8.0, "reconnexion");
    second.write_all(&bytes).unwrap();
    b.wait_frames(2);
    let lost = |s: &ConsoleLinkStatus| s.state == ConsoleLinkState::Disconnected && s.last_error.is_some() && s.next_attempt_utc.is_some();
    let why = "la coupure est ecrite avec l'heure du prochain essai";
    assert!(b.statuses.lock().unwrap().iter().any(lost), "{why}");
    assert_eq!(
        b.faults.lock().unwrap().len(),
        1,
        "une seule alerte par coupure, pas une par tentative"
    );
    drop(second);
    b.device.stop();
}

#[test]
fn unreachable_console_keeps_retrying_and_stop_returns_promptly() {
    let dir = Dir::new();
    let (listener, port) = listen();
    drop(listener); // port ferme : connexion refusee
    let b = Bench::start(dir.options(port, ConsoleFraming::Blocks16));
    // Large : Windows met 2 s a constater un port ferme.
    wait_until(|| b.status().attempts >= 3, 15.0, "recul 50 → 100 → 200 ms");
    assert_ne!(b.status().state, ConsoleLinkState::Connected);
    assert!(b.status().last_error.is_some_and(|e| !e.is_empty()));
    let start = Instant::now();
    b.device.stop();
    assert!(start.elapsed() < Duration::from_secs(3));
    assert_eq!(b.status().state, ConsoleLinkState::Disconnected);
    assert!(!b.device.is_open());
}

#[test]
fn raw_framing_delivers_reads_as_frames() {
    let dir = Dir::new();
    let (listener, port) = listen();
    let b = Bench::start(dir.options(port, ConsoleFraming::Raw));
    accept(&listener).write_all(&[1, 2, 3, 4, 5]).unwrap();
    let received = || b.frames.lock().unwrap().iter().flat_map(|f| f.bytes.clone()).collect::<Vec<_>>();
    wait_until(|| received() == [1, 2, 3, 4, 5], 8.0, "octets recus");
    assert_eq!(b.frames.lock().unwrap()[0].framing, ConsoleFraming::Raw);
    b.device.stop();
}

/// Octets reels de la console (echappements compris), coupes en deux ecritures au milieu d'un message : trames desechappees, declencheurs types.
#[test]
fn dhd_framing_unescapes_real_bytes_split_across_reads_and_raises_typed_triggers() {
    let dir = Dir::new();
    let (listener, port) = listen();
    let b = Bench::start(dir.options(port, ConsoleFraming::Dhd));
    let mut client = accept(&listener);
    b.wait_connected();
    // Touche ON du fader 2 appuyee, etat « ON, ferme », mesureurs avec un echappement (F8 0D → FD) coupes entre deux ecritures, fader a l'antenne, touche relachee, fader 2 OFF, valeur C8
    // (informative).
    let first = hex("FD 04 47 00 0F 01 FD 06 C9 02 20 28 00 0C FD 0E 50 00 80 D1 F8");
    let second =
        hex("0D 1F 80 BA 6B A6 80 BA 6B A6 FD 06 C9 02 60 28 00 0C FD 04 47 00 0F 00 FD 06 C9 02 00 28 00 0C FD 06 C8 02 03 44 00 12");
    client.write_all(&first).unwrap();
    b.wait_frames(2);
    sleep_ms(120); // plus long que l'attente des blocs de 16 : rien ne doit sortir d'un message DHD partiel
    assert_eq!(b.frame_hex().len(), 2, "le message de mesureurs attend sa fin");
    client.write_all(&second).unwrap();
    b.wait_frames(7);
    let expected = [
        "FD 04 47 00 0F 01",
        "FD 06 C9 02 20 28 00 0C",
        "FD 0E 50 00 80 D1 FD 1F 80 BA 6B A6 80 BA 6B A6",
        "FD 06 C9 02 60 28 00 0C",
        "FD 04 47 00 0F 00",
        "FD 06 C9 02 00 28 00 0C",
        "FD 06 C8 02 03 44 00 12",
    ];
    assert_eq!(b.frame_hex(), expected);
    assert!(b.frames.lock().unwrap().iter().all(|f| f.framing == ConsoleFraming::Dhd));
    wait_until(|| b.status().frames_received == 7, 2.0, "compteur");
    let (raw, typed): (Vec<_>, Vec<_>) = b.keys.lock().unwrap().iter().cloned().partition(|k| k.starts_with("dhd:frame:"));
    assert_eq!(
        typed,
        [
            "dhd:key:000F:down",
            "dhd:onkey:2:down",
            "dhd:fader:2:close",
            "dhd:fader:2:on",
            "dhd:fader:2:open",
            "dhd:key:000F:up",
            "dhd:onkey:2:up",
            "dhd:fader:2:close",
            "dhd:fader:2:off",
        ]
    );
    let compact = expected.map(|h| format!("dhd:frame:{}", h.replace(' ', "")));
    assert_eq!(raw, compact, "la trame brute desechappee reste un declencheur");
    assert_eq!(b.status().resyncs, 0);
    assert_eq!(b.status().last_frame_hex.as_deref(), Some(expected[6]));
    b.device.stop();
    let (_, capture) = dir.capture();
    assert_contains(Some(&capture), &format!(" CONNECT 127.0.0.1:{port} Dhd"));
    for read in [&first, &second] {
        let line = format!(" RX {}", console_hex::compact(read));
        assert!(
            capture.contains(&line),
            "la capture garde les lectures brutes, echappements compris"
        );
    }
}

#[test]
fn beacon_of_the_console_gives_its_address_and_mask() {
    let parse = |text| DhdBeacon::parse_hex(Some(text));
    let beacon = parse("DEADBEEF0000032624010898C0A80A02FFFFFF000000000000000000C0A80A02").unwrap();
    assert_eq!(beacon.address.to_string(), "192.168.10.2");
    assert_eq!(beacon.mask.to_string(), "255.255.255.0");
    assert_eq!(parse("524D3232"), None);
    assert_eq!(DhdBeacon::parse_hex(None), None);
    assert_eq!(DhdBeacon::parse(&[0xDE, 0xAD, 0xBE, 0xEF, 1, 2]), None, "trop court");
}

#[test]
fn discovery_records_udp_sources_and_an_empty_host_only_listens() {
    let dir = Dir::new();
    let udp_port = UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let options = DhdRm2200dOptions {
        host: String::new(),
        enable_discovery: true,
        discovery_port: udp_port,
        capture_directory: Some(dir.0.clone()),
        capture_enabled: true,
        ..Default::default()
    };
    let device = DhdRm2200dDevice::new(options);
    device.start();
    assert_contains(device.status().last_error.as_deref(), "aucune adresse");
    let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
    let mut sent = Instant::now();
    sleep_ms(100); // le temps que l'ecoute se pose ; ensuite un envoi toutes les 200 ms jusqu'a etre entendu
    let heard = || {
        if sent.elapsed() > Duration::from_millis(100) {
            let _ = sender.send_to(b"RM22", ("127.0.0.1", udp_port));
            sent = Instant::now();
        }
        !device.discovered().is_empty()
    };
    wait_until(heard, 5.0, "console entendue");
    let found = device.discovered();
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].address.as_str(), found[0].sample_hex.as_str()), ("127.0.0.1", "524D3232"));
    assert!(found[0].datagrams >= 1);
    device.stop();
    assert_contains(Some(&dir.capture().1), " UDP 127.0.0.1:");
}

#[test]
fn capture_log_rolls_by_day_name_and_can_be_switched_off() {
    let dir = Dir::new();
    let log = ConsoleCaptureLog::new(&dir.0);
    log.write("RX", "00");
    assert!(dir.files().is_empty(), "capture desactivee : rien n'est ecrit");
    log.set_enabled(true);
    log.write("RX", "0A00");
    log.write("SYNC", "recalage");
    let (file, text) = dir.capture();
    let today = chrono::Local::now().format("%Y%m%d").to_string();
    assert_eq!(
        file.file_name().unwrap().to_str(),
        Some(ConsoleCaptureLog::file_name(&today, 1).as_str())
    );
    assert_eq!(log.current_file(), Some(file));
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines.len(), 3, "l'en-tete « capture activee » puis les deux lignes ecrites");
    assert_contains(Some(lines[0]), "INFO capture activee");
    let line = Regex::new(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}[+-]\d{2}:\d{2} RX 0A00$").unwrap();
    assert!(line.is_match(lines[1]), "{}", lines[1]);
    assert_eq!(ConsoleCaptureLog::file_name("20260924", 2), "capture-20260924-2.log");
    log.set_enabled(false);
    assert_eq!(log.current_file(), None);
}

#[test]
fn enabling_the_capture_creates_the_file_at_once_with_a_header_line() {
    let dir = Dir::new();
    let log = ConsoleCaptureLog::new(&dir.0);
    assert_eq!(log.current_file(), None);
    log.set_enabled(true);
    let file = log
        .current_file()
        .expect("le fichier existe des que la case est cochee, sans attendre une trame");
    assert_contains(Some(&read(&file)), "INFO capture activee");
    log.set_enabled(true);
    assert_eq!(
        read(&file).lines().count(),
        1,
        "re-cocher une capture deja active n'ecrit rien de plus"
    );
    log.set_enabled(false);
    assert_eq!(log.current_file(), None);
}
