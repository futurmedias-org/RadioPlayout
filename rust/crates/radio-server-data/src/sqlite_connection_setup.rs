//! Reglages de chaque connexion SQLite ouverte. L'API, l'ecrivain differe, l'automation et les taches de fond ecrivent en meme temps, chacun sur sa
//! connexion :
//!
//! - `busy_timeout` : une connexion qui trouve le verrou d'ecriture pris attend jusqu'a « Default Timeout » secondes de la chaine de connexion (30
//!   par defaut) au lieu d'echouer tout de suite en « database is locked » ;
//! - journal WAL : les lectures ne bloquent plus l'ecriture ni l'inverse. Le mode est ecrit dans le fichier : une base existante passe en WAL a la
//!   premiere ouverture, ensuite l'instruction ne fait plus rien. Sans effet sur une base en memoire ou sur un systeme de fichiers sans memoire
//!   partagee (partage reseau), qui gardent leur journal.
//!
//! `synchronous` reste a FULL (defaut) : une ligne validee du journal d'antenne survit a une coupure de courant.

use std::time::Duration;

use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode};

pub(crate) fn apply(options: SqliteConnectOptions, timeout_seconds: u64) -> SqliteConnectOptions {
    options
        .busy_timeout(Duration::from_secs(timeout_seconds))
        .journal_mode(SqliteJournalMode::Wal)
}
