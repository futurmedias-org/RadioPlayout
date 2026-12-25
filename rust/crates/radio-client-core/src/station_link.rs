//! Liaison du poste au serveur pour une station. Porte de `IStationLink.cs`.

use std::sync::Arc;

use async_trait::async_trait;
use radio_automation::Event;
use radio_contracts::{AsRunDto, HeartbeatRequest, HeartbeatResponse, LockResult, StationStateDto};
use uuid::Uuid;

use crate::error::Result;

/// Abstraction du transport : l'API REST + WebSocket et la liaison en mémoire des tests implémentent le même contrat. Toute méthode peut échouer (réseau coupé) : la session traite l'erreur
/// comme une perte de lien.
#[async_trait]
pub trait StationLink: Send + Sync {
    async fn get_state(&self) -> Result<StationStateDto>;
    async fn heartbeat(&self, request: &HeartbeatRequest) -> Result<HeartbeatResponse>;
    async fn request_control(&self, client_id: &str, client_name: &str, force: bool) -> Result<LockResult>;
    async fn release_control(&self, client_id: &str, token: Uuid) -> Result<bool>;
    /// Retourne le nombre d'entrées acceptées (les doublons déjà connus comptent comme acceptés côté client).
    async fn push_as_run(&self, items: &[AsRunDto]) -> Result<i32>;

    /// État poussé par le serveur ; `None` pour une liaison qui ne pousse rien. Levé sur le thread du socket.
    fn state_received(&self) -> Option<&Event<Arc<StationStateDto>>> {
        None
    }

    /// Le serveur pousse l'état en ce moment (WebSocket ouvert) : pas besoin de le relire.
    fn pushes_state(&self) -> bool {
        false
    }
}
