//! Porte de `WsHub.cs`.

use std::collections::VecDeque;
use std::fmt::Write;
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message, Utf8Bytes, WebSocket, close_code};
use futures_util::stream::SplitSink;
use futures_util::{SinkExt, StreamExt};
use radio_audio::mixing::{LevelMeter, LevelSnapshot};
use radio_automation::Subscription;
use radio_contracts::{AccessChangedDto, DateTime, LevelsDto, StationStateDto, api_error_codes, json};
use radio_server_data::RadioDb;
use radio_server_encoders::BoxFuture;
use serde::Serialize;
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio::time::{Instant, timeout};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::error::Result;
use crate::hosting::StationRuntime;
use crate::support::Lock;
use crate::sync_broadcaster::SyncBroadcaster;

/// Messages gardes pour un client lent : au-dela, le plus ancien est perdu, jamais le dernier.
const QUEUE: usize = 32;
const LEVELS_PERIOD: Duration = Duration::from_millis(100);
/// L'etat est redit a ce rythme meme si rien ne change.
const HEARTBEAT_SECONDS: i64 = 10;
const CLOSE_WAIT: Duration = Duration::from_secs(2);
const KEEP_ALIVE: Duration = Duration::from_secs(20);

/// Diffusion de l'etat d'antenne aux clients connectes en WebSocket : l'etat complet quand il change (4 Hz au plus), un battement toutes les 10 s sinon, et des
/// evenements ponctuels (incident, encodeurs, silence, sante, versions de synchronisation). Chaque client a sa file bornee ; les niveaux (10 Hz) ont leur propre
/// case, la derniere valeur seulement : ils ne poussent jamais un incident ou un etat hors de la file. Chaque message est encode une fois pour tous.
pub struct WsHub {
    shared: Arc<Shared>,
    sync: Option<SyncBroadcaster>,
    subscriptions: (Subscription, Subscription),
    loops: Lock<Vec<JoinHandle<()>>>,
    serving: TaskTracker,
}

struct Shared {
    runtime: Arc<StationRuntime>,
    period: Duration,
    clients: Lock<Vec<Arc<Client>>>,
    /// L'etat a change : il part a la prochaine passe, meme si sa signature est la meme.
    force_state: AtomicBool,
    station_stopped: AtomicBool,
    stop: CancellationToken,
}

#[derive(Default)]
struct Client {
    queue: Lock<VecDeque<Utf8Bytes>>,
    levels: Lock<Option<Utf8Bytes>>,
    wake: Notify,
}

impl Client {
    fn post(&self, message: Utf8Bytes) {
        {
            let mut queue = self.queue.lock();
            if queue.len() == QUEUE {
                queue.pop_front();
            }
            queue.push_back(message);
        }
        self.wake.notify_one();
    }

    fn post_levels(&self, message: Utf8Bytes) {
        *self.levels.lock() = Some(message);
        self.wake.notify_one();
    }

    /// Evenements et etats d'abord, puis les niveaux.
    fn next(&self) -> Option<Utf8Bytes> {
        let queued = self.queue.lock().pop_front();
        queued.or_else(|| self.levels.lock().take())
    }
}

/// Ce qu'il faut savoir des droits d'un compte connecte : il peut encore voir l'antenne (ou il la tient), empreinte de ses droits, message a envoyer.
pub struct WsAccessState {
    pub can_watch: bool,
    pub fingerprint: String,
    pub changed: AccessChangedDto,
}

