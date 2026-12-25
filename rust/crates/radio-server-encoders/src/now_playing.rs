//! Titre en cours : gabarit d'affichage, et export vers des fichiers et un webhook.

use std::error::Error;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use radio_contracts::{DateTime, ItemKind, NowPlayingDto, json, text};
use reqwest::header::{CONTENT_TYPE, HeaderValue};

use crate::support::{file_message, full_path, io_message, lock, lookup_message, with_path};

/// Reglages de l'export du titre en cours : gabarit d'affichage, types d'elements qui mettent a jour le titre (les jingles et pubs gardent le titre
/// precedent ou affichent le nom de la station), fichiers et webhook.
#[derive(Debug, Clone, PartialEq)]
pub struct NowPlayingOptions {
    pub title_format: String,
    pub default_display: Option<String>,
    pub kinds: Vec<ItemKind>,
    pub text_file: Option<String>,
    pub json_file: Option<String>,
    pub xml_file: Option<String>,
    pub webhook_url: Option<String>,
    /// Un element hors des types autorises remet le titre par defaut (vrai) ou laisse le precedent (faux).
    pub reset_on_other_kinds: bool,
}

impl Default for NowPlayingOptions {
    fn default() -> Self {
        NowPlayingOptions {
            title_format: "{artist} - {title}".to_owned(),
            default_display: None,
            kinds: vec![ItemKind::Music],
            text_file: None,
            json_file: None,
            xml_file: None,
            webhook_url: None,
            reset_on_other_kinds: false,
        }
    }
}

pub mod now_playing_formatter {
    use super::*;

    /// Gabarit : {artist} {title} {station} {kind} {duration} {started} ; l'artiste vide supprime « - » orphelin. Les reperes se remplacent l'un
    /// apres l'autre : un « {title} » ecrit dans le nom de l'artiste est donc remplace lui aussi, comme dans la version C#.
    pub fn format(
        template: &str,
        station: &str,
        kind: ItemKind,
        artist: &str,
        title: &str,
        duration_ms: i32,
        started_utc: DateTime,
    ) -> String {
        // « 3:05 », « 1:01:05 » a partir d'une heure (le C# perdait les heures).
        let seconds = duration_ms.unsigned_abs() / 1000;
        let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
        let duration = if hours > 0 {
            format!("{hours}:{minutes:02}:{seconds:02}")
        } else {
            format!("{minutes}:{seconds:02}")
        };
        let started = started_utc.naive().format("%H:%M:%S").to_string();
        let mut s = template.to_owned();
        for (marker, value) in [
            ("{artist}", artist),
            ("{title}", title),
            ("{station}", station),
            ("{kind}", &kind.to_string()),
            ("{duration}", &duration),
            ("{started}", &started),
        ] {
            s = replace_ignore_case(&s, marker, value);
        }
        let mut s = s.trim();
        if text::is_blank(Some(artist)) {
            s = s.trim_start_matches(['-', ' ', '–']).trim();
        }
        if text::is_blank(Some(title)) {
            s = s.trim_end_matches(['-', ' ', '–']).trim();
        }
        s.to_owned()
    }

    /// Titre a afficher au depart d'un element : selon son type, le gabarit, le titre par defaut, ou `None` (type non autorise, le titre precedent
    /// reste). La meme regle pour les encodeurs du serveur et pour le flux de secours. Une commande ne change jamais le titre : elle s'execute
    /// pendant l'element a l'antenne, sans le remplacer.
    pub fn display(
        options: &NowPlayingOptions,
        station: &str,
        kind: ItemKind,
        artist: &str,
        title: &str,
        duration_ms: i32,
        started_utc: DateTime,
    ) -> Option<String> {
        if kind == ItemKind::Command {
            return None;
        }
        let default = || options.default_display.clone().unwrap_or_else(|| station.to_owned());
        let display = if options.kinds.contains(&kind) {
            format(&options.title_format, station, kind, artist, title, duration_ms, started_utc)
        } else if options.reset_on_other_kinds {
            default()
        } else {
            return None;
        };
        Some(if text::is_blank(Some(&display)) { default() } else { display })
    }

