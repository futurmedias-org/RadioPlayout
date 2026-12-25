use radio_contracts::{StationSummaryDto, station_hosting_states};
use radio_ui::bindable;

use super::Severity;
use crate::{services::station_hosting_text, view_models::MainViewModel};

/// Etat d'antenne d'une station dans la barre de titre : un point de couleur, jamais seul. L'etat s'ecrit dans l'infobulle et le nom accessible.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StationIndicator {
    /// Couleur du point ; `None` : etat inconnu, gris.
    pub severity: Option<Severity>,
    /// Un anneau plutot qu'un point quand l'antenne ne tourne pas : la difference se lit aussi sans couleur.
    pub hollow: bool,
    /// En capitales, court (« À L'ANTENNE · AUTO », « ARRÊTÉE »).
    pub label: String,
    /// Dans une phrase, pour l'infobulle.
    pub words: String,
}

bindable!(record StationIndicator { severity, hollow, label, words });

impl StationIndicator {
    fn new(severity: impl Into<Option<Severity>>, hollow: bool, label: impl Into<String>, words: impl Into<String>) -> Self {
        Self {
            severity: severity.into(),
            hollow,
            label: label.into(),
            words: words.into(),
        }
    }

    /// La station ouverte : ce que le poste en sait vraiment, le plus grave d'abord.
    pub fn for_open(main: &MainViewModel) -> Self {
        if main.is_session_expired.get() {
            let words = "session expirée : ce poste ne pilote plus l'antenne, le serveur la continue";
            return Self::new(Severity::Warning, false, "SESSION EXPIRÉE", words);
        }
        if !main.server_connected.get() {
            return Self::new(Severity::Warning, false, "SERVEUR PERDU", "liaison au serveur perdue");
        }
        if let Some(state) = main.air_hosting_state.get() {
            return Self::hosting(&state, main.air_hosting_reason.get().as_deref());
        }
        if main.active_alerts.with(|alerts| alerts.iter().any(|alert| alert == "SILENCE")) {
            return Self::new(Severity::Error, false, "SILENCE", "silence à l'antenne");
        }
        let mode = main.mode_label();
        if main.is_paused.get() {
            return Self::new(
                Severity::Warning,
                false,
                format!("EN PAUSE · {mode}"),
                format!("antenne en pause, en {mode}"),
            );
        }
        if main.has_current() {
            let words = format!("à l'antenne en {mode} : {}", main.current_title());
            return Self::new(Severity::Ok, false, format!("À L'ANTENNE · {mode}"), words);
        }
        Self::new(
            Severity::Warning,
            true,
            format!("RIEN À L'ANTENNE · {mode}"),
            format!("rien à l'antenne, en {mode}"),
        )
    }

    /// Une autre station du compte : son hebergement, tel que la liste des stations le dit ; un serveur plus ancien ne le dit pas.
    pub fn for_other(station: &StationSummaryDto) -> Self {
        match station.state.as_deref().filter(|state| !state.is_empty()) {
            Some(state) => Self::hosting(state, station.state_reason.as_deref()),
            None => Self::new(None, true, "ÉTAT INCONNU", "état de l'antenne non communiqué par ce serveur"),
        }
    }

    fn hosting(state: &str, reason: Option<&str>) -> Self {
        if state == station_hosting_states::ON_AIR {
            return Self::new(Severity::Ok, false, "À L'ANTENNE", "à l'antenne sur le serveur");
        }
        let why = reason
            .filter(|r| !r.trim().is_empty())
            .map(|r| format!(" : {}", r.trim().trim_end_matches('.')))
            .unwrap_or_default();
        Self::new(
            station_hosting_text::severity_of(Some(state)),
            state != station_hosting_states::ERROR,
            station_hosting_text::pill(Some(state)),
            format!("antenne {} sur le serveur{why}", station_hosting_text::words(Some(state))),
        )
    }
}
