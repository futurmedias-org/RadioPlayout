//! Liaison de station sur l'API : commandes et heartbeat en REST, état poussé par WebSocket. Porte de `HttpStationLink.cs`.

use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use radio_automation::{Event, Subscription};
use radio_contracts::json::In;
use radio_contracts::{
    AirCommandDto, AirCommandResultDto, AsRunDto, EncoderStatusDto, HealthReportDto, HeartbeatRequest, HeartbeatResponse, IncidentDto,
    LockResult, StationStateDto, StereoToolStatusDto, SyncVersionsDto, api_error_codes,
};
use serde_json::Value;
use tokio::sync::Notify;
use tokio::time::sleep;
use uuid::Uuid;

use super::api_client::ApiClient;
use super::station_sync_feed::{LinkMessage, SyncSource};
use super::web_socket::{CloseReason, Message, WebSocket, WebSocketError};
use crate::client_json::{ControlReleaseBody, ControlRequestBody};
use crate::error::Result;
use crate::files::lock;
use crate::runtime::{Task, spawn};
use crate::station_link::StationLink;

/// Reconnexion automatique du socket, repli sur GET /state tant qu'il est fermé. L'état le plus récent est toujours disponible sans appel réseau.
///
/// Jeton (ADR-0016) : chaque ouverture du socket prend le jeton courant (un renouvellement vaut pour la reconnexion suivante) ; une ouverture refusée en 401 tente le renouvellement de
/// l'[`ApiClient`] ; session expirée = socket fermé et plus aucune reconnexion jusqu'à la reconnexion du poste ([`ApiClient::session_restored`]).
///
/// Antenne absente du serveur (contrat 1.15, ADR-0049 du serveur) : un socket refusé en 404 à l'ouverture, ou fermé en 1001 « station_not_hosted » quand la station s'arrête, n'est pas une
/// panne du serveur. La boucle ne se reconnecte plus d'elle-même ([`air_not_hosted`](Self::air_not_hosted), [`is_air_suspended`](Self::is_air_suspended)) : le suivi de l'hébergement
/// ([`StationHostingMonitor`](super::station_hosting_monitor::StationHostingMonitor)) la relance par [`resume_web_socket`](Self::resume_web_socket) dès que l'antenne tourne. Une fermeture
/// 1000 « bye » (arrêt du serveur) garde la reconnexion habituelle.
///
/// Les événements sont levés sur le thread du socket : les abonnés d'interface basculent sur leur fil. Lâcher la valeur ferme le socket ; [`close`](Self::close) l'attend.
pub struct HttpStationLink {
    socket: Arc<Socket>,
    expired: Subscription,
    restored: Subscription,
}

struct Socket {
    api: Arc<ApiClient>,
    code: String,
    base: String,
    gate: Mutex<Gate>,
    /// Reprise de l'antenne pendant une suspension.
    resumed: Notify,
    state_received: Event<Arc<StationStateDto>>,
    event_received: Event<LinkMessage>,
    web_socket_changed: Event<bool>,
    air_not_hosted: Event<()>,
}

#[derive(Default)]
struct Gate {
    wanted: bool,
    closed: bool,
    connected: bool,
    /// Station non hébergée : le socket attend la reprise de l'antenne.
    suspended: bool,
    /// Numéro de l'exécution en cours : une boucle remplacée ne touche plus à l'état.
    run: u64,
    work: Option<Task<()>>,
    last_state: Option<Arc<StationStateDto>>,
}

impl fmt::Debug for HttpStationLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "HttpStationLink({})", self.socket.code)
    }
}

impl HttpStationLink {
    pub fn new(api: Arc<ApiClient>, station_code: &str) -> Self {
        let socket = Arc::new(Socket {
            api: api.clone(),
            code: station_code.to_owned(),
            base: format!("/api/stations/{station_code}"),
            gate: Mutex::default(),
            resumed: Notify::new(),
            state_received: Event::new(),
            event_received: Event::new(),
            web_socket_changed: Event::new(),
            air_not_hosted: Event::new(),
        });
        let weak = Arc::downgrade(&socket);
        let expired = api.session_expired().subscribe(move |()| {
            // Plus de reconnexion avec un jeton refusé.
            if let Some(socket) = weak.upgrade() {
                socket.stop_run();
            }
        });
        let weak = Arc::downgrade(&socket);
        let restored = api.session_restored().subscribe(move |()| {
            let Some(socket) = weak.upgrade() else { return };
            if lock(&socket.gate).wanted {
                socket.stop_run();
                socket.start_run();
            }
        });
        HttpStationLink { socket, expired, restored }
    }

