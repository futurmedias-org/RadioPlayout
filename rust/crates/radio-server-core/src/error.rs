//! Erreur commune des services : la nature de l'exception du C#, dont l'API tire son code HTTP.

use std::io;

use radio_contracts::ArgumentError;
use radio_server_data::{DbError, TransactionError};

/// Ce qu'un service rend d'autre que son resultat. Le texte est celui du C#, a montrer tel quel.
#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    /// `ArgumentException` : demande incorrecte (HTTP 400).
    #[error("{0}")]
    Argument(String),
    /// `FormatException` : un contenu illisible (HTTP 400, sous son propre titre).
    #[error("{0}")]
    Format(String),
    /// `InvalidOperationException` : demande juste, mais impossible dans l'etat actuel (HTTP 409).
    #[error("{0}")]
    InvalidOperation(String),
    /// `KeyNotFoundException` : ce que la demande cite n'existe pas (HTTP 404).
    #[error("{0}")]
    NotFound(String),
    /// `IOException` et `UnauthorizedAccessException`, avec un texte lisible.
    #[error("{0}")]
    Io(#[from] io::Error),
    /// Erreur de la base.
    #[error("{0}")]
    Db(#[from] DbError),
}

impl CoreError {
    pub(crate) fn argument(text: impl Into<String>) -> Self {
        CoreError::Argument(text.into())
    }

    pub(crate) fn invalid(text: impl Into<String>) -> Self {
        CoreError::InvalidOperation(text.into())
    }
}

impl From<ArgumentError> for CoreError {
    fn from(error: ArgumentError) -> Self {
        CoreError::Argument(error.0)
    }
}

/// Une erreur du metier annule la transaction sans la rejouer ; une panne passagere de la base la rejoue.
impl TransactionError for CoreError {
    fn db_error(&self) -> Option<&DbError> {
        match self {
            CoreError::Db(error) => Some(error),
            _ => None,
        }
    }
}

pub type Result<T> = std::result::Result<T, CoreError>;

/// Nature d'une erreur de la base pour un journal qui ne recopie pas son texte (`ex.GetType().Name`).
pub(crate) fn db_error_name(error: &DbError) -> &'static str {
    match error {
        DbError::Connection(_) | DbError::Query(_) => "DbException",
        DbError::Update(_) => "DbUpdateException",
        DbError::Concurrency => "DbUpdateConcurrencyException",
        DbError::ReadOnly(_) => "ReadOnlyViolationException",
        DbError::Timeout(_) => "TimeoutException",
        DbError::InvalidOperation(_) => "InvalidOperationException",
        DbError::Config(_) => "ArgumentException",
    }
}
