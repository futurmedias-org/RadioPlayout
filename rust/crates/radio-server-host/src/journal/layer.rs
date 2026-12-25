//! Mise en forme des lignes, celle de Serilog : console, fichier, JSON.

use std::fmt::{self, Write};

use chrono::{DateTime, Local};
use serde_json::{Map, Value};
use tracing::field::{Field, Visit};
use tracing::level_filters::LevelFilter;
use tracing::span::{Attributes, Id};
use tracing::{Event, Level, Metadata, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::Context;
use tracing_subscriber::registry::LookupSpan;

/// Une ligne prete a ecrire, dans ses deux formes.
pub struct Line {
    pub at: DateTime<Local>,
    pub console: String,
    pub file: String,
}

/// Noms de Serilog ; un nombre est accepte, comme `Enum.TryParse`.
pub fn parse_level(text: &str) -> Option<LevelFilter> {
    Some(match text.trim().to_lowercase().as_str() {
        "verbose" | "0" => LevelFilter::TRACE,
        "debug" | "1" => LevelFilter::DEBUG,
        "information" | "2" => LevelFilter::INFO,
        "warning" | "3" => LevelFilter::WARN,
        "error" | "4" | "fatal" | "5" => LevelFilter::ERROR,
        _ => return None,
    })
}

/// Niveau d'une ligne : nom entier et nom court.
type LevelNames = (&'static str, &'static str);

fn level_names(level: Level, fatal: bool) -> LevelNames {
    match level {
        Level::ERROR if fatal => ("Fatal", "FTL"),
        Level::ERROR => ("Error", "ERR"),
        Level::WARN => ("Warning", "WRN"),
        Level::INFO => ("Information", "INF"),
        Level::DEBUG => ("Debug", "DBG"),
        Level::TRACE => ("Verbose", "VRB"),
    }
}

/// Code de la station d'un contexte `station{station=CODE}` : « [CODE] » devant la ligne, propriete `Station` en JSON.
struct StationCode(String);

pub struct JournalLayer<W> {
    level: LevelFilter,
    json: bool,
    write: W,
}

impl<W: Fn(Line) + Send + Sync + 'static> JournalLayer<W> {
    pub fn new(level: LevelFilter, json: bool, write: W) -> Self {
        JournalLayer { level, json, write }
    }

    /// Les bibliotheques ne disent que leurs avertissements : une ligne par requete noierait le journal d'antenne.
    /// Comme en C#, ni les migrations appliquees ni les requetes lentes (que sqlx recopie entieres) n'y vont.
    fn wants(&self, metadata: &Metadata<'_>) -> bool {
        let limit = match metadata.target() {
            target if target.starts_with("sqlx") => self.level.min(LevelFilter::ERROR),
            "radio_server_data::sql::migrations" => self.level.min(LevelFilter::WARN),
            target if target.starts_with("radio_") => self.level,
            _ => self.level.min(LevelFilter::WARN),
        };
        *metadata.level() <= limit
    }
}

impl<S: Subscriber + for<'a> LookupSpan<'a>, W: Fn(Line) + Send + Sync + 'static> Layer<S> for JournalLayer<W> {
    fn enabled(&self, metadata: &Metadata<'_>, _: Context<'_, S>) -> bool {
        metadata.is_span() || self.wants(metadata)
    }

    fn max_level_hint(&self) -> Option<LevelFilter> {
        Some(self.level)
    }

    fn on_new_span(&self, attributes: &Attributes<'_>, id: &Id, context: Context<'_, S>) {
        let mut fields = Fields::default();
        attributes.record(&mut fields);
        if let (Some(code), Some(span)) = (fields.station, context.span(id)) {
            span.extensions_mut().insert(StationCode(code));
        }
    }

    fn on_event(&self, event: &Event<'_>, context: Context<'_, S>) {
        let mut fields = Fields::default();
        event.record(&mut fields);
        let mut spans = context.event_scope(event).into_iter().flatten();
        let station = spans.find_map(|span| span.extensions().get::<StationCode>().map(|code| code.0.clone()));
        let names = level_names(*event.metadata().level(), fields.fatal);
        let line = Line::new(
            self.json,
            names,
            event.metadata().target(),
            station.as_deref(),
            &fields.message,
            fields.exception.as_deref(),
        );
        (self.write)(line);
    }
}

#[derive(Default)]
struct Fields {
    message: String,
    exception: Option<String>,
    station: Option<String>,
    fatal: bool,
}

impl Visit for Fields {
    fn record_bool(&mut self, field: &Field, value: bool) {
        if field.name() == "fatal" {
            self.fatal = value;
        }
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.record_debug(field, &format_args!("{value}"));
    }

    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        match field.name() {
            "message" => self.message = format!("{value:?}"),
            "station" => self.station = Some(format!("{value:?}")),
            "exception" => self.exception = Some(format!("{value:?}")),
            // Les bibliotheques mettent le detail dans des champs.
            name if !name.starts_with("log.") => _ = write!(self.message, " {name}={value:?}"),
            _ => {}
        }
    }
}

impl Line {
    pub fn warning(json: bool, target: &str, message: String) -> Self {
        Self::new(json, level_names(Level::WARN, false), target, None, &message, None)
    }

    fn new(json: bool, level: LevelNames, target: &str, station: Option<&str>, message: &str, exception: Option<&str>) -> Self {
        let at = Local::now();
        let message = match station {
            Some(code) => format!("[{code}] {message}"),
            None => message.to_owned(),
        };
        let exception = exception.map(|text| format!("{text}\n")).unwrap_or_default();
        let console = match json {
            true => json_line(at, level.0, target, station, &message, &exception),
            false => format!("{} {} {message}\n{exception}", at.format("%H:%M:%S"), level.1),
        };
        let file = format!("{} [{}] {message}\n{exception}", at.format("%Y-%m-%d %H:%M:%S%.3f %:z"), level.1);
        Line { at, console, file }
    }
}

fn json_line(at: DateTime<Local>, level: &str, target: &str, station: Option<&str>, message: &str, exception: &str) -> String {
    let mut line = Map::new();
    let mut set = |name: &str, value: &str| _ = line.insert(name.to_owned(), Value::from(value));
    set("Timestamp", &at.format("%Y-%m-%dT%H:%M:%S%.6f0%:z").to_string());
    set("Level", level);
    set("MessageTemplate", message);
    set("RenderedMessage", message);
    if !exception.is_empty() {
        set("Exception", exception.trim_end());
    }
    let mut properties = Map::new();
    properties.insert("SourceContext".to_owned(), Value::from(target));
    if let Some(code) = station {
        properties.insert("Station".to_owned(), Value::from(code));
    }
    line.insert("Properties".to_owned(), Value::Object(properties));
    format!("{}\n", Value::Object(line))
}
