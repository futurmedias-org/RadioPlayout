//! Version du poste telle qu'affichee (ecran de connexion, Parametres) : trois nombres.

use std::sync::{PoisonError, RwLock};

static CURRENT: RwLock<Option<String>> = RwLock::new(None);

pub fn current() -> String {
    let current = CURRENT.read().unwrap_or_else(PoisonError::into_inner);
    current.clone().unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned())
}

/// Le poste annonce sa version au lancement : celle que l'installateur connait.
pub fn announce(version: &str) {
    let three = version.split('.').take(3).collect::<Vec<_>>().join(".");
    *CURRENT.write().unwrap_or_else(PoisonError::into_inner) = Some(three);
}

static SYSTEM: RwLock<Option<String>> = RwLock::new(None);

/// Nom du systeme, pour Aide › À propos.
pub fn system() -> String {
    let system = SYSTEM.read().unwrap_or_else(PoisonError::into_inner);
    system.clone().unwrap_or_else(|| std::env::consts::OS.to_owned())
}

/// Le poste annonce au lancement le systeme et sa version (« Microsoft Windows 10.0.26100 »).
pub fn announce_system(description: &str) {
    *SYSTEM.write().unwrap_or_else(PoisonError::into_inner) = Some(description.trim().to_owned());
}
