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
