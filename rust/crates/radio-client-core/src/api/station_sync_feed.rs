//! Flux de synchronisation du poste (contrat 1.14, ADR-0048 du serveur). Porte de `StationSyncFeed.cs`.

use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use async_trait::async_trait;
use radio_automation::{Event, Subscription};
use radio_contracts::SyncVersionsDto;
use radio_contracts::json::In;
use serde_json::Value;
use tokio::sync::Notify;

use crate::error::{Error, Result};
use crate::files::lock;
use crate::runtime::{Task, spawn};

/// Message du WebSocket autre que l'état : incident, encoder, silence, health, stereotool, sync (contrat 1.14).
#[derive(Debug, Clone, PartialEq)]
pub struct LinkMessage {
    pub kind: String,
    /// JSON brut ; `null` si le message n'en porte pas.
    pub data: Value,
}

/// Ce dont le flux de synchronisation a besoin de la liaison de station : les messages du WebSocket, son état, et la lecture des versions par l'API (GET S/sync).
/// [`HttpStationLink`](super::http_station_link::HttpStationLink) l'implémente ; les tests le simulent.
#[async_trait]
pub trait SyncSource: Send + Sync {
    /// Levé sur le thread du socket.
    fn event_received(&self) -> &Event<LinkMessage>;
    fn web_socket_changed(&self) -> &Event<bool>;
    fn is_web_socket_connected(&self) -> bool;
    /// Versions complètes de la station (contrat 1.14) ; un serveur 1.13 répond 404.
    async fn get_sync(&self) -> Result<SyncVersionsDto>;
}

pub const DEFAULT_FALLBACK_INTERVAL: Duration = Duration::from_secs(30);

/// Le serveur tient une version par domaine (catégories, médiathèque, horloges…) ; le poste garde celles qu'il connaît et signale les domaines dont la version diffère
/// ([`changed`](Self::changed)), pour que les écrans concernés se rechargent.
///
/// - WebSocket ouvert : message « sync » (versions complètes à l'ouverture, puis domaines changés) ; la reconnexion après une coupure compare donc tout de suite ce qui a changé pendant la
///   coupure.
/// - WebSocket coupé : lecture de GET S/sync toutes les 30 s ; un serveur sans le point d'entrée (404) n'est plus interrogé jusqu'à la prochaine ouverture du socket.
/// - Première version connue d'un domaine : référence, sans rechargement (les écrans lisent leurs données à l'ouverture). Le flux lit les versions dès son démarrage pour que cette référence
///   précède les écrans.
///
/// Une version différente dans un sens ou dans l'autre (base restaurée) compte comme un changement. [`changed`](Self::changed) est levé hors de tout verrou, sur le thread du socket ou du
/// minuteur : les abonnés d'interface basculent sur leur fil. Lâcher la valeur arrête le flux.
pub struct StationSyncFeed {
    source: Arc<dyn SyncSource>,
    fallback_interval: Duration,
    known: Mutex<HashMap<String, i64>>,
    changed: Event<Vec<String>>,
    unsupported: AtomicBool,
    polls: AtomicI32,
    poll_wake: Arc<Notify>,
    work: Mutex<Option<Task<()>>>,
    received: Subscription,
    socket_changed: Subscription,
    me: Weak<StationSyncFeed>,
}

impl fmt::Debug for StationSyncFeed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("StationSyncFeed")
    }
}

impl StationSyncFeed {
    pub fn new(source: Arc<dyn SyncSource>) -> Arc<Self> {
        Self::with(source, DEFAULT_FALLBACK_INTERVAL)
    }

    /// `fallback_interval` : période de lecture de GET S/sync tant que le WebSocket est coupé.
    pub fn with(source: Arc<dyn SyncSource>, fallback_interval: Duration) -> Arc<Self> {
        Arc::new_cyclic(|me: &Weak<StationSyncFeed>| {
            let feed = me.clone();
            let received = source.event_received().subscribe(move |message| {
                if let Some(feed) = feed.upgrade() {
                    feed.on_message(message);
                }
            });
            let feed = me.clone();
            let socket_changed = source.web_socket_changed().subscribe(move |connected| {
                let Some(feed) = feed.upgrade() else { return };
                if *connected {
                    // Socket rouvert : le serveur envoie les versions complètes, qui rattrapent la coupure ; un serveur 1.13 peut avoir été mis à jour.
                    feed.unsupported.store(false, Ordering::SeqCst);
                } else {
                    feed.poll_wake.notify_one();
                }
            });
            StationSyncFeed {
                source,
                fallback_interval,
                known: Mutex::default(),
                changed: Event::new(),
                unsupported: AtomicBool::new(false),
                polls: AtomicI32::new(0),
                poll_wake: Arc::default(),
                work: Mutex::default(),
                received,
                socket_changed,
                me: me.clone(),
            }
        })
    }

