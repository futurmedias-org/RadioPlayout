//! Flux de synchronisation du poste (contrat 1.14) : les versions reçues par le WebSocket sont comparées à celles connues (la première sert de référence), les domaines changés sont signalés ;
//! WebSocket coupé : lecture périodique de GET S/sync ; serveur 1.13 (404) : plus de lecture.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use radio_automation::Event;
use radio_client_core::api::station_sync_feed::{LinkMessage, StationSyncFeed, SyncSource};
use radio_client_core::{ApiError, Result};
use radio_contracts::json;
use radio_contracts::{SyncVersionsDto, sync_domains};
use serde_json::{Value, json};

use super::until;

#[derive(Default)]
struct FakeSource {
    event_received: Event<LinkMessage>,
    web_socket_changed: Event<bool>,
    connected: AtomicBool,
    server: Mutex<HashMap<String, i64>>,
    gets: AtomicUsize,
    not_found: AtomicBool,
}

#[async_trait]
impl SyncSource for FakeSource {
    fn event_received(&self) -> &Event<LinkMessage> {
        &self.event_received
    }

    fn web_socket_changed(&self) -> &Event<bool> {
        &self.web_socket_changed
    }

    fn is_web_socket_connected(&self) -> bool {
        self.connected.load(Ordering::SeqCst)
    }

    async fn get_sync(&self) -> Result<SyncVersionsDto> {
        self.gets.fetch_add(1, Ordering::SeqCst);
        if self.not_found.load(Ordering::SeqCst) {
            return Err(ApiError::new(404, None, "404").into());
        }
        Ok(self.versions(true, &[]))
    }
}

impl FakeSource {
    fn new() -> Arc<Self> {
        let source = FakeSource::default();
        *source.server.lock().unwrap() = sync_domains::ALL.iter().map(|d| ((*d).to_owned(), 0)).collect();
        Arc::new(source)
    }

    fn versions(&self, full: bool, domains: &[&str]) -> SyncVersionsDto {
        let server = self.server.lock().unwrap();
        let versions = server
            .iter()
            .filter(|(d, _)| full || domains.contains(&d.as_str()))
            .map(|(d, v)| (d.clone(), *v))
            .collect();
        SyncVersionsDto {
            station_id: 1,
            station_code: "DEMO".to_owned(),
            versions,
            full,
            ..SyncVersionsDto::default()
        }
    }

    fn bump(&self, domain: &str) {
        *self.server.lock().unwrap().get_mut(domain).unwrap() += 1;
    }

    fn raw(&self, kind: &str, data: Value) {
        self.event_received.raise(&LinkMessage {
            kind: kind.to_owned(),
            data,
        });
    }

    fn push(&self, full: bool, domains: &[&str]) {
        self.raw(
            "sync",
            serde_json::from_str(&json::WEB.to_string(&self.versions(full, domains)).unwrap()).unwrap(),
        );
    }

    fn set_connected(&self, connected: bool) {
        self.connected.store(connected, Ordering::SeqCst);
        self.web_socket_changed.raise(&connected);
        if connected {
            self.push(true, &[]); // le serveur envoie les versions complètes à l'ouverture
        }
    }

    fn gets(&self) -> usize {
        self.gets.load(Ordering::SeqCst)
    }
}

type Changes = Arc<Mutex<Vec<Vec<String>>>>;

fn feed(source: &Arc<FakeSource>, interval: Duration) -> (Arc<StationSyncFeed>, Changes) {
    let feed = StationSyncFeed::with(source.clone(), interval);
    let changes = Changes::default();
    let seen = changes.clone();
    feed.changed().subscribe(move |domains| {
        let mut domains = domains.clone();
        domains.sort();
        seen.lock().unwrap().push(domains);
    });
    (feed, changes)
}

const SHORT: Duration = Duration::from_millis(60);