    /// Reperes ASCII, casse indifferente.
    fn replace_ignore_case(text: &str, marker: &str, value: &str) -> String {
        let folded = text.to_ascii_lowercase();
        let mut out = String::with_capacity(text.len());
        let mut from = 0;
        while let Some(at) = folded[from..].find(marker) {
            out.push_str(&text[from..from + at]);
            out.push_str(value);
            from += at + marker.len();
        }
        out.push_str(&text[from..]);
        out
    }
}

/// Ecrit le titre en cours dans des fichiers (ecriture atomique : fichier temporaire puis renommage) et/ou vers un webhook JSON.
pub struct NowPlayingExporter {
    options: NowPlayingOptions,
    /// Exports demandes.
    requested: AtomicU64,
    /// Tenu le temps d'ecrire les fichiers : le dernier export ecrit.
    written: Arc<Mutex<u64>>,
}

impl NowPlayingExporter {
    pub fn new(options: NowPlayingOptions) -> Self {
        NowPlayingExporter {
            options,
            requested: AtomicU64::new(0),
            written: Arc::default(),
        }
    }

    /// Ne rend jamais d'erreur : tout finit au journal. L'ordre des exports est celui des appels, pas celui ou leurs futures avancent : deux
    /// titres rapproches s'ecrivaient en meme temps dans la version C#, et l'ancien pouvait rester dans les fichiers jusqu'au titre suivant.
    pub fn export(&self, np: &NowPlayingDto) -> impl Future<Output = ()> + Send + use<> {
        let order = self.requested.fetch_add(1, Ordering::AcqRel) + 1;
        let (options, playing, last) = (self.options.clone(), np.clone(), Arc::clone(&self.written));
        async move {
            let webhook = options.webhook_url.clone().map(|url| (url, json::FILE.to_string(&playing)));
            // Fichiers sur un thread a part : le partage qui les porte peut etre lent.
            let written = tokio::task::spawn_blocking(move || {
                let mut last = lock(&last);
                if order < *last {
                    return Ok(()); // un titre plus recent est deja ecrit
                }
                *last = order;
                write_files(&options, &playing)
            });
            if let Ok(Err(error)) = written.await {
                tracing::warn!("Export now-playing : {}", io_message(&error));
            }
            if let Some((url, body)) = webhook {
                post(&url, body.unwrap_or_default()).await;
            }
        }
    }
}

fn write_files(options: &NowPlayingOptions, np: &NowPlayingDto) -> io::Result<()> {
    if let Some(path) = &options.text_file {
        write_atomic(Path::new(path), &np.display)?;
    }
    if let Some(path) = &options.json_file {
        write_atomic(Path::new(path), &json::FILE.to_string(np).map_err(io::Error::other)?)?;
    }
    if let Some(path) = &options.xml_file {
        write_atomic(Path::new(path), &xml(np)?)?;
    }
    Ok(())
}

fn write_atomic(path: &Path, content: &str) -> io::Result<()> {
    if let Some(dir) = full_path(path).parent() {
        with_path(dir, std::fs::create_dir_all(dir))?;
    }
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = Path::new(&temporary);
    with_path(temporary, std::fs::write(temporary, content))?;
    std::fs::rename(temporary, path).map_err(|e| {
        // Un dossier a la place du fichier : le renommage donne le texte du systeme, l'ouverture parlerait d'un refus.
        if e.kind() == io::ErrorKind::IsADirectory {
            io::Error::other(format!("{} : '{}'", io_message(&e), path.display()))
        } else {
            io::Error::new(e.kind(), file_message(path, &e))
        }
    })
}

