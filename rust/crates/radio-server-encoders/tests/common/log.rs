//! Journal garde en memoire. Un seul abonne `tracing` par binaire de test : les threads du serveur n'heritent pas d'un abonne local. Chaque ligne
//! est « niveau texte », les niveaux nommes comme dans la version C#.

use std::cell::RefCell;
use std::fmt::{Debug, Write};
use std::rc::Rc;
use std::sync::{Arc, Mutex, Once};

use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::{Context, SubscriberExt};

static ALL: Mutex<Vec<String>> = Mutex::new(Vec::new());
type Sink = Rc<dyn Fn(&str)>;

thread_local! {
    static HERE: RefCell<Option<Sink>> = const { RefCell::new(None) };
}

struct Collector;

struct Message(String);

impl Visit for Message {
    fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
        if field.name() == "message" {
            let _ = write!(self.0, "{value:?}");
        }
    }
}

impl<S: Subscriber> Layer<S> for Collector {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        if !event.metadata().target().starts_with("radio_") {
            return;
        }
        let level = match *event.metadata().level() {
            Level::ERROR => "Error",
            Level::WARN => "Warning",
            Level::INFO => "Information",
            Level::DEBUG => "Debug",
            Level::TRACE => "Trace",
        };
        let mut message = Message(format!("{level} "));
        event.record(&mut message);
        if let Some(sink) = HERE.with_borrow(Clone::clone) {
            sink(&message.0);
        }
        ALL.lock().unwrap().push(message.0);
    }
}

fn install() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| tracing::subscriber::set_global_default(tracing_subscriber::registry().with(Collector)).unwrap());
}

/// Lignes ecrites par tous les threads depuis la creation. Les tests d'un meme binaire tournent ensemble : filtrer par contenu.
pub struct Journal(usize);

impl Journal {
    pub fn start() -> Self {
        install();
        Journal(ALL.lock().unwrap().len())
    }

    pub fn lines(&self) -> Vec<String> {
        ALL.lock().unwrap()[self.0..].to_vec()
    }

    pub fn matching(&self, text: &str) -> Vec<String> {
        self.lines().into_iter().filter(|l| l.contains(text)).collect()
    }
}

/// Appelle `sink` pour chaque ligne ecrite par ce thread, jusqu'a la fin de la valeur rendue.
pub fn on_this_thread(sink: impl Fn(&str) + 'static) -> ThreadJournal {
    install();
    HERE.set(Some(Rc::new(sink)));
    ThreadJournal(())
}

pub struct ThreadJournal(());

impl Drop for ThreadJournal {
    fn drop(&mut self) {
        HERE.set(None);
    }
}

/// Lignes ecrites par ce thread.
pub struct ThreadLines {
    lines: Rc<RefCell<Vec<String>>>,
    _journal: ThreadJournal,
}

impl ThreadLines {
    pub fn start() -> Self {
        let lines = Rc::new(RefCell::new(Vec::new()));
        let kept = lines.clone();
        ThreadLines {
            lines,
            _journal: on_this_thread(move |l| kept.borrow_mut().push(l.to_owned())),
        }
    }

    pub fn joined(&self) -> String {
        self.lines.borrow().join(" | ")
    }

    pub fn lines(&self) -> Vec<String> {
        self.lines.borrow().clone()
    }
}
