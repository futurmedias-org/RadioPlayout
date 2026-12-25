use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use radio_automation::DateTimeSpans;
use radio_contracts::{DateTime, json};
use reqwest::Client;
use serde_json::Value;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::support::{http_client, http_message, lock};

/// Un releve de /status-json.xsl. [`has_source`](Self::has_source) regarde `stream_start`, pas la seule presence du montage : avec un fallback-mount en route,
/// Icecast 2.4 republie le montage sans source sous la forme `{"listeners":0,"listenurl":"…/radio"}` une seconde apres la perte (source_recheck_mounts, verifie sur un
/// vrai Icecast 2.4.4). `source` est absent sans montage, un objet pour un seul, un tableau au-dela ; le montage se lit dans le chemin de `listenurl`. Un montage cache
/// (hidden) n'y figure jamais : le montage de secours lui-meme n'est pas visible ici.
#[derive(Debug, Clone, PartialEq)]
pub struct IcecastStatusSample {
    reachable: bool,
    at_utc: DateTime,
    sources: BTreeSet<String>,
    error: Option<String>,
}

impl IcecastStatusSample {
    pub fn unreachable(at_utc: DateTime, error: Option<&str>) -> Self {
        IcecastStatusSample {
            reachable: false,
            at_utc,
            sources: BTreeSet::new(),
            error: error.map(str::to_owned),
        }
    }

    pub fn with(at_utc: DateTime, mounts: &[&str]) -> Self {
        IcecastStatusSample {
            reachable: true,
            at_utc,
            sources: mounts.iter().map(|&m| m.to_owned()).collect(),
            error: None,
        }
    }

    pub fn parse(json: &str, at_utc: DateTime) -> Self {
        match read_sources(json) {
            Ok(sources) => IcecastStatusSample {
                reachable: true,
                at_utc,
                sources,
                error: None,
            },
            Err(error) => Self::unreachable(at_utc, Some(&error)),
        }
    }

    /// Faux : Icecast n'a pas repondu (ou pas compris) ; on ne sait rien de la source, ce n'est pas une perte.
    pub fn reachable(&self) -> bool {
        self.reachable
    }

    pub fn at_utc(&self) -> DateTime {
        self.at_utc
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn sources(&self) -> &BTreeSet<String> {
        &self.sources
    }

    pub fn has_source(&self, mount: &str) -> bool {
        self.sources.contains(&format!("/{}", mount.trim_start_matches('/')))
    }
}

fn read_sources(text: &str) -> std::result::Result<BTreeSet<String>, String> {
    let page: Value = json::WEB.from_str(text).map_err(|error| format!("reponse illisible : {error}"))?;
    let member = |value: &Value, name: &str| match value {
        Value::Object(members) => Ok(members.get(name).cloned()),
        _ => Err("reponse illisible : objet attendu".to_owned()),
    };
    let stats = member(&page, "icestats")?.ok_or("reponse sans icestats")?;
    let sources = match member(&stats, "source")? {
        None => Vec::new(),
        Some(Value::Array(sources)) => sources,
        Some(single) => vec![single],
    };
    // Sans depart de flux : montage sans source, servi par son repli.
    let has_start = |s: &&Value| s.get("stream_start_iso8601").is_some() || s.get("stream_start").is_some();
    Ok(sources.iter().filter(has_start).filter_map(mount_of).collect())
}

fn mount_of(source: &Value) -> Option<String> {
    let url = source.get("listenurl")?.as_str()?;
    Some(reqwest::Url::parse(url).ok()?.path().to_owned())
}

/// Le dernier releve d'un Icecast. Le faux des tests decide de ce qu'il dit.
pub trait SourceMonitor: Send + Sync {
    /// N'attend jamais.
    fn latest(&self, host: &str, port: i32) -> IcecastStatusSample;
}

/// Sondage de /status-json.xsl (toutes les 500 ms par defaut), une boucle par Icecast quel que soit le nombre de stations : pas un appel par station dans le journal
/// d'acces. Un releve trop vieux (sondage bloque) vaut « injoignable ». Les boucles s'arretent avec le dernier proprietaire.
pub struct IcecastStatusMonitor {
    interval: Duration,
    http: Client,
    runtime: tokio::runtime::Handle,
    stop: CancellationToken,
    targets: Mutex<HashMap<(String, i32), Target>>,
}

struct Target {
    latest: Arc<Mutex<IcecastStatusSample>>,
    _polling: JoinHandle<()>,
}

const TOO_OLD: Duration = Duration::from_secs(5);

impl IcecastStatusMonitor {
    /// Dans un runtime tokio.
    pub fn new(interval: Duration) -> Self {
        IcecastStatusMonitor {
            interval,
            http: http_client().timeout(Duration::from_secs(2)).build().expect("client HTTP"),
            runtime: tokio::runtime::Handle::current(),
            stop: CancellationToken::new(),
            targets: Mutex::default(),
        }
    }

    fn poll(&self, host: &str, port: i32) -> Target {
        let latest = Arc::new(Mutex::new(IcecastStatusSample::unreachable(
            DateTime::default(),
            Some("pas encore lu"),
        )));
        let (http, interval, stop) = (self.http.clone(), self.interval, self.stop.clone());
        let (place, host) = (Arc::clone(&latest), host.to_owned());
        let polling = async move {
            let url = format!("http://{host}:{port}/status-json.xsl");
            let mut was_reachable = true;
            loop {
                let answer = async { http.get(&url).send().await?.error_for_status()?.text().await };
                let sample = match answer.await {
                    Ok(text) => IcecastStatusSample::parse(&text, DateTime::utc_now()),
                    Err(error) => IcecastStatusSample::unreachable(DateTime::utc_now(), Some(&http_message(&error))),
                };
                if sample.reachable != was_reachable {
                    was_reachable = sample.reachable;
                    if was_reachable {
                        tracing::info!("Icecast {host}:{port} de nouveau joignable");
                    } else {
                        tracing::warn!("Icecast {host}:{port} injoignable : {}", sample.error().unwrap_or_default());
                    }
                }
                *lock(&place) = sample;
                tokio::time::sleep(interval).await;
            }
        };
        Target {
            latest,
            _polling: self.runtime.spawn(async move {
                stop.run_until_cancelled(polling).await;
            }),
        }
    }
}

impl SourceMonitor for IcecastStatusMonitor {
    fn latest(&self, host: &str, port: i32) -> IcecastStatusSample {
        let latest = {
            let mut targets = lock(&self.targets);
            let target = targets.entry((host.to_owned(), port)).or_insert_with(|| self.poll(host, port));
            Arc::clone(&target.latest)
        };
        let sample = lock(&latest).clone();
        if DateTime::utc_now().since(sample.at_utc) > TOO_OLD.into() {
            let error = sample.error().unwrap_or("releve trop ancien");
            return IcecastStatusSample::unreachable(sample.at_utc, Some(error));
        }
        sample
    }
}

impl Drop for IcecastStatusMonitor {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}