#[tokio::test]
async fn the_first_versions_are_a_reference_then_only_the_domains_that_differ_are_signalled() {
    let source = FakeSource::new();
    let (feed, changes) = feed(&source, SHORT);
    source.set_connected(true);
    assert!(
        changes.lock().unwrap().is_empty(),
        "les premières versions connues servent de référence"
    );
    assert_eq!(feed.known().len(), sync_domains::ALL.len());

    source.bump(sync_domains::CATEGORIES);
    source.push(false, &[sync_domains::CATEGORIES]);
    assert_eq!(*changes.lock().unwrap(), [[sync_domains::CATEGORIES]]);
    source.push(false, &[sync_domains::CATEGORIES]);
    source.push(true, &[]);
    assert_eq!(changes.lock().unwrap().len(), 1, "une version déjà connue ne recharge rien");

    // Base restaurée : une version qui recule compte aussi.
    source.server.lock().unwrap().insert(sync_domains::CATEGORIES.to_owned(), 0);
    source.push(true, &[]);
    assert_eq!(*changes.lock().unwrap(), [[sync_domains::CATEGORIES], [sync_domains::CATEGORIES]]);
}

#[tokio::test(flavor = "multi_thread")]
async fn with_the_websocket_down_the_feed_reads_get_sync_periodically_and_stops_once_it_is_back() {
    let source = FakeSource::new();
    let (feed, changes) = feed(&source, SHORT);
    feed.start();
    until(|| !feed.known().is_empty()).await;
    {
        let mut server = source.server.lock().unwrap();
        for domain in [sync_domains::GRID, sync_domains::LOG] {
            *server.get_mut(domain).unwrap() += 1;
        }
    }
    until(|| !changes.lock().unwrap().is_empty()).await;
    assert_eq!(changes.lock().unwrap()[0], [sync_domains::GRID, sync_domains::LOG]);
    assert!(source.gets() > 1);

    source.set_connected(true);
    tokio::time::sleep(Duration::from_millis(200)).await;
    let while_connected = source.gets();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(source.gets(), while_connected, "le socket pousse : plus de lecture");
    assert_eq!(
        changes.lock().unwrap().len(),
        1,
        "les versions complètes de l'ouverture sont déjà connues"
    );
    feed.close().await;
}

#[tokio::test]
async fn on_reconnection_the_full_versions_reload_what_changed_during_the_cut() {
    let source = FakeSource::new();
    let (feed, changes) = feed(&source, Duration::from_secs(3600)); // pas de lecture de secours pendant la coupure
    feed.start();
    source.set_connected(true);
    assert!(changes.lock().unwrap().is_empty());
    source.set_connected(false);
    source.bump(sync_domains::CATEGORIES);
    source.bump(sync_domains::CAMPAIGNS);
    source.bump(sync_domains::CAMPAIGNS);
    assert!(changes.lock().unwrap().is_empty(), "rien n'arrive pendant la coupure");
    source.set_connected(true);
    assert_eq!(*changes.lock().unwrap(), [[sync_domains::CAMPAIGNS, sync_domains::CATEGORIES]]);
    feed.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_1_13_server_without_get_sync_is_not_read_again_until_the_socket_reopens() {
    let source = FakeSource::new();
    source.not_found.store(true, Ordering::SeqCst);
    let (feed, changes) = feed(&source, SHORT);
    feed.start();
    until(|| feed.is_unsupported()).await;
    let gets = source.gets();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(source.gets(), gets, "un serveur 1.13 n'est plus interrogé");
    assert!(!feed.poll().await);
    source.not_found.store(false, Ordering::SeqCst);
    source.set_connected(true);
    assert!(!feed.is_unsupported(), "le serveur a peut-être été mis à jour");
    assert!(changes.lock().unwrap().is_empty());
    feed.close().await;
}

#[tokio::test]
async fn an_unreadable_message_or_another_event_type_changes_nothing() {
    let source = FakeSource::new();
    let (feed, changes) = feed(&source, SHORT);
    source.set_connected(true);
    source.raw("sync", json!({"versions": 3}));
    source.raw("incident", json!({"versions": {"categories": 9}}));
    source.raw("sync", json!([1, 2]));
    assert!(changes.lock().unwrap().is_empty());
    assert_eq!(feed.known()[sync_domains::CATEGORIES], 0);
}
