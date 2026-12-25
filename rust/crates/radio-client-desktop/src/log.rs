//! Journal des incidents du poste : `ui-errors.log`, dans son dossier.

use std::{
    collections::HashMap,
    fmt,
    fs::OpenOptions,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use chrono::Local;
use radio_client_presentation::abstractions::write_to_disk;

pub const FILE_NAME: &str = "ui-errors.log";

#[derive(Debug, Clone)]
pub struct Log(Arc<PathBuf>);

impl Log {
    pub fn new(data_dir: &Path) -> Self {
        Self(Arc::new(data_dir.join(FILE_NAME)))
    }

    /// Ecrit sur le fil des ecritures : appelable de partout, sans attendre le disque.
    pub fn write(&self, message: &str) {
        let (path, line) = (self.0.clone(), line(message));
        write_to_disk(move || append(&path, &line));
    }

    pub fn sink(&self) -> Arc<dyn Fn(&str) + Send + Sync> {
        let log = self.clone();
        Arc::new(move |message| log.write(message))
    }
}

fn line(message: &str) -> String {
    let end = if cfg!(windows) { "\r\n" } else { "\n" };
    // Le format « O » de .NET : sept decimales.
    let now = Local::now();
    let ticks = now.timestamp_subsec_nanos() / 100;
    format!(
        "{}.{ticks:07}{} [avalonia] {message}{end}",
        now.format("%Y-%m-%dT%H:%M:%S"),
        now.format("%:z")
    )
}

/// Un journal qui ne s'ecrit pas n'arrete pas le poste.
fn append(path: &Path, line: &str) {
    let written = OpenOptions::new().create(true).append(true).open(path);
    drop(written.and_then(|mut file| file.write_all(line.as_bytes())));
}

/// Un avertissement repete n'est ecrit qu'une fois par periode : un serveur absent toute la nuit ne remplit pas le disque.
const REPEAT: Duration = Duration::from_secs(600);

/// Les avertissements des autres modules vont au meme journal.
struct Warnings {
    log: Log,
    last: Mutex<HashMap<String, Instant>>,
}

impl Warnings {
    fn is_new(&self, message: &str, now: Instant) -> bool {
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        last.retain(|_, written| now.duration_since(*written) < REPEAT);
        let is_new = !last.contains_key(message);
        if is_new {
            last.insert(message.to_owned(), now);
        }
        is_new
    }
}

/// A poser une fois, au lancement.
pub fn install_warnings(log: &Log) {
    // Un essai qui a deja le sien le garde.
    drop(tracing::subscriber::set_global_default(Warnings {
        log: log.clone(),
        last: Mutex::default(),
    }));
}

/// Les avertissements et les erreurs de Velopack (installation, telechargement, application) vont au meme journal.
pub fn install_velopack(log: &Log) {
    if log::set_boxed_logger(Box::new(VelopackLog(log.clone()))).is_ok() {
        log::set_max_level(log::LevelFilter::Warn);
    }
}

struct VelopackLog(Log);

impl log::Log for VelopackLog {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::Level::Warn && metadata.target().starts_with("velopack")
    }

    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata()) {
            let level = if record.level() == log::Level::Error { "Error" } else { "Warning" };
            self.0.write(&format!("Velopack {level} : {}", record.args()));
        }
    }

    fn flush(&self) {}
}

impl tracing::Subscriber for Warnings {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        *metadata.level() <= tracing::Level::WARN && metadata.target().starts_with("radio_")
    }

    fn event(&self, event: &tracing::Event<'_>) {
        let mut message = Message::default();
        event.record(&mut message);
        if self.is_new(&message.0, Instant::now()) {
            self.log.write(&message.0);
        }
    }

    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

#[derive(Default)]
struct Message(String);

impl tracing::field::Visit for Message {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn fmt::Debug) {
        use fmt::Write as _;
        let _ = match field.name() {
            "message" => write!(self.0, "{value:?}"),
            name => write!(self.0, " {name}={value:?}"),
        };
    }
}

#[cfg(test)]
mod tests {
    use radio_client_presentation::abstractions::flush_disk;

    use super::*;
    use crate::testing::Scratch;

    #[test]
    fn a_repeated_warning_is_written_once() {
        let warnings = Warnings {
            log: Log::new(Path::new("absent")),
            last: Mutex::default(),
        };
        let now = Instant::now();
        assert!(warnings.is_new("Serveur injoignable", now));
        assert!(!warnings.is_new("Serveur injoignable", now + REPEAT / 2));
        assert!(warnings.is_new("Autre chose", now + REPEAT / 2));
        assert!(warnings.is_new("Serveur injoignable", now + REPEAT));
    }

    #[test]
    fn a_line_has_its_time_and_its_text() {
        let scratch = Scratch::new("log");
        let log = Log::new(scratch.path());
        log.write("Console : muette");
        log.write("Deux");
        flush_disk();
        let text = std::fs::read_to_string(scratch.path().join(FILE_NAME)).unwrap();
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        let (time, rest) = lines[0].split_once(' ').unwrap();
        assert_eq!(rest, "[avalonia] Console : muette");
        assert_eq!(time.len(), "2026-12-25T10:20:30.1234567+01:00".len());
        assert!(chrono::DateTime::parse_from_rfc3339(time).is_ok(), "{time}");
    }
}
