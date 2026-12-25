//! Porte de `Hosting/WsHubs.cs`.

use std::sync::Arc;
use std::time::Duration;

use radio_contracts::text;
use radio_server_data::RadioDb;
use radio_server_encoders::BoxFuture;

use super::{StationRuntime, StationRuntimeObserver};
use crate::support::Lock;
use crate::ws_hub::WsHub;

/// Un [`WsHub`] par station a l'antenne dans ce processus (ADR-0049) : cree quand la station demarre, ferme avant qu'elle ne s'arrete.
pub struct WsHubs {
    period: Duration,
    db: RadioDb,
    state: Lock<State>,
}

#[derive(Default)]
struct State {
    hubs: Vec<Arc<WsHub>>,
    started: bool,
    disposed: bool,
}

/// Ce que l'arret du serveur laisse aux fermetures en cours.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);

fn is(hub: &WsHub, code: &str) -> bool {
    text::eq_ignore_case(hub.runtime().station_code(), code)
}

impl WsHubs {
    pub fn new(period: Duration, db: &RadioDb) -> Self {
        Self {
            period,
            db: db.clone(),
            state: Lock::default(),
        }
    }

    pub fn get(&self, code: &str) -> Option<Arc<WsHub>> {
        self.state.lock().hubs.iter().find(|hub| is(hub, code)).cloned()
    }

    /// Le hub de la seule station ; `None` s'il y en a plusieurs.
    pub fn single(&self) -> Option<Arc<WsHub>> {
        match self.state.lock().hubs.as_slice() {
            [hub] => Some(Arc::clone(hub)),
            _ => None,
        }
    }

    pub fn all(&self) -> Vec<Arc<WsHub>> {
        self.state.lock().hubs.clone()
    }

    /// Les hubs ne diffusent qu'une fois l'API a l'ecoute.
    pub fn start(&self) {
        let hubs = {
            let mut state = self.state.lock();
            state.started = true;
            state.hubs.clone()
        };
        for hub in hubs {
            hub.start();
        }
    }

    pub async fn dispose(&self) {
        let hubs = {
            let mut state = self.state.lock();
            state.disposed = true;
            std::mem::take(&mut state.hubs)
        };
        for hub in &hubs {
            hub.dispose().await;
        }
        let closed = async {
            for hub in &hubs {
                hub.closed().await;
            }
        };
        let _ = tokio::time::timeout(CLOSE_TIMEOUT, closed).await;
    }
}

impl StationRuntimeObserver for WsHubs {
    fn on_started(&self, runtime: Arc<StationRuntime>) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            let hub = Arc::new(WsHub::new(Arc::clone(&runtime), self.period, Some(&self.db)));
            let (previous, start) = {
                let mut state = self.state.lock();
                if state.disposed {
                    return;
                }
                let place = state.hubs.iter().position(|hub| is(hub, runtime.station_code()));
                let previous = match place {
                    Some(place) => Some(std::mem::replace(&mut state.hubs[place], Arc::clone(&hub))),
                    None => {
                        state.hubs.push(Arc::clone(&hub));
                        None
                    }
                };
                (previous, state.started)
            };
            if start {
                hub.start();
            }
            if let Some(previous) = previous {
                previous.close_for_station_stop().await;
            }
        })
    }

    fn on_stopping(&self, runtime: Arc<StationRuntime>) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            let hub = {
                let mut state = self.state.lock();
                let place = state.hubs.iter().position(|hub| Arc::ptr_eq(hub.runtime(), &runtime));
                place.map(|place| state.hubs.remove(place))
            };
            if let Some(hub) = hub {
                hub.close_for_station_stop().await;
            }
        })
    }
}
