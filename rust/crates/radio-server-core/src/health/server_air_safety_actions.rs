//! Porte de `Health/ServerAirSafetyActions.cs`.

use std::sync::Arc;

use async_trait::async_trait;
use radio_audio::TimeSpan;
use radio_automation::actions::ActionEngine;
use radio_automation::{PlaylistEntry, PlayoutMode};
use radio_contracts::{DateTime, IncidentDto, TriggerKind};

use super::air_fill_service::AirFillService;
use super::air_safety_monitor::AirSafetyActions;
use crate::error::Result;
use crate::station_playout_service::{ServerAirState, StationPlayoutService};

/// Securite d'antenne branchee sur le service d'antenne du serveur : automation, reprise de secours tiree par [`AirFillService`] (musique seulement, rotation
/// respectee, jamais d'emission longue), declencheur Silence. Les bouche-trous passent par [`AirFillService::gap_filler`].
pub struct ServerAirSafetyActions {
    service: Arc<StationPlayoutService>,
    fill: Arc<AirFillService>,
    actions: Option<Arc<ActionEngine>>,
}

impl ServerAirSafetyActions {
    pub fn new(service: Arc<StationPlayoutService>, fill: Arc<AirFillService>, actions: Option<Arc<ActionEngine>>) -> Self {
        ServerAirSafetyActions { service, fill, actions }
    }
}

#[async_trait]
impl AirSafetyActions for ServerAirSafetyActions {
    fn holds_air(&self) -> bool {
        self.service.state() == ServerAirState::OnAir
    }

    fn mode(&self) -> PlayoutMode {
        self.service.engine().mode()
    }

    fn has_pending_entries(&self) -> bool {
        let playlist = self.service.store().playlist();
        playlist.with(|list| list.iter().any(|e| e.with(PlaylistEntry::is_pending)))
    }

    fn is_playing(&self) -> bool {
        self.service.engine().current().is_some()
    }

    fn play_next(&self) {
        self.service.engine().play_next();
    }

    fn resume(&self) {
        self.service
            .engine()
            .resume_at_current_time(Some(TimeSpan::from_millis(500)), false);
    }

    /// Reprise de secours (complement ADR-0015 du 2026-09-29) : categorie de secours, puis musique de l'heure, puis toute la musique.
    async fn emergency_fill(&self, count: usize) -> Result<usize> {
        self.fill.emergency_fill(count).await
    }

    fn incident(&self, kind: &str, message: String) {
        self.service.raise_incident(IncidentDto {
            at_utc: DateTime::utc_now(),
            kind: kind.to_owned(),
            message,
            entry_id: None,
            source: "server".to_owned(),
        });
    }

    async fn trigger_silence_actions(&self) {
        if let Some(actions) = &self.actions {
            actions.trigger(TriggerKind::Silence, "*").await;
        }
    }
}
