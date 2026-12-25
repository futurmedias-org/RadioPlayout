//! Strategie d'execution du fournisseur MariaDB (`EnableRetryOnFailure(5, 2 s)` d'EF) : une panne passagere est retentee, au plus 5 fois, avec un
//! delai croissant borne a 2 secondes. SQLite n'en a pas : l'attente du verrou suffit.

use std::hash::{BuildHasher, RandomState};
use std::time::Duration;

use crate::db_errors::DbError;
use crate::radio_db_context::DbProvider;

const MAX_RETRIES: u32 = 5;
const MAX_DELAY: f64 = 2.0;

#[doc(hidden)]
pub struct Retry {
    provider: DbProvider,
    failures: u32,
}

impl Retry {
    pub(crate) fn new(provider: DbProvider) -> Self {
        Self { provider, failures: 0 }
    }

    /// Attend avant l'essai suivant, ou rend l'erreur quand elle est definitive ou que les essais sont epuises.
    pub(crate) async fn wait(&mut self, error: Option<&DbError>) -> bool {
        let transient = self.provider == DbProvider::MariaDb && error.is_some_and(DbError::is_transient);
        if !transient || self.failures >= MAX_RETRIES {
            return false;
        }
        // Premiere reprise immediate, puis 1 s, 2 s… avec jusqu'a 10 % d'ecart pour ne pas revenir tous ensemble.
        let jitter = (RandomState::new().hash_one(self.failures) % 1000) as f64 / 10_000.0;
        let delay = ((2f64.powi(self.failures as i32) - 1.0) * (1.0 + jitter)).min(MAX_DELAY);
        self.failures += 1;
        if let Some(error) = error {
            tracing::debug!("Base : essai {} apres une panne passagere : {error}", self.failures);
        }
        tokio::time::sleep(Duration::from_secs_f64(delay)).await;
        true
    }
}