/// Revue des droits d'un WebSocket ouvert (ADR-0059).
pub struct WsAccessWatch {
    pub read: Box<dyn Fn() -> BoxFuture<'static, Result<WsAccessState>> + Send + Sync>,
    pub period: Duration,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Silence {
    started: bool,
    since_utc: DateTime,
    #[serde(skip_serializing_if = "Option::is_none")]
    duration_ms: Option<i32>,
}

/// Pourquoi une connexion se termine.
enum End {
    /// Le client est parti, ou l'envoi a echoue.
    Client,
    Denied,
    Stopped,
}

impl WsHub {
    /// `db` : base de la station, pour les versions de synchronisation ; `None` : pas de message « sync ».
    pub fn new(runtime: Arc<StationRuntime>, period: Duration, db: Option<&RadioDb>) -> Self {
        let shared = Arc::new(Shared {
            runtime: Arc::clone(&runtime),
            period,
            clients: Lock::default(),
            force_state: AtomicBool::new(true),
            station_stopped: AtomicBool::new(false),
            stop: CancellationToken::new(),
        });
        // Les abonnes ne tiennent jamais le hub : un hub remplace se libere, ses abonnes ne font plus rien.
        let hub = Arc::downgrade(&shared);
        let sync = db.map(|db| {
            let hub = hub.clone();
            let publish = Arc::new(move |versions| publish(&hub, "sync", &versions));
            SyncBroadcaster::new(db, runtime.station_id(), runtime.station_code(), publish)
        });
        let to = hub.clone();
        let incident = runtime
            .service
            .incident_raised()
            .subscribe(move |incident| publish(&to, "incident", incident));
        let to = hub.clone();
        let state = runtime.service.state_changed().subscribe(move |_| {
            if let Some(hub) = to.upgrade() {
                hub.force_state.store(true, Ordering::Relaxed);
            }
        });
        if let Some(encoders) = &runtime.encoders {
            let to = hub.clone();
            encoders.manager().on_status_changed(move |status| publish(&to, "encoder", status));
        }
        if let Some(silence) = &runtime.silence {
            let utc = |at: std::time::SystemTime| DateTime::from(chrono::DateTime::<chrono::Utc>::from(at));
            let to = hub.clone();
            silence.on_silence_started(move |since| {
                let message = Silence {
                    started: true,
                    since_utc: utc(since),
                    duration_ms: None,
                };
                publish(&to, "silence", &message);
            });
            let to = hub.clone();
            silence.on_silence_ended(move |since, duration| {
                let message = Silence {
                    started: false,
                    since_utc: utc(since),
                    duration_ms: Some(duration.total_milliseconds() as i32),
                };
                publish(&to, "silence", &message);
            });
        }
        if let Some(health) = &runtime.health {
            let to = hub.clone();
            health.status_changed().subscribe(move |report| publish(&to, "health", report));
        }
        if let Some(stereo_tool) = &runtime.stereo_tool {
            stereo_tool.on_status_changed(move |status| publish(&hub, "stereotool", status));
        }
        Self {
            shared,
            sync,
            subscriptions: (incident, state),
            loops: Lock::default(),
            serving: TaskTracker::new(),
        }
    }

    pub fn client_count(&self) -> usize {
        self.shared.clients.lock().len()
    }

    pub fn runtime(&self) -> &Arc<StationRuntime> {
        &self.shared.runtime
    }

    pub fn sync(&self) -> Option<&SyncBroadcaster> {
        self.sync.as_ref()
    }

    pub fn publish<T: Serialize + ?Sized>(&self, kind: &str, data: &T) {
        self.shared.publish(kind, data);
    }

    pub fn start(&self) {
        {
            let mut loops = self.loops.lock();
            if loops.is_empty() {
                loops.push(tokio::spawn(states(Arc::clone(&self.shared))));
                loops.push(tokio::spawn(levels(Arc::clone(&self.shared))));
            }
        }
        if let Some(sync) = &self.sync {
            sync.start();
        }
    }

    /// Tient la connexion d'un client jusqu'a sa fermeture : l'etat courant tout de suite, les versions de synchronisation, puis la file. `watch` revoit les droits
    /// du compte tant que dure la connexion : au premier passage puis a chaque changement, le poste en est averti (« access ») ; plus le droit de voir l'antenne,
    /// la connexion se ferme en 1008.
    pub async fn serve(&self, socket: WebSocket, user: &str, watch: Option<WsAccessWatch>) {
        self.serving.track_future(self.connection(socket, user, watch)).await;
    }

