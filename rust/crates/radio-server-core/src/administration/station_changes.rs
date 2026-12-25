//! Porte de `StationChanges` (`Administration/StationAdminService.cs`).
//!
//! Signal en memoire du processus : une station vient d'etre creee, modifiee (nom, fuseau, activation) ou supprimee par ce processus (administration web,
//! API, ligne de commande lancee ici). Le gestionnaire multi-stations (ADR-0049) s'y abonne pour reagir tout de suite ; ce qui vient d'un autre processus
//! est vu par sa relecture periodique de la table des stations.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::support::lock;

type Handler = Arc<dyn Fn(&str) + Send + Sync>;

static HANDLERS: Mutex<Vec<(u64, Handler)>> = Mutex::new(Vec::new());
static NEXT: AtomicU64 = AtomicU64::new(0);

/// Abonnement ; l'abandonner y met fin.
#[must_use = "l'abonnement prend fin quand cette valeur est abandonnee"]
pub struct Subscription(u64);

impl Drop for Subscription {
    fn drop(&mut self) {
        lock(&HANDLERS).retain(|(id, _)| *id != self.0);
    }
}

/// `handler` recoit le code de la station ; il est appele par celui qui l'a changee, et ne doit pas attendre.
pub fn subscribe(handler: impl Fn(&str) + Send + Sync + 'static) -> Subscription {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    lock(&HANDLERS).push((id, Arc::new(handler)));
    Subscription(id)
}

pub fn raise(station_code: &str) {
    let handlers: Vec<Handler> = lock(&HANDLERS).iter().map(|(_, handler)| Arc::clone(handler)).collect();
    for handler in handlers {
        handler(station_code);
    }
}
