//! Porte de `Hosting/StationHosting.cs`, pour ce que les comptes et la sante en lisent.

use radio_contracts::{DateTime, HealthReportDto, station_hosting_states, text};

/// Etat d'hebergement d'une station dans ce processus (contrat 1.15, `station_hosting_states`).
#[derive(Clone, Debug, PartialEq)]
pub struct StationHostingStatus {
    pub code: String,
    pub hosted: bool,
    pub state: String,
    pub reason: Option<String>,
    pub since_utc: Option<DateTime>,
}

/// Une station a l'antenne ici.
#[derive(Clone, Debug)]
pub struct StationOnAir {
    pub code: String,
    /// Etat de l'antenne, comme l'ecrit `/api/health`.
    pub air_state: String,
    pub health: Option<HealthReportDto>,
}

/// Les stations dont ce processus fait tourner l'antenne (ADR-0049) : une seule, ou toutes les stations actives de la base. Le moteur d'antenne donnera la
/// sienne ; les routes d'antenne y ajouteront ce qu'elles demandent.
pub trait StationHosting: Send + Sync {
    /// « single », « all » ou « list ».
    fn mode(&self) -> &str;
    /// Limite de stations hebergees (RADIO_MAX_STATIONS) ; 1 en mode « single ».
    fn max_stations(&self) -> i32;
    /// Stations a l'antenne ici, par code.
    fn stations(&self) -> Vec<StationOnAir>;
    /// Etat d'hebergement d'une station de la base.
    fn describe(&self, code: &str, is_enabled: bool) -> StationHostingStatus;

    /// La station tenue, en mode une station.
    fn single_station(&self) -> Option<String> {
        if self.mode() != "single" {
            return None;
        }
        self.stations().into_iter().next().map(|s| s.code)
    }
}

/// Mode « une station » : la station tenue ne depend pas de son activation en base ; les autres sont tenues ailleurs. Sans station : donnees seules.
pub struct SingleStationHosting {
    station: Option<StationOnAir>,
    since_utc: DateTime,
}

impl SingleStationHosting {
    pub fn new(station: Option<StationOnAir>) -> Self {
        Self {
            station,
            since_utc: DateTime::utc_now(),
        }
    }
}

impl StationHosting for SingleStationHosting {
    fn mode(&self) -> &str {
        "single"
    }

    fn max_stations(&self) -> i32 {
        1
    }

    fn stations(&self) -> Vec<StationOnAir> {
        self.station.iter().cloned().collect()
    }

    fn describe(&self, code: &str, is_enabled: bool) -> StationHostingStatus {
        let reason = match &self.station {
            Some(held) if text::eq_ignore_case(&held.code, code) => {
                return StationHostingStatus {
                    code: held.code.clone(),
                    hosted: true,
                    state: station_hosting_states::ON_AIR.into(),
                    reason: None,
                    since_utc: Some(self.since_utc),
                };
            }
            None => "ce processus ne fait tourner aucune antenne (données seules)".to_owned(),
            Some(held) => format!(
                "ce serveur ne tient que {} (mode une station) : cette station est tenue par un autre serveur, ou par aucun",
                held.code
            ),
        };
        StationHostingStatus {
            code: code.to_owned(),
            hosted: false,
            state: station_hosting_states::STOPPED.into(),
            reason: Some(if is_enabled {
                reason
            } else {
                format!("station désactivée ; {reason}")
            }),
            since_utc: None,
        }
    }
}
