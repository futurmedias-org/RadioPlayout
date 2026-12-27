//! Version du poste telle qu'affichee (ecran de connexion, Parametres) : trois nombres,
//! et le suffixe d'une version d'essai (« 0.7.0-rc.1 »).

use std::sync::{PoisonError, RwLock};

static CURRENT: RwLock<Option<String>> = RwLock::new(None);

pub fn current() -> String {
    let current = CURRENT.read().unwrap_or_else(PoisonError::into_inner);
    current.clone().unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned())
}

/// Le poste annonce sa version au lancement : celle que l'installateur connait.
pub fn announce(version: &str) {
    *CURRENT.write().unwrap_or_else(PoisonError::into_inner) = Some(displayed(version));
}

fn displayed(version: &str) -> String {
    let (numbers, suffix) = version.split_at(version.find('-').unwrap_or(version.len()));
    let three = numbers.split('.').take(3).collect::<Vec<_>>().join(".");
    three + suffix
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

#[cfg(test)]
mod tests {
    use super::displayed;

    #[test]
    fn three_numbers_and_the_suffix_of_a_trial_version_are_shown() {
        assert_eq!(displayed("0.6.0"), "0.6.0");
        assert_eq!(displayed("0.6.0.0"), "0.6.0");
        assert_eq!(displayed("0.7.0-rc.1"), "0.7.0-rc.1");
    }
}
