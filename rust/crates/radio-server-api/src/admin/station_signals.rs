//! Porte de `Admin/StationSignals.cs`.

use radio_contracts::{HealthReportDto, HealthStatus, station_hosting_states as states};
use radio_server_core::ServerAirState;
use radio_server_core::administration::StationInfo;
use radio_server_core::secours::SecoursReadiness;

use crate::hosting::{StationHosting, StationHostingStatus};

/// Ce qui demande l'attention sur une station : rien, a regarder, ou en panne.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum StationAttention {
    None,
    Warning,
    Critical,
}

/// Etat d'une station tel que les pages le montrent partout (touches du pont, tableau d'antenne, en-tete de page) : texte toujours ecrit, ton de la lampe, niveau
/// d'attention. Lu en memoire : etat d'antenne et sante pour une station tenue ici, etat d'hebergement sinon.
#[derive(Clone, Debug)]
pub struct StationSignal {
    pub station: StationInfo,
    pub hosted: bool,
    /// Texte de la pastille (« ON AIR · SERVEUR »).
    pub label: &'static str,
    /// Texte de la touche, plus court (« ON AIR »).
    pub short_label: &'static str,
    /// Ton de la pastille et de la lampe : onair, cue, error, warning, info, neutral.
    pub tone: &'static str,
    pub attention: StationAttention,
    pub problems: usize,
    pub health: Option<HealthReportDto>,
    pub hosting: StationHostingStatus,
    /// Etat du flux de secours d'une station couverte ; `None` sinon. Sans source, la station demande attention, meme si tout le reste va bien.
    pub secours: Option<SecoursReadiness>,
}

/// Un probleme en clair.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub name: String,
    pub message: String,
    pub critical: bool,
}

pub const SECOURS_LABEL: &str = "Flux de secours";

pub fn check_label(name: &str) -> &str {
    match name {
        "audio" => "Horloge audio",
        "base" => "Base de données",
        "silence" => "Silence",
        "encodeurs" => "Sorties",
        "traitement" => "Stereo Tool",
        "logger" => "Logger de piges",
        name => name,
    }
}

impl StationSignal {
    /// Classe CSS du niveau d'attention ; vide quand tout va bien.
    pub fn attention_class(&self) -> &'static str {
        match self.attention {
            StationAttention::Critical => "sev-critical",
            StationAttention::Warning => "sev-warning",
            StationAttention::None => "",
        }
    }

    /// Problemes en clair, le plus grave d'abord : controles de sante pas au vert d'une station tenue ici, raison de l'etat d'une station en erreur ou en attente,
    /// flux de secours sans source.
    pub fn problem_lines(&self) -> Vec<Problem> {
        let secours = self.secours.as_ref().and_then(|s| s.problem.as_ref()).map(|problem| Problem {
            name: SECOURS_LABEL.into(),
            message: problem.clone(),
            critical: false,
        });
        let mut lines = Vec::new();
        if let Some(health) = &self.health {
            let checks = |status, critical| {
                health.checks.iter().filter(move |c| c.status == status).map(move |c| Problem {
                    name: check_label(&c.name).to_owned(),
                    message: c.message.clone(),
                    critical,
                })
            };
            lines.extend(checks(HealthStatus::Failed, true));
            // Avant les autres avertissements : le tableau n'en montre que deux par ligne, et personne d'autre ne le dit.
            lines.extend(secours);
            lines.extend(checks(HealthStatus::Degraded, false));
            return lines;
        }
        let hosting = &self.hosting;
        let reason = hosting.reason.as_deref().unwrap_or_default();
        let in_error = hosting.state == states::ERROR;
        if !reason.is_empty() && (in_error || hosting.state == states::PENDING) {
            lines.push(Problem {
                name: String::new(),
                message: reason.to_owned(),
                critical: in_error,
            });
        }
        lines.extend(secours);
        lines
    }

    pub fn read(station: StationInfo, hosting: &dyn StationHosting, secours: Option<SecoursReadiness>) -> Self {
        let mut signal = Self::read_state(station, hosting);
        if secours.as_ref().is_some_and(|s| !s.can_take_over()) {
            signal.problems += 1;
            signal.attention = signal.attention.max(StationAttention::Warning);
        }
        signal.secours = secours;
        signal
    }

    fn read_state(station: StationInfo, hosting: &dyn StationHosting) -> Self {
        let status = hosting.describe(&station.code, station.is_enabled);
        let runtime = hosting.get(&station.code);
        let mut health = None;
        let (attention, problems);
        let (label, short_label, tone);
        if let Some(runtime) = &runtime {
            let air = runtime.service.state();
            health = runtime.health.as_ref().map(|h| h.evaluate());
            problems = health
                .as_ref()
                .map_or(0, |h| h.checks.iter().filter(|c| c.status != HealthStatus::Ok).count());
            attention = match (air, health.as_ref().map(|h| h.status)) {
                (ServerAirState::Stopped, _) | (_, Some(HealthStatus::Failed)) => StationAttention::Critical,
                (_, Some(HealthStatus::Degraded)) => StationAttention::Warning,
                _ => StationAttention::None,
            };
            (label, short_label, tone) = match air {
                ServerAirState::OnAir => ("ON AIR · SERVEUR", "ON AIR", "onair"),
                ServerAirState::Standby => ("ANTENNE AU STUDIO", "AU STUDIO", "cue"),
                ServerAirState::Stopped => ("ANTENNE ARRÊTÉE", "ARRÊTÉE", "error"),
            };
        } else {
            use StationAttention::{Critical, None, Warning};
            (label, short_label, tone, attention, problems) = match status.state.as_str() {
                states::ERROR => ("EN ERREUR", "EN ERREUR", "error", Critical, 1),
                states::PENDING => ("EN ATTENTE", "EN ATTENTE", "warning", Warning, 1),
                states::STARTING => ("DÉMARRAGE", "DÉMARRAGE", "info", None, 0),
                states::STOPPING => ("ARRÊT EN COURS", "ARRÊT", "info", None, 0),
                _ if !station.is_enabled => ("STATION DÉSACTIVÉE", "DÉSACTIVÉE", "neutral", None, 0),
                _ if hosting.mode() != "single" => ("PAS À L'ANTENNE ICI", "ARRÊTÉE", "neutral", None, 0),
                _ => ("NON TENUE PAR CE SERVEUR", "AILLEURS", "neutral", None, 0),
            };
        }
        Self {
            station,
            hosted: runtime.is_some(),
            label,
            short_label,
            tone,
            attention,
            problems,
            health,
            hosting: status,
            secours: Option::None,
        }
    }
}
