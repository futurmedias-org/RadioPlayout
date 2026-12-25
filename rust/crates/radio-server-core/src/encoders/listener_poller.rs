//! Porte de `Encoders/ListenerPoller.cs`.

use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use radio_contracts::text::{is_blank, parse_int, upper};
use radio_contracts::{DateTime, EncoderProfileDto, StreamServerKind, json};
use radio_server_encoders::BoxFuture;
use reqwest::Client;
use serde_json::Value;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::Instrument;

use crate::error::Result;
use crate::support::{http_client, lock};

/// Profils de la station, relus a chaque releve.
pub type ProfileList = Arc<dyn Fn() -> BoxFuture<'static, Result<Vec<EncoderProfileDto>>> + Send + Sync>;
/// Connexions comptees par le serveur de flux mais qui ne sont pas des auditeurs (relais du flux de secours, ADR-0051), retirees du total.
pub type InternalListeners = Arc<dyn Fn() -> BoxFuture<'static, Result<i32>> + Send + Sync>;

/// Sonde les serveurs de flux de la station (Icecast 2 : status-json.xsl ; SHOUTcast : stats?json=1 puis 7.html) toutes les 15 s et tient le nombre
/// d'auditeurs connectes, releve au debut et a la fin de chaque element dans l'as-run (ADR-0031). `None` = inconnu (aucun encodeur actif, serveur
/// injoignable) : jamais un zero invente. Un profil qui n'alimente qu'un mount d'entree (FLAC vers Stereo Tool, ADR-0040) est compte sur son mount public
/// (`metadata_mount`), pas sur l'entree dont le seul auditeur est Stereo Tool.
pub struct ListenerPoller {
    profiles: ProfileList,
    interval: Duration,
    internal_listeners: Option<InternalListeners>,
    stop: CancellationToken,
    sample: Arc<Mutex<Sample>>,
    running: Mutex<Option<JoinHandle<()>>>,
}

#[derive(Clone, Copy)]
struct Sample {
    listeners: Option<i32>,
    at_utc: DateTime,
}

impl ListenerPoller {
    pub const DEFAULT_INTERVAL: Duration = Duration::from_secs(15);

    pub fn new(profiles: ProfileList, interval: Duration, internal_listeners: Option<InternalListeners>) -> Self {
        ListenerPoller {
            profiles,
            interval,
            internal_listeners,
            stop: CancellationToken::new(),
            sample: Arc::new(Mutex::new(Sample {
                listeners: None,
                at_utc: DateTime::default(),
            })),
            running: Mutex::new(None),
        }
    }

    /// Auditeurs connectes, tous encodeurs actifs confondus ; `None` si aucun releve n'a abouti.
    pub fn current(&self) -> Option<i32> {
        lock(&self.sample).listeners
    }

    pub fn sampled_at_utc(&self) -> DateTime {
        lock(&self.sample).at_utc
    }

    /// Dans un runtime tokio ; un second appel ne fait rien.
    pub fn start(&self) {
        let mut running = lock(&self.running);
        if running.is_some() {
            return;
        }
        let (profiles, internal) = (self.profiles.clone(), self.internal_listeners.clone());
        let (sample, interval, stop) = (self.sample.clone(), self.interval, self.stop.clone());
        *running = Some(tokio::spawn(
            async move {
                let polling = async {
                    loop {
                        match count_all(&profiles, internal.as_ref()).await {
                            Ok(listeners) => {
                                *lock(&sample) = Sample {
                                    listeners,
                                    at_utc: DateTime::utc_now(),
                                }
                            }
                            Err(error) => tracing::debug!("Auditeurs : releve impossible ({error})"),
                        }
                        tokio::time::sleep(interval).await;
                    }
                };
                stop.run_until_cancelled(polling).await;
            }
            .in_current_span(),
        ));
    }

    pub async fn dispose(&self) {
        self.stop.cancel();
        let running = lock(&self.running).take();
        if let Some(running) = running {
            // Une panique du releve ne concerne plus personne a l'arret.
            _ = running.await;
        }
    }
}

