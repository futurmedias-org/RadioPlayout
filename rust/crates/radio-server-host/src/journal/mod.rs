//! Journal du programme (ADR-0042) : la console toujours, des fichiers journaliers sauf `RADIO_Logging__Directory=off`.
//!
//! Une commande ecrit ses lignes au fil de l'eau. [`Journal::detach`] confie l'ecriture a un fil : un disque lent ou un tube plein ne retient plus ni le
//! moteur audio ni les taches ; la file est bornee, les lignes de trop sont comptees.

mod files;
mod layer;

use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use tracing::level_filters::LevelFilter;
use tracing_subscriber::layer::SubscriberExt;

use self::files::DailyFiles;
use self::layer::{JournalLayer, Line};
use crate::configuration::{Configuration, base_directory};

const QUEUE_CAPACITY: usize = 8192;
const FLUSH_ON_STOP: Duration = Duration::from_secs(5);

pub struct JournalOptions {
    pub level: LevelFilter,
    pub json: bool,
    /// `None` : la console seule.
    pub directory: Option<PathBuf>,
}

impl JournalOptions {
    pub fn read(config: &Configuration) -> Self {
        let directory = match config.get("Logging:Directory") {
            Some(directory) if directory.is_empty() || directory.eq_ignore_ascii_case("off") => None,
            Some(directory) => Some(PathBuf::from(directory)),
            None => Some(base_directory().join("logs")),
        };
        JournalOptions {
            level: config.get("LOG_LEVEL").and_then(layer::parse_level).unwrap_or(LevelFilter::INFO),
            json: config.get("LOG_FORMAT").is_some_and(|format| format.eq_ignore_ascii_case("json")),
            directory,
        }
    }
}

enum Message {
    Line(Line),
    Flush(SyncSender<()>),
}

struct Sinks {
    files: Option<DailyFiles>,
}

impl Sinks {
    /// Une panne de la console ou du disque ne peut s'ecrire nulle part.
    fn write(&mut self, line: &Line) {
        let mut out = std::io::stdout().lock();
        _ = out.write_all(line.console.as_bytes()).and_then(|()| out.flush());
        if let Some(files) = &mut self.files {
            files.write(line.at.date_naive(), &line.file);
        }
    }
}

struct Shared {
    sinks: Mutex<Sinks>,
    queue: OnceLock<SyncSender<Message>>,
    lost: AtomicU64,
}

impl Shared {
    fn sinks(&self) -> MutexGuard<'_, Sinks> {
        self.sinks.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn write(&self, line: Line) {
        let Some(queue) = self.queue.get() else {
            return self.sinks().write(&line);
        };
        match queue.try_send(Message::Line(line)) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => _ = self.lost.fetch_add(1, Ordering::Relaxed),
            Err(TrySendError::Disconnected(Message::Line(line))) => self.sinks().write(&line),
            Err(TrySendError::Disconnected(Message::Flush(_))) => {}
        }
    }
}

#[derive(Clone)]
pub struct Journal {
    shared: Arc<Shared>,
    json: bool,
}

impl Journal {
    /// Installe le journal du processus. Un dossier impossible a creer arrete le programme.
    pub fn install(options: JournalOptions) -> std::io::Result<Self> {
        let files = options.directory.map(DailyFiles::open).transpose()?;
        let shared = Arc::new(Shared {
            sinks: Mutex::new(Sinks { files }),
            queue: OnceLock::new(),
            lost: AtomicU64::new(0),
        });
        let journal = Journal {
            shared,
            json: options.json,
        };
        let writer = journal.shared.clone();
        let layer = JournalLayer::new(options.level, options.json, move |line| writer.write(line));
        let subscriber = tracing_subscriber::registry().with(layer);
        _ = tracing::subscriber::set_global_default(subscriber);
        std::panic::set_hook(Box::new(|panic| {
            let place = panic.location().map(ToString::to_string).unwrap_or_default();
            let text = panic.payload_as_str().unwrap_or("sans texte");
            tracing::error!("Panne interne ({place}) : {text}");
        }));
        Ok(journal)
    }

    /// Pour un programme qui dure : l'ecriture passe sur son propre fil.
    pub fn detach(&self) {
        let (sender, receiver) = sync_channel(QUEUE_CAPACITY);
        if self.shared.queue.get().is_some() {
            return;
        }
        let shared = self.shared.clone();
        let json = self.json;
        let run = move || {
            for message in receiver {
                match message {
                    Message::Line(line) => shared.sinks().write(&line),
                    Message::Flush(done) => _ = done.send(()),
                }
                let lost = shared.lost.swap(0, Ordering::Relaxed);
                if lost > 0 {
                    let line = Line::warning(
                        json,
                        module_path!(),
                        format!("Journal : {lost} ligne(s) perdue(s), ecriture trop lente"),
                    );
                    shared.sinks().write(&line);
                }
            }
        };
        if std::thread::Builder::new().name("journal".to_owned()).spawn(run).is_ok() {
            _ = self.shared.queue.set(sender);
        }
    }

    /// Attend que les lignes deja demandees soient ecrites, quelques secondes au plus.
    pub fn flush(&self) {
        let Some(queue) = self.shared.queue.get() else { return };
        let (done, wait) = sync_channel(1);
        if queue.try_send(Message::Flush(done)).is_ok() {
            _ = wait.recv_timeout(FLUSH_ON_STOP);
        }
    }
}
