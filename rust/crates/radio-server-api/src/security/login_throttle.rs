//! Porte de `Security/LoginThrottle.cs`.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Weak};

use chrono::TimeDelta;
use radio_contracts::{DateTime, text};
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

use crate::support::{Clock, Lock, system_clock};

/// Seuils de la limitation des tentatives de connexion (poste et administration web, ADR-0044).
#[derive(Clone, Debug)]
pub struct LoginThrottleOptions {
    /// Echecs toleres pour un meme compte depuis une meme adresse dans la fenetre, avant blocage du couple.
    pub max_failures_per_account: usize,
    /// Echecs toleres depuis une meme adresse, tous comptes confondus, avant blocage de l'adresse.
    pub max_failures_per_address: usize,
    pub window: TimeDelta,
    pub lock_for: TimeDelta,
}

impl Default for LoginThrottleOptions {
    fn default() -> Self {
        Self {
            max_failures_per_account: 5,
            max_failures_per_address: 20,
            window: TimeDelta::minutes(15),
            lock_for: TimeDelta::minutes(15),
        }
    }
}

/// Limitation des tentatives de connexion, partagee par `POST /api/auth/login` et la page de connexion de l'administration web : au-dela du seuil d'un meme
/// couple adresse et compte, ou d'une meme adresse, dans la fenetre, les essais suivants sont refuses (429) sans meme verifier le mot de passe. Pas de blocage
/// d'un compte pour toutes les adresses : un tiers pourrait sinon fermer la porte a l'administrateur. Une connexion reussie efface les echecs du couple. En
/// memoire : un redemarrage remet les compteurs a zero.
///
/// Un essai se fait sous [`turn`](Self::turn) : lire l'attente, verifier et noter l'echec forment un tout. Sans lui, des essais envoyes ensemble passeraient
/// tous avant que le premier echec ne soit note, et le seuil ne limiterait rien.
pub struct LoginThrottle {
    options: LoginThrottleOptions,
    now: Clock,
    buckets: Lock<HashMap<String, Bucket>>,
    turns: Lock<HashMap<String, Weak<AsyncMutex<()>>>>,
}

#[derive(Default)]
struct Bucket {
    failures: VecDeque<DateTime>,
    locked_until: Option<DateTime>,
}

fn address_key(address: Option<&str>) -> String {
    format!("a:{}", address.unwrap_or("?"))
}

fn account_key(address: Option<&str>, username: &str) -> String {
    // Un nom de compte tient en 64 caracteres : au-dela, la suite ne ferait que remplir la memoire.
    let name = text::truncate(username.trim(), 128).to_lowercase();
    format!("u:{}|{name}", address.unwrap_or("?"))
}

impl LoginThrottle {
    pub fn new(options: LoginThrottleOptions) -> Self {
        Self::with_clock(options, system_clock())
    }

    pub fn with_clock(options: LoginThrottleOptions, now: Clock) -> Self {
        Self {
            options,
            now,
            buckets: Lock::new(HashMap::new()),
            turns: Lock::new(HashMap::new()),
        }
    }

    /// Attend le tour de cette adresse : un seul essai a la fois, jusqu'a ce que le jeton soit rendu.
    pub async fn turn(&self, address: Option<&str>) -> OwnedMutexGuard<()> {
        let turn = {
            let mut turns = self.turns.lock();
            if turns.len() > 1000 {
                turns.retain(|_, turn| turn.strong_count() > 0);
            }
            let slot = turns.entry(address_key(address)).or_default();
            match slot.upgrade() {
                Some(turn) => turn,
                None => {
                    let turn = Arc::new(AsyncMutex::new(()));
                    *slot = Arc::downgrade(&turn);
                    turn
                }
            }
        };
        turn.lock_owned().await
    }

    /// Temps d'attente restant si la tentative doit etre refusee sans verification ; `None` si elle peut avoir lieu.
    pub fn retry_after(&self, address: Option<&str>, username: &str) -> Option<TimeDelta> {
        let now = (self.now)();
        let buckets = self.buckets.lock();
        [account_key(address, username), address_key(address)]
            .iter()
            .filter_map(|key| buckets.get(key)?.locked_until)
            .filter(|until| *until > now)
            .map(|until| until - now)
            .max()
    }

    /// Note un echec ; vrai si cet echec declenche un blocage.
    pub fn failure(&self, address: Option<&str>, username: &str) -> bool {
        let now = (self.now)();
        let mut buckets = self.buckets.lock();
        let mut locked = false;
        for (key, max) in [
            (account_key(address, username), self.options.max_failures_per_account),
            (address_key(address), self.options.max_failures_per_address),
        ] {
            locked |= self.record(buckets.entry(key).or_default(), max, now);
        }
        if buckets.len() > 10_000 {
            buckets.retain(|_, b| {
                b.locked_until.is_some_and(|until| until >= now)
                    || b.failures.front().is_some_and(|first| now - *first <= self.options.window)
            });
        }
        locked
    }

    /// Connexion reussie : les echecs du couple adresse et compte sont oublies (ceux de l'adresse restent).
    pub fn success(&self, address: Option<&str>, username: &str) {
        self.buckets.lock().remove(&account_key(address, username));
    }

    fn record(&self, bucket: &mut Bucket, max: usize, now: DateTime) -> bool {
        while bucket.failures.front().is_some_and(|first| now - *first > self.options.window) {
            bucket.failures.pop_front();
        }
        bucket.failures.push_back(now);
        if bucket.failures.len() < max.max(1) {
            return false;
        }
        bucket.locked_until = Some(now + self.options.lock_for);
        bucket.failures.clear();
        true
    }

    /// « 3 min », « 45 s » : delai a afficher.
    pub fn describe(wait: TimeDelta) -> String {
        let seconds = Self::seconds(wait);
        if wait >= TimeDelta::seconds(90) {
            format!("{} min", seconds.div_ceil(60))
        } else {
            format!("{} s", seconds.max(1))
        }
    }

    /// Secondes entieres, arrondies vers le haut : la valeur de Retry-After.
    pub fn seconds(wait: TimeDelta) -> u64 {
        let whole = wait.num_seconds().max(0).unsigned_abs();
        whole + u64::from(wait > TimeDelta::seconds(wait.num_seconds()))
    }
}