impl Drop for ListenerPoller {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

async fn count_all(profiles: &ProfileList, internal: Option<&InternalListeners>) -> Result<Option<i32>> {
    let mut total: Option<i32> = None;
    for p in profiles().await?.iter().filter(|p| p.is_enabled) {
        if let Some(n) = count_listeners(p).await {
            total = Some(total.unwrap_or(0).saturating_add(n));
        }
    }
    Ok(match (total, internal) {
        (Some(counted), Some(internal)) => Some(counted.saturating_sub(internal().await?).max(0)),
        _ => total,
    })
}

static HTTP: LazyLock<Client> = LazyLock::new(|| http_client().timeout(Duration::from_secs(4)).build().expect("client HTTP"));

/// Auditeurs d'un profil ; `None` si le serveur ne repond pas ou ne connait pas le point de montage.
pub async fn count_listeners(p: &EncoderProfileDto) -> Option<i32> {
    let page = async |path: &str| -> Option<String> {
        let url = format!("http://{}:{}/{path}", p.host, p.port);
        let answer = HTTP.get(url).send().await.and_then(reqwest::Response::error_for_status).ok()?;
        answer.text().await.ok()
    };
    if p.server_kind == StreamServerKind::Icecast2 {
        return parse_icecast(&page("status-json.xsl").await?, public_mount(p));
    }
    // SHOUTcast v1 : pas de JSON.
    if let Some(listeners) = page("stats?json=1").await.and_then(|json| parse_shoutcast(&json)) {
        return Some(listeners);
    }
    parse_shoutcast_v1(&page("7.html").await?)
}

/// Mount dont on compte les auditeurs : le mount public des titres s'il est renseigne, sinon le mount alimente.
pub fn public_mount(p: &EncoderProfileDto) -> &str {
    p.metadata_mount.as_deref().filter(|m| !is_blank(Some(m))).unwrap_or(&p.mount)
}

fn listeners(source: &Value, key: &str) -> Option<i32> {
    source.get(key)?.as_i64()?.try_into().ok()
}

/// status-json.xsl : icestats.source est un objet ou un tableau ; on prend la source dont listenurl se termine par le point de montage.
pub fn parse_icecast(json: &str, mount: &str) -> Option<i32> {
    let page: Value = json::WEB.from_str(json).ok()?;
    let source = page.get("icestats")?.get("source")?;
    let sources = match source {
        Value::Array(sources) => sources.as_slice(),
        single => std::slice::from_ref(single),
    };
    let wanted = upper(&format!("/{}", mount.trim_start_matches('/')));
    let ends_there = |s: &&Value| listen_url(s).is_some_and(|url| url.ends_with(&wanted));
    // « /live » finit aussi « /jazz/live » : le montage exact passe devant.
    let exact = |s: &&Value| listen_url(s).is_some_and(|url| path_of(&url) == wanted);
    match (sources.iter().find(exact).or_else(|| sources.iter().find(ends_there)), sources) {
        (Some(source), _) | (None, [source]) => listeners(source, "listeners"),
        _ => None,
    }
}

/// En majuscules, sans la barre oblique finale.
fn listen_url(source: &Value) -> Option<String> {
    let url = upper(source.get("listenurl")?.as_str()?);
    Some(url.strip_suffix('/').map(str::to_owned).unwrap_or(url))
}

/// Ce qui suit l'hote.
fn path_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.find('/').map_or("", |at| &rest[at..])
}

/// SHOUTcast v2 stats?json=1 : currentlisteners a la racine, ou somme des streams.
pub fn parse_shoutcast(json: &str) -> Option<i32> {
    let page: Value = json::WEB.from_str(json).ok()?;
    if let Some(all) = listeners(&page, "currentlisteners") {
        return Some(all);
    }
    let streams = page.get("streams")?.as_array()?;
    let counts: Vec<i32> = streams.iter().filter_map(|s| listeners(s, "currentlisteners")).collect();
    (!counts.is_empty()).then(|| counts.into_iter().fold(0, i32::saturating_add))
}

/// SHOUTcast v1 7.html : « currentlisteners,streamstatus,peaklisteners,maxlisteners,uniquelisteners,bitrate,songtitle » dans le body.
pub fn parse_shoutcast_v1(html: &str) -> Option<i32> {
    let lower = html.to_ascii_lowercase();
    let start = lower.find("<body>").map_or(0, |at| at + "<body>".len());
    let end = lower[start..].find("</body>").map_or(html.len(), |at| start + at);
    parse_int(html[start..end].trim().split(',').next()?)
}