/// Meme texte que `XElement.ToString()` : deux espaces d'indentation, un element vide garde ses deux balises.
fn xml(np: &NowPlayingDto) -> io::Result<String> {
    let started = np.started_at_utc.naive().format("%Y-%m-%d %H:%M:%SZ").to_string();
    let mut out = format!(
        "<nowplaying station=\"{}\" startedUtc=\"{started}\">\n",
        xml_escape(&np.station_code, true)?
    );
    for (name, value) in [
        ("kind", np.kind.to_string()),
        ("artist", np.artist.clone()),
        ("title", np.title.clone()),
        ("durationMs", np.duration_ms.to_string()),
        ("display", np.display.clone()),
    ] {
        out.push_str(&format!("  <{name}>{}</{name}>\n", xml_escape(&value, false)?));
    }
    out.push_str("</nowplaying>");
    Ok(out)
}

fn xml_escape(text: &str, attribute: bool) -> io::Result<String> {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if attribute => out.push_str("&quot;"),
            '\t' | '\n' if !attribute => out.push(c),
            // Fins de ligne d'un texte : « \r\n » et « \r » deviennent « \n ».
            '\r' if !attribute => {
                chars.next_if_eq(&'\n');
                out.push('\n');
            }
            '\t' | '\n' | '\r' => out.push_str(&format!("&#x{:X};", u32::from(c))),
            '\0'..='\u{1f}' | '\u{fffe}' | '\u{ffff}' => {
                return Err(io::Error::other(format!(
                    "'{}', hexadecimal value 0x{:02X}, is an invalid character.",
                    if c == '\0' { '.' } else { c },
                    u32::from(c)
                )));
            }
            c => out.push(c),
        }
    }
    Ok(out)
}

/// Client partage par toutes les stations : 5 s par requete, HTTP/1.1.
fn http() -> Option<&'static reqwest::Client> {
    static CLIENT: OnceLock<Option<reqwest::Client>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .timeout(Duration::from_secs(5))
                .http1_title_case_headers()
                // Cargo reunit les options de reqwest de toutes les crates : sans ceci, l'en-tete Accept-Encoding du poste s'ajoute ici.
                .no_gzip()
                .no_brotli()
                .no_deflate()
                .build()
                .ok()
        })
        .as_ref()
}

async fn post(url: &str, body: String) {
    let Some(client) = http() else {
        tracing::warn!("Webhook now-playing {url} : client HTTP indisponible");
        return;
    };
    let request = client
        .post(url)
        .header(CONTENT_TYPE, HeaderValue::from_static("application/json; charset=utf-8"))
        .body(body);
    match request.send().await {
        Ok(response) if response.status().is_success() => {}
        Ok(response) => tracing::warn!("Webhook now-playing {url} : HTTP {}", response.status().as_u16()),
        // Texte de .NET, qui y voit une annulation : la version C# la laissait passer sans un mot, un webhook muet ne se voyait donc jamais.
        Err(error) if error.is_timeout() => tracing::warn!(
            "Webhook now-playing {url} : The request was canceled due to the configured HttpClient.Timeout of 5 seconds elapsing."
        ),
        Err(error) => tracing::warn!("Webhook now-playing {url} : {}", http_message(&error)),
    }
}

/// Message de `HttpClient` quand il se deduit : la cause du systeme et l'adresse.
fn http_message(error: &reqwest::Error) -> String {
    if error.is_builder() {
        return "An invalid request URI was provided. Either the request URI must be an absolute URI or BaseAddress must be set."
            .to_owned();
    }
    let mut cause: Option<&(dyn Error + 'static)> = Some(error);
    while let Some(current) = cause {
        if let Some(io) = current.downcast_ref::<io::Error>() {
            let message = io_message(io);
            let message = lookup_message(&message).unwrap_or(&message);
            let address = error.url().map(|u| {
                format!(
                    " ({}:{})",
                    u.host_str().unwrap_or_default(),
                    u.port_or_known_default().unwrap_or_default()
                )
            });
            return format!("{message}{}", address.filter(|_| error.is_connect()).unwrap_or_default());
        }
        cause = current.source();
    }
    error.to_string()
}
