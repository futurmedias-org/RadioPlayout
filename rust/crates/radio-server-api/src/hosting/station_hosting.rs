//! Porte de `Hosting/StationHosting.cs`.

use std::sync::Arc;

use radio_contracts::{DateTime, station_hosting_states, text};
use radio_server_encoders::BoxFuture;
use tokio::runtime::Handle;

use super::StationRuntime;
use crate::error::{ApiError, Result};

/// Etat d'hebergement d'une station dans ce processus (contrat 1.15, `station_hosting_states`).
#[derive(Clone, Debug, PartialEq)]
pub struct StationHostingStatus {
    pub code: String,
    pub hosted: bool,
    pub state: String,
    pub reason: Option<String>,
    pub since_utc: Option<DateTime>,
}

/// Ce que l'API et ses WebSockets suivent : une station qui vient de demarrer dans ce processus, une station qui va s'arreter. L'arret attend l'observateur (le
/// WebSocket de la station se ferme avant que son moteur ne s'arrete).
pub trait StationRuntimeObserver: Send + Sync {
    fn on_started(&self, runtime: Arc<StationRuntime>) -> BoxFuture<'_, ()>;
    fn on_stopping(&self, runtime: Arc<StationRuntime>) -> BoxFuture<'_, ()>;
}

/// Les stations dont ce processus fait tourner l'antenne (ADR-0049) : une seule ([`SingleStationHosting`], « run CODE ») ou toutes les stations actives de la base
/// ([`StationHostManager`](super::StationHostManager), « run --all »). L'API route chaque point d'entree d'antenne par code vers le bon [`StationRuntime`].
pub trait StationHosting: Send + Sync {
    /// « single », « all » ou « list ».
    fn mode(&self) -> &str;
    /// Limite de stations hebergees (RADIO_MAX_STATIONS) ; 1 en mode « single ».
    fn max_stations(&self) -> i32;
    /// Stations a l'antenne ici, dans l'ordre de creation.
    fn runtimes(&self) -> Vec<Arc<StationRuntime>>;
    /// La station a l'antenne ici, par code (casse ignoree).
    fn get(&self, code: &str) -> Option<Arc<StationRuntime>>;
    /// Etat d'hebergement d'une station de la base.
    fn describe(&self, code: &str, is_enabled: bool) -> StationHostingStatus;
    /// Suit les stations : `on_started` tout de suite pour celles deja a l'antenne.
    fn observe(&self, observer: Arc<dyn StationRuntimeObserver>) -> BoxFuture<'_, ()>;
    fn unobserve(&self, observer: &Arc<dyn StationRuntimeObserver>);
    /// Nouvel essai d'une station en erreur ou en attente ; refus ecrit si ce n'est pas possible.
    fn retry<'a>(&'a self, code: &'a str) -> BoxFuture<'a, Result<StationHostingStatus>>;
    /// Arrete la station si elle tourne ici et l'empeche de redemarrer jusqu'a la liberation du jeton rendu (suppression de la station) ; refus ecrit si ce
    /// processus ne peut pas s'en separer (mode une station).
    fn suspend<'a>(&'a self, code: &'a str) -> BoxFuture<'a, Result<Suspension>>;
    /// Demande une relecture des stations sans attendre la suivante (creation, activation dans ce processus).
    fn refresh(&self);

    /// La station tenue, en mode une station.
    fn single_station(&self) -> Option<String> {
        if self.mode() != "single" {
            return None;
        }
        self.runtimes().first().map(|r| r.station_code().to_owned())
    }
}

/// Une station tenue a l'arret le temps d'une suppression. Oubliee, elle se libere seule.
#[derive(Default)]
pub struct Suspension(Option<BoxFuture<'static, ()>>);

impl Suspension {
    pub(super) fn new(release: BoxFuture<'static, ()>) -> Self {
        Suspension(Some(release))
    }

    pub async fn release(mut self) {
        if let Some(release) = self.0.take() {
            release.await;
        }
    }
}

impl Drop for Suspension {
    fn drop(&mut self) {
        if let (Some(release), Ok(runtime)) = (self.0.take(), Handle::try_current()) {
            runtime.spawn(release);
        }
    }
}

/// Mode « une station » (« run CODE », RADIO_STATION) : la station tenue ne depend pas de son activation en base ; les autres sont tenues ailleurs. Sans station :
/// donnees seules.
pub struct SingleStationHosting {
    runtime: Option<Arc<StationRuntime>>,
    since_utc: DateTime,
}

impl SingleStationHosting {
    pub fn new(runtime: Option<Arc<StationRuntime>>) -> Self {
        Self {
            runtime,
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

    fn runtimes(&self) -> Vec<Arc<StationRuntime>> {
        self.runtime.iter().cloned().collect()
    }

    fn get(&self, code: &str) -> Option<Arc<StationRuntime>> {
        self.runtime.clone().filter(|r| text::eq_ignore_case(r.station_code(), code))
    }

    fn describe(&self, code: &str, is_enabled: bool) -> StationHostingStatus {
        if let Some(held) = self.get(code) {
            return StationHostingStatus {
                code: held.station_code().to_owned(),
                hosted: true,
                state: station_hosting_states::ON_AIR.into(),
                reason: None,
                since_utc: Some(self.since_utc),
            };
        }
        let reason = match &self.runtime {
            None => "ce processus ne fait tourner aucune antenne (données seules)".to_owned(),
            Some(held) => format!(
                "ce serveur ne tient que {} (mode une station) : cette station est tenue par un autre serveur, ou par aucun",
                held.station_code()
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

    fn observe(&self, observer: Arc<dyn StationRuntimeObserver>) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            if let Some(runtime) = &self.runtime {
                observer.on_started(Arc::clone(runtime)).await;
            }
        })
    }

    fn unobserve(&self, _: &Arc<dyn StationRuntimeObserver>) {}

    fn retry<'a>(&'a self, _: &'a str) -> BoxFuture<'a, Result<StationHostingStatus>> {
        Box::pin(async {
            Err(ApiError::invalid(
                "Ce serveur tient une seule station (radio-server run CODE) : relancez le serveur de cette station, ou passez-le en mode plusieurs stations (run \
                 --all).",
            ))
        })
    }

    fn suspend<'a>(&'a self, code: &'a str) -> BoxFuture<'a, Result<Suspension>> {
        Box::pin(async move {
            match self.get(code) {
                Some(held) => Err(ApiError::invalid(format!(
                    "La station {} est tenue par ce serveur (mode une station) : arrêtez ce serveur avant de la supprimer.",
                    held.station_code()
                ))),
                None => Ok(Suspension::default()),
            }
        })
    }

    fn refresh(&self) {}
}