    /// Client API de la liaison (jeton, expiration de session).
    pub fn api(&self) -> &Arc<ApiClient> {
        &self.socket.api
    }

    pub fn station_code(&self) -> &str {
        &self.socket.code
    }

    pub fn last_state(&self) -> Option<Arc<StationStateDto>> {
        lock(&self.socket.gate).last_state.clone()
    }

    /// L'antenne de la station ne tourne pas sur ce serveur (contrat 1.15) : WebSocket refusé en 404 à l'ouverture, ou fermé en 1001 « station_not_hosted ». Le socket attend ensuite
    /// [`resume_web_socket`](Self::resume_web_socket).
    pub fn air_not_hosted(&self) -> &Event<()> {
        &self.socket.air_not_hosted
    }

    /// Le socket attend la reprise de l'antenne : plus aucune tentative d'ouverture jusqu'à [`resume_web_socket`](Self::resume_web_socket).
    pub fn is_air_suspended(&self) -> bool {
        lock(&self.socket.gate).suspended
    }

    /// L'antenne tourne de nouveau sur le serveur : le socket suspendu se rouvre tout de suite. Sans effet s'il n'est pas suspendu.
    pub fn resume_web_socket(&self) {
        self.socket.resume();
    }

    /// Ouvre le WebSocket (idempotent) ; il se reconnecte seul, sauf session expirée.
    pub fn start_web_socket(&self) {
        if !std::mem::replace(&mut lock(&self.socket.gate).wanted, true) && !self.socket.api.is_session_expired() {
            self.socket.start_run();
        }
    }

    // ------------------------------------------------------------------ télécommande

    pub async fn command(&self, command: &AirCommandDto) -> Result<AirCommandResultDto> {
        self.api().post(&format!("{}/air/commands", self.socket.base), command).await
    }

    pub async fn report_incident(&self, incident: &IncidentDto) -> Result<()> {
        self.api().post_only(&format!("{}/incidents", self.socket.base), incident).await
    }

    pub async fn health(&self) -> Result<HealthReportDto> {
        self.api().get(&format!("{}/health", self.socket.base)).await
    }

    pub async fn encoder_status(&self) -> Result<Vec<EncoderStatusDto>> {
        self.api().get(&format!("{}/encoders/status", self.socket.base)).await
    }

    /// Traitement Stereo Tool intégré (contrat 1.7) ; un serveur plus ancien répond 404.
    pub async fn stereo_tool_status(&self) -> Result<StereoToolStatusDto> {
        self.api().get(&format!("{}/stereotool", self.socket.base)).await
    }

    /// Ferme le socket et attend sa fin.
    pub async fn close(&self) {
        self.detach();
        if let Some(work) = self.socket.end() {
            let _cancelled = work.join().await;
        }
    }

    fn detach(&self) {
        self.api().session_expired().unsubscribe(self.expired);
        self.api().session_restored().unsubscribe(self.restored);
    }
}

impl Drop for HttpStationLink {
    fn drop(&mut self) {
        self.detach();
        drop(self.socket.end());
    }
}

impl Socket {
    fn start_run(self: &Arc<Self>) {
        let mut gate = lock(&self.gate);
        if gate.closed {
            return;
        }
        gate.run += 1;
        let (socket, run) = (self.clone(), gate.run);
        gate.work = Some(spawn(async move { socket.run(run).await }));
    }

    /// Arrête l'exécution en cours ; le socket ouvert est fermé.
    fn stop_run(&self) -> Option<Task<()>> {
        let (work, was_connected) = {
            let mut gate = lock(&self.gate);
            gate.run += 1;
            (gate.work.take(), std::mem::take(&mut gate.connected))
        };
        if let Some(work) = &work {
            work.cancel();
        }
        if was_connected {
            self.web_socket_changed.raise(&false);
        }
        work
    }