    async fn connection(&self, socket: WebSocket, user: &str, watch: Option<WsAccessWatch>) {
        let client = Arc::new(Client::default());
        let mut joined = Joined {
            hub: self,
            client: Arc::clone(&client),
            in_sync: false,
        };
        let join = |versions| {
            self.shared.clients.lock().push(Arc::clone(&client));
            client.post(encode("state", &self.shared.runtime.service.get_state()));
            if let Some(versions) = versions {
                client.post(encode("sync", &versions));
            }
        };
        match &self.sync {
            Some(sync) => {
                sync.join(join).await;
                joined.in_sync = true;
            }
            None => join(None),
        }
        tracing::info!("WebSocket : {user} connecte ({} client(s))", self.client_count());

        let (mut sink, mut stream) = socket.split();
        // Lecture jusqu'a la fermeture par le client ; ce qu'il envoie d'autre n'a pas de sens ici.
        let receive = async move {
            while let Some(Ok(message)) = stream.next().await {
                if matches!(message, Message::Close(_)) {
                    break;
                }
            }
        };
        let mut receive = std::pin::pin!(receive);
        let mut gone = false;
        let end = tokio::select! {
            () = &mut receive => {
                gone = true;
                End::Client
            }
            () = self.shared.stop.cancelled() => End::Stopped,
            () = send(&client, &mut sink) => End::Client,
            () = access(&client, user, watch) => End::Denied,
        };
        drop(joined);
        // Station arretee : 1001 « station_not_hosted », le poste sait que ce n'est pas une panne du serveur ; sinon « bye ».
        let (code, reason) = match end {
            End::Denied => (close_code::POLICY, api_error_codes::PERMISSION_DENIED),
            _ if self.shared.station_stopped.load(Ordering::Acquire) => (close_code::AWAY, api_error_codes::STATION_NOT_HOSTED),
            _ => (close_code::NORMAL, "bye"),
        };
        let frame = CloseFrame {
            code,
            reason: Utf8Bytes::from_static(reason),
        };
        if let Ok(Ok(())) = timeout(CLOSE_WAIT, sink.send(Message::Close(Some(frame)))).await
            && !gone
        {
            let _ = timeout(CLOSE_WAIT, receive).await;
        }
        tracing::info!("WebSocket : {user} deconnecte ({} client(s))", self.client_count());
    }

    /// La station s'arrete (ADR-0049) : chaque poste recoit la fermeture 1001 « station_not_hosted » (2 s au plus pour qu'elle parte), puis le hub se libere.
    pub async fn close_for_station_stop(&self) {
        self.shared.station_stopped.store(true, Ordering::Release);
        self.shared.stop.cancel();
        let deadline = Instant::now() + CLOSE_WAIT;
        while self.client_count() > 0 && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        self.dispose().await;
    }

    pub async fn dispose(&self) {
        self.shared.stop.cancel();
        let service = &self.shared.runtime.service;
        service.incident_raised().unsubscribe(self.subscriptions.0);
        service.state_changed().unsubscribe(self.subscriptions.1);
        if let Some(sync) = &self.sync {
            sync.dispose().await;
        }
        let loops = std::mem::take(&mut *self.loops.lock());
        for task in loops {
            let _ = task.await;
        }
    }

    /// Attend que les fermetures soient parties, a l'arret du serveur.
    pub async fn closed(&self) {
        self.serving.close();
        self.serving.wait().await;
    }
}

impl Drop for WsHub {
    fn drop(&mut self) {
        self.shared.stop.cancel();
    }
}

/// Retire le client, quoi qu'il arrive a sa connexion.
struct Joined<'a> {
    hub: &'a WsHub,
    client: Arc<Client>,
    in_sync: bool,
}

impl Drop for Joined<'_> {
    fn drop(&mut self) {
        self.hub.shared.clients.lock().retain(|c| !Arc::ptr_eq(c, &self.client));
        if let (true, Some(sync)) = (self.in_sync, &self.hub.sync) {
            sync.leave();
        }
    }
}

/// Envoie la file du client ; ne se termine que si l'envoi echoue.
async fn send(client: &Client, sink: &mut SplitSink<WebSocket, Message>) {
    let mut next_ping = Instant::now() + KEEP_ALIVE;
    loop {
        let message = match client.next() {
            Some(message) => Message::Text(message),
            None => match tokio::time::timeout_at(next_ping, client.wake.notified()).await {
                Ok(()) => continue,
                Err(_) => {
                    next_ping = Instant::now() + KEEP_ALIVE;
                    Message::Pong(axum::body::Bytes::new())
                }
            },
        };
        if sink.send(message).await.is_err() {
            return;
        }
    }
}

/// Revue des droits ; se termine quand le compte ne peut plus voir l'antenne. Premier passage : les droits du moment, toujours, car le poste peut avoir garde l'etat
/// d'une connexion precedente ; ensuite, seulement quand ils changent.
async fn access(client: &Client, user: &str, watch: Option<WsAccessWatch>) {
    let Some(watch) = watch else { return std::future::pending().await };
    let mut fingerprint = None;
    loop {
        match (watch.read)().await {
            Ok(state) if !state.can_watch => return,
            Ok(state) => {
                if fingerprint.as_ref() != Some(&state.fingerprint) {
                    client.post(encode("access", &state.changed));
                }
                fingerprint = Some(state.fingerprint);
            }
            // Base injoignable, par exemple : ce n'est pas un retrait de droit.
            Err(error) => tracing::debug!("WebSocket : droits de {user} non revus : {error}"),
        }
        tokio::time::sleep(watch.period).await;
    }
}

