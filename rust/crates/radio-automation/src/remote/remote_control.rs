//! Porte de `RemoteControl.cs`.

use std::io::{ErrorKind, Read};
use std::sync::{Arc, LazyLock, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use radio_contracts::text::{parse_int, upper};
use regex::Regex;

use crate::event::Event;
use crate::sync::{StopSignal, join_timeout, lock};

/// Peripherique de telecommande (GPIO serie / USB, console, protocoles constructeurs) : produit des declenchements nommes que le moteur d'actions relie a des listes
/// (`TriggerKind::Gpio`, cle « peripherique:broche:front »). DHD / Lawo / Axia / Wheatstone / Ember+ s'implementent derriere ce trait (non livres en V1).
pub trait RemoteControlDevice: Send + Sync {
    fn name(&self) -> &str;
    fn is_open(&self) -> bool;
    /// Cle de declenchement, ex. « pupitre:3:up ».
    fn triggered(&self) -> &Event<str>;
    fn fault(&self) -> &Event<str>;
    fn start(&self);
    fn stop(&self);
}

/// Boitier GPIO sur port serie (USB) : lignes texte, une par changement d'entree. Formats acceptes (insensibles a la casse) : « GPI 3 ON », « GPI3=1 », « IN 3 HIGH »,
/// « 3:1 », « I3+ ». ON / 1 / HIGH / + = front montant (up), OFF / 0 / LOW / - = descendant (down). Reconnexion automatique si le port disparait (cable debranche).
/// Aucune trame construite ici n'est envoyee au boitier.
pub struct SerialGpioDevice {
    shared: Arc<Shared>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

struct Shared {
    name: String,
    port: String,
    baud: u32,
    stop: StopSignal,
    open: Mutex<bool>,
    triggered: Event<str>,
    fault: Event<str>,
}

static LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*(?:GPI|GPIO|IN|I)?\s*([0-9]{1,3})\s*[:= ]?\s*(ON|OFF|1|0|HIGH|LOW|\+|-)\s*$").expect("expression valide")
});

const READ_TIMEOUT: Duration = Duration::from_secs(1);
const RETRY: Duration = Duration::from_secs(5);

impl SerialGpioDevice {
    pub const DEFAULT_BAUD: u32 = 9600;

    pub fn new(name: &str, port: &str, baud: u32) -> Self {
        SerialGpioDevice {
            shared: Arc::new(Shared {
                name: name.to_owned(),
                port: port.to_owned(),
                baud,
                stop: StopSignal::new(),
                open: Mutex::new(false),
                triggered: Event::new(),
                fault: Event::new(),
            }),
            thread: Mutex::new(None),
        }
    }

    /// « COM3:9600:pupitre » ou « /dev/ttyUSB0:115200:regie » ; nom par defaut = nom du port.
    pub fn from_spec(spec: &str) -> Self {
        let mut parts = spec.split(':');
        let port = parts.next().unwrap_or("");
        let baud = parts
            .next()
            .and_then(parse_int)
            .map_or(Self::DEFAULT_BAUD, |b| u32::try_from(b).unwrap_or(0));
        let name = match parts.next() {
            Some(name) if !name.is_empty() => name.to_owned(),
            _ => port.replace("/dev/", "").to_lowercase(),
        };
        Self::new(&name, port, baud)
    }

    /// Analyse une ligne ; `None` si elle n'est pas un evenement GPIO. Public pour les tests et les autres transports (TCP).
    pub fn parse(device_name: &str, line: &str) -> Option<String> {
        let m = LINE.captures(line)?;
        let edge = match upper(&m[2]).as_str() {
            "ON" | "1" | "HIGH" | "+" => "up",
            _ => "down",
        };
        Some(format!("{device_name}:{}:{edge}", parse_int(&m[1])?))
    }
}

impl Shared {
    fn run(&self) {
        while !self.stop.is_stopped() {
            let result = self.listen();
            *lock(&self.open) = false;
            if let Err(error) = result
                && !self.stop.is_stopped()
            {
                tracing::warn!("GPIO {} : {error} ; nouvel essai dans 5 s", self.name);
                self.fault.raise_guarded(&error, &format!("GPIO {}", self.name));
                self.stop.wait(RETRY);
            }
        }
    }

    fn listen(&self) -> Result<(), String> {
        let mut port = serialport::new(&self.port, self.baud)
            .timeout(READ_TIMEOUT)
            .dtr_on_open(true)
            .open()
            .map_err(|e| e.to_string())?;
        *lock(&self.open) = true;
        tracing::info!("GPIO {} : port {} ouvert a {} bauds", self.name, self.port, self.baud);
        let mut line = Vec::new();
        let mut buffer = [0; 256];
        while !self.stop.is_stopped() {
            let n = match port.read(&mut buffer) {
                Ok(0) => return Err("le port serie s'est ferme".to_owned()),
                Ok(n) => n,
                Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::Interrupted | ErrorKind::WouldBlock) => continue,
                Err(e) => return Err(e.to_string()),
            };
            for &b in &buffer[..n] {
                if b != b'\n' {
                    line.push(b);
                    continue;
                }
                let text = String::from_utf8_lossy(&line);
                if let Some(key) = SerialGpioDevice::parse(&self.name, &text) {
                    self.triggered.raise_guarded(&key, &format!("GPIO {}", self.name));
                }
                line.clear();
            }
        }
        Ok(())
    }
}

impl RemoteControlDevice for SerialGpioDevice {
    fn name(&self) -> &str {
        &self.shared.name
    }

    fn is_open(&self) -> bool {
        *lock(&self.shared.open)
    }

    fn triggered(&self) -> &Event<str> {
        &self.shared.triggered
    }

    fn fault(&self) -> &Event<str> {
        &self.shared.fault
    }

    /// Sans effet si le boitier est deja demarre. Un boitier arrete ne redemarre pas.
    fn start(&self) {
        let mut thread = lock(&self.thread);
        if thread.is_none() {
            let shared = self.shared.clone();
            let spawned = std::thread::Builder::new()
                .name(format!("gpio-{}", self.shared.name))
                .spawn(move || shared.run());
            *thread = Some(spawned.expect("le systeme refuse un thread"));
        }
    }

    fn stop(&self) {
        self.shared.stop.stop();
        if let Some(thread) = lock(&self.thread).take_if(|t| t.thread().id() != std::thread::current().id()) {
            join_timeout(thread, Duration::from_secs(2));
        }
    }
}

impl Drop for SerialGpioDevice {
    fn drop(&mut self) {
        self.stop();
    }
}