    fn end(&self) -> Option<Task<()>> {
        {
            let mut gate = lock(&self.gate);
            gate.closed = true;
            gate.suspended = false;
        }
        self.stop_run()
    }

    fn resume(&self) {
        if std::mem::take(&mut lock(&self.gate).suspended) {
            self.resumed.notify_one();
        }
    }

    /// Sans effet pour une exécution remplacée : la nouvelle tient l'état du socket.
    fn set_connected(&self, run: u64, connected: bool) {
        {
            let mut gate = lock(&self.gate);
            if gate.run != run || gate.connected == connected {
                return;
            }
            gate.connected = connected;
        }
        self.web_socket_changed.raise(&connected);
    }

    async fn run(&self, run: u64) {
        let mut failures = 0u32;
        let mut recovered = false;
        while !self.api.is_session_expired() {
            let bearer = self.api.token();
            let mut retry_now = false;
            let mut not_hosted = false;
            let mut opened = false;
            let end = self.listen(run, &mut opened).await;
            if opened {
                (failures, recovered) = (0, false);
            }
            match end {
                // Station arrêtée pendant la connexion (contrat 1.15) : 1001 « station_not_hosted » ; « bye » (1000) = arrêt du serveur.
                Ok(reason) => not_hosted = is_not_hosted_close(&reason),
                // Ouverture refusée en 404 : la station existe (le poste s'y est connecté), son antenne ne tourne pas ici. Ce n'est pas une panne du serveur.
                Err(e) if e.status == Some(404) => {
                    not_hosted = true;
                    tracing::info!("WebSocket {} : antenne absente du serveur ({e})", self.code);
                }
                Err(e) => {
                    failures += 1;
                    if let Some(bearer) = bearer.filter(|_| e.status == Some(401)) {
                        // Jeton refusé à l'ouverture : une tentative de renouvellement ; renouvelé = on rouvre tout de suite (une seule fois de suite : un second refus attend le recul normal),
                        // expiré = on s'arrête.
                        retry_now = !recovered && self.api.try_recover(&bearer).await;
                        recovered = retry_now;
                        if self.api.is_session_expired() {
                            tracing::warn!("WebSocket {} : session expirée, plus de reconnexion", self.code);
                            break;
                        }
                    }
                    tracing::warn!("WebSocket {} : {e}", self.code);
                }
            }
            self.set_connected(run, false);
            if not_hosted {
                // Plus de reconnexion en boucle : le suivi de l'hébergement relance le socket quand l'antenne tourne.
                {
                    let mut gate = lock(&self.gate);
                    if gate.run != run {
                        return;
                    }
                    gate.suspended = true;
                }
                self.air_not_hosted.raise(&());
                while lock(&self.gate).suspended {
                    self.resumed.notified().await;
                }
                failures = 0;
                continue;
            }
            if !retry_now {
                sleep(reconnect_delay(
                    failures,
                    f64::from(Uuid::new_v4().as_fields().0) / f64::from(u32::MAX),
                ))
                .await;
            }
        }
        self.set_connected(run, false);
    }

    /// Une liaison, de l'ouverture à la fermeture demandée par le serveur.
    async fn listen(&self, run: u64, opened: &mut bool) -> std::result::Result<CloseReason, WebSocketError> {
        let failed = |message: String| WebSocketError { status: None, message };
        let url = self.api.web_socket_url(&self.code).map_err(|e| failed(e.to_string()))?;
        let policy = self.api.certificates().cloned();
        let mut socket = WebSocket::connect(&url, policy).await?;
        *opened = true;
        // Ouvert : plus rien à attendre (suspension laissée par une exécution annulée).
        self.resume();
        self.set_connected(run, true);
        loop {
            match socket.receive().await? {
                Message::Text(json) => self.handle(&json),
                Message::Binary(bytes) => self.handle(&String::from_utf8_lossy(&bytes)),
                Message::Close(reason) => {
                    socket.acknowledge_close().await;
                    return Ok(reason);
                }
            }
        }
    }