fn publish<T: Serialize + ?Sized>(hub: &Weak<Shared>, kind: &str, data: &T) {
    if let Some(hub) = hub.upgrade() {
        hub.publish(kind, data);
    }
}

/// `WsMessageDto`, sans copier les donnees.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Envelope<'m, T: Serialize + ?Sized> {
    #[serde(rename = "type")]
    kind: &'m str,
    at_utc: DateTime,
    data: &'m T,
}

fn encode<T: Serialize + ?Sized>(kind: &str, data: &T) -> Utf8Bytes {
    let message = Envelope {
        kind,
        at_utc: DateTime::utc_now(),
        data,
    };
    match json::WEB.to_string(&message) {
        Ok(text) => text.into(),
        Err(error) => {
            tracing::error!("WebSocket : message « {kind} » impossible a ecrire : {error}");
            Utf8Bytes::from_static("{}")
        }
    }
}

impl Shared {
    fn publish<T: Serialize + ?Sized>(&self, kind: &str, data: &T) {
        let clients = self.clients.lock();
        if clients.is_empty() {
            return;
        }
        drop(clients);
        let message = encode(kind, data);
        for client in self.clients.lock().iter() {
            client.post(message.clone());
        }
    }

    async fn until_stopped(&self, work: impl Future<Output = ()>) {
        tokio::select! {
            () = self.stop.cancelled() => {}
            () = work => {}
        }
    }
}

async fn states(hub: Arc<Shared>) {
    let mut last = (String::new(), DateTime::default());
    hub.until_stopped(async {
        loop {
            let forced = hub.force_state.swap(false, Ordering::Relaxed);
            let state = hub.runtime.service.get_state();
            let signature = signature(&state);
            let now = DateTime::utc_now();
            if forced || signature != last.0 || (now - last.1).num_milliseconds() > HEARTBEAT_SECONDS * 1000 {
                last = (signature, now);
                hub.publish("state", &state);
            }
            tokio::time::sleep(hub.period).await;
        }
    })
    .await;
}

/// Niveaux, seulement quand quelqu'un ecoute.
async fn levels(hub: Arc<Shared>) {
    hub.until_stopped(async {
        loop {
            if !hub.clients.lock().is_empty() {
                let engine = hub.runtime.service.engine();
                let bus = hub
                    .runtime
                    .levels
                    .as_ref()
                    .map_or(LevelSnapshot::SILENT, |levels| levels.snapshot());
                let (left, right) = engine.current_peaks();
                let message = encode(
                    "levels",
                    &LevelsDto {
                        peak_left: LevelsDto::clamp(bus.peak_left_dbfs),
                        peak_right: LevelsDto::clamp(bus.peak_right_dbfs),
                        rms_left: LevelsDto::clamp(bus.rms_left_dbfs),
                        rms_right: LevelsDto::clamp(bus.rms_right_dbfs),
                        current_left: LevelsDto::clamp(LevelMeter::db(left.into())),
                        current_right: LevelsDto::clamp(LevelMeter::db(right.into())),
                        is_paused: engine.is_paused(),
                    },
                );
                for client in hub.clients.lock().iter() {
                    client.post_levels(message.clone());
                }
            }
            tokio::time::sleep(LEVELS_PERIOD).await;
        }
    })
    .await;
}

/// Ce qui compte pour l'affichage : playlist, element courant, reste (au 1/4 s), mode, verrou, conflits.
fn signature(s: &StationStateDto) -> String {
    let mut text = format!(
        "{}|{:?}|{:?}|{:?}|{}|{}|{:?}:{:?}|{}|{}|",
        s.playlist.len(),
        s.current_entry_id,
        s.current_remaining_ms / 250,
        s.mode,
        s.server_on_air,
        s.is_paused,
        s.lock.holder_kind,
        s.lock.holder_id,
        s.offset_ms / 1000,
        s.conflicts.len(),
    );
    for entry in &s.playlist {
        let _ = write!(text, "{}:{:?},", entry.id, entry.status);
    }
    text
}