    pub fn fallback_interval(&self) -> Duration {
        self.fallback_interval
    }

    /// Domaines dont la version vient de changer (au moins un).
    pub fn changed(&self) -> &Event<Vec<String>> {
        &self.changed
    }

    /// Le serveur ne connaît pas la synchronisation (contrat 1.13 : GET S/sync en 404) : plus de lecture jusqu'à la prochaine ouverture du socket.
    pub fn is_unsupported(&self) -> bool {
        self.unsupported.load(Ordering::SeqCst)
    }

    /// Lectures de GET S/sync faites (tests, diagnostic).
    pub fn polls(&self) -> i32 {
        self.polls.load(Ordering::SeqCst)
    }

    /// Versions connues (copie).
    pub fn known(&self) -> HashMap<String, i64> {
        lock(&self.known).clone()
    }

    /// Démarre la lecture de secours et lit tout de suite les versions de référence (sauf si le socket les a déjà données).
    pub fn start(&self) {
        let mut work = lock(&self.work);
        if work.is_some() {
            return;
        }
        let (me, source, interval, wake) = (self.me.clone(), self.source.clone(), self.fallback_interval, self.poll_wake.clone());
        let known = !lock(&self.known).is_empty();
        *work = Some(spawn(async move {
            // Référence au démarrage, sauf si le socket l'a déjà apportée.
            if !known && !source.is_web_socket_connected() {
                let Some(feed) = me.upgrade() else { return };
                feed.poll().await;
            }
            loop {
                if source.is_web_socket_connected() {
                    // Rien à lire : le socket pousse.
                    wake.notified().await;
                    continue;
                }
                tokio::time::sleep(interval).await;
                let Some(feed) = me.upgrade() else { return };
                if !source.is_web_socket_connected() {
                    feed.poll().await;
                }
            }
        }));
    }

    fn on_message(&self, message: &LinkMessage) {
        if message.kind != "sync" || !message.data.is_object() {
            return;
        }
        match serde_json::from_value::<In<SyncVersionsDto>>(message.data.clone()) {
            Ok(versions) => drop(self.apply(&versions.0)),
            Err(e) => tracing::warn!("Synchronisation : message illisible : {e}"),
        }
    }

    /// Compare les versions reçues à celles connues, les retient et signale les domaines changés. Rend ces domaines.
    pub fn apply(&self, versions: &SyncVersionsDto) -> Vec<String> {
        let mut changed = Vec::new();
        let mut known = lock(&self.known);
        for (domain, version) in &versions.versions {
            // Première version connue : référence seulement.
            if known.insert(domain.clone(), *version).is_some_and(|before| before != *version) {
                changed.push(domain.clone());
            }
        }
        drop(known);
        if !changed.is_empty() {
            self.changed.raise(&changed);
        }
        changed
    }

    /// Une lecture de GET S/sync ; faux si le serveur ne répond pas (ou ne connaît pas la synchronisation).
    pub async fn poll(&self) -> bool {
        if self.is_unsupported() {
            return false;
        }
        self.polls.fetch_add(1, Ordering::SeqCst);
        match self.source.get_sync().await {
            Ok(versions) => {
                self.apply(&versions);
                true
            }
            Err(Error::Api(e)) if e.status == 404 => {
                self.unsupported.store(true, Ordering::SeqCst);
                tracing::info!("Synchronisation : serveur sans GET S/sync (contrat 1.13) ; les écrans se relisent à la main");
                false
            }
            Err(e) => {
                tracing::debug!("Synchronisation : versions non lues : {e}");
                false
            }
        }
    }

    pub async fn close(&self) {
        self.detach();
        let work = lock(&self.work).take();
        if let Some(work) = work {
            work.cancel();
            let _cancelled = work.join().await;
        }
    }

    fn detach(&self) {
        self.source.event_received().unsubscribe(self.received);
        self.source.web_socket_changed().unsubscribe(self.socket_changed);
    }
}

impl Drop for StationSyncFeed {
    fn drop(&mut self) {
        self.detach();
        if let Some(work) = lock(&self.work).take() {
            work.cancel();
        }
    }
}
