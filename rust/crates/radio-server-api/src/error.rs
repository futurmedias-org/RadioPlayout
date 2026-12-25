//! Erreur d'un service de l'API : la nature de l'exception du C#, dont la route tire son code HTTP.

use radio_contracts::permission_catalog;
use radio_server_core::CoreError;
use radio_server_core::scheduling::SchedulingError;
use radio_server_data::{DbError, TransactionError};

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    /// Erreurs du coeur : 400, 404, 409, ou une panne.
    #[error(transparent)]
    Core(#[from] CoreError),
    /// `AccountPermissionException` : l'auteur n'a pas ce droit (403 permission_denied).
    #[error("Votre compte n'a pas le droit « {} ».", permission_catalog::label_of(.0))]
    Permission(&'static str),
    /// `EscalationException` : l'auteur accorderait ce qu'il ne detient pas, ou touche a un super administrateur sans en etre un (403).
    #[error("{0}")]
    Escalation(String),
    /// `TotpKeyUnavailableException` : aucune cle de chiffrement, un secret de telephone ne s'ecrit jamais en clair (503).
    #[error("{0}")]
    TotpKeyUnavailable(String),
    /// `OperationRefusedException` : refus avec son propre titre (400).
    #[error("{detail}")]
    Refused { title: &'static str, detail: String },
}

pub type Result<T> = std::result::Result<T, ApiError>;

impl ApiError {
    pub(crate) fn argument(text: impl Into<String>) -> Self {
        ApiError::Core(CoreError::Argument(text.into()))
    }

    pub(crate) fn invalid(text: impl Into<String>) -> Self {
        ApiError::Core(CoreError::InvalidOperation(text.into()))
    }

    pub(crate) fn refused(title: &'static str, detail: impl Into<String>) -> Self {
        ApiError::Refused {
            title,
            detail: detail.into(),
        }
    }
}

impl From<DbError> for ApiError {
    fn from(error: DbError) -> Self {
        ApiError::Core(CoreError::Db(error))
    }
}

/// Pour qui ne distingue pas ces refus : 409 ordinaire.
impl From<SchedulingError> for ApiError {
    fn from(error: SchedulingError) -> Self {
        ApiError::Core(error.into())
    }
}

/// Un refus annule la transaction sans la rejouer ; une panne passagere de la base la rejoue.
impl TransactionError for ApiError {
    fn db_error(&self) -> Option<&DbError> {
        match self {
            ApiError::Core(CoreError::Db(error)) => Some(error),
            _ => None,
        }
    }
}

/// Nature d'une panne pour un journal qui ne recopie pas son texte (`ex.GetType().Name`).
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