    fn handle(&self, json: &str) {
        if let Err(e) = self.read(json) {
            tracing::warn!("WebSocket {} : message illisible : {e}", self.code);
        }
    }

    fn read(&self, json: &str) -> serde_json::Result<()> {
        use serde::de::Error;
        let Value::Object(mut message) = serde_json::from_str(json)? else {
            return Err(Error::custom("un objet est attendu"));
        };
        let kind = match message.remove("type") {
            Some(Value::String(kind)) => kind,
            Some(Value::Null) => String::new(),
            _ => return Err(Error::custom("type absent ou qui n'est pas un texte")),
        };
        let data = message.remove("data");
        if kind != "state" {
            self.event_received.raise(&LinkMessage {
                kind,
                data: data.unwrap_or_default(),
            });
            return Ok(());
        }
        let data = data.ok_or_else(|| Error::custom("état sans contenu"))?;
        if !data.is_null() {
            let state = Arc::new(serde_json::from_value::<In<StationStateDto>>(data)?.0);
            lock(&self.gate).last_state = Some(state.clone());
            self.state_received.raise(&state);
        }
        Ok(())
    }
}

/// Fermeture « station non hébergée » du serveur (contrat 1.15) : 1001 (EndpointUnavailable), description « station_not_hosted ».
pub fn is_not_hosted_close(reason: &CloseReason) -> bool {
    reason.code == Some(1001) && reason.description == api_error_codes::STATION_NOT_HOSTED
}

/// Recul avant de rouvrir le WebSocket : 1, 2, 4, 8 puis 10 s au plus, à ±25 % près. Le plafond court remet les postes en ligne vite après un redémarrage du serveur ; l'aléa (`chance`, de 0 à
/// 1) évite qu'ils se reconnectent tous à la même seconde.
pub(crate) fn reconnect_delay(failures: u32, chance: f64) -> Duration {
    let seconds = f64::from(1u32 << failures.min(4)).min(10.0);
    Duration::from_secs_f64(seconds * (0.75 + 0.5 * chance))
}

#[async_trait]
impl StationLink for HttpStationLink {
    async fn get_state(&self) -> Result<StationStateDto> {
        let state: StationStateDto = self.api().get(&format!("{}/state", self.socket.base)).await?;
        lock(&self.socket.gate).last_state = Some(Arc::new(state.clone()));
        Ok(state)
    }

    async fn heartbeat(&self, request: &HeartbeatRequest) -> Result<HeartbeatResponse> {
        self.api().post(&format!("{}/heartbeat", self.socket.base), request).await
    }

    async fn request_control(&self, client_id: &str, client_name: &str, force: bool) -> Result<LockResult> {
        let body = ControlRequestBody {
            client_id: client_id.to_owned(),
            client_name: client_name.to_owned(),
            force,
        };
        self.api().post(&format!("{}/control/request", self.socket.base), &body).await
    }

    async fn release_control(&self, client_id: &str, token: Uuid) -> Result<bool> {
        let body = ControlReleaseBody {
            client_id: client_id.to_owned(),
            token,
        };
        self.api().post(&format!("{}/control/release", self.socket.base), &body).await
    }

    async fn push_as_run(&self, items: &[AsRunDto]) -> Result<i32> {
        self.api().post(&format!("{}/asrun", self.socket.base), items).await
    }

    fn state_received(&self) -> Option<&Event<Arc<StationStateDto>>> {
        Some(&self.socket.state_received)
    }

    fn pushes_state(&self) -> bool {
        self.is_web_socket_connected()
    }
}

#[async_trait]
impl SyncSource for HttpStationLink {
    fn event_received(&self) -> &Event<LinkMessage> {
        &self.socket.event_received
    }

    fn web_socket_changed(&self) -> &Event<bool> {
        &self.socket.web_socket_changed
    }

    fn is_web_socket_connected(&self) -> bool {
        lock(&self.socket.gate).connected
    }

    async fn get_sync(&self) -> Result<SyncVersionsDto> {
        self.api().get(&format!("{}/sync", self.socket.base)).await
    }
}
