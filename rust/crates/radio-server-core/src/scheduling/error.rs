//! Erreurs de la programmation que l'appelant doit distinguer d'un simple refus.

use radio_server_data::{DbError, TransactionError};

use crate::error::CoreError;

/// Resultat d'une operation de programmation, en [`CoreError`] si rien d'autre n'est dit.
pub type Result<T, E = CoreError> = std::result::Result<T, E>;

/// Une erreur des operations de programmation ; toutes deviennent un refus ordinaire ([`CoreError::InvalidOperation`]) pour qui ne les distingue pas.
#[derive(Debug, thiserror::Error)]
pub enum SchedulingError {
    /// `GenerationBusyException` : une generation est deja en cours pour la station ; le texte dit qui la tient et depuis quand (HTTP 409).
    #[error("{0}")]
    GenerationBusy(String),
    /// `LoadedHourFreeException` : l'heure est deja dans la playlist d'antenne ; la rendre libre passe par le chargeur (`LogLoader`).
    #[error("{0}")]
    LoadedHourFree(String),
    /// `ScreenMoveCutException` : le deplacement d'un ecran couperait un titre en fondu ; l'operateur doit choisir (HTTP 409, code dedie).
    #[error("{0}")]
    ScreenMoveCut(String),
    #[error(transparent)]
    Core(#[from] CoreError),
}

impl From<DbError> for SchedulingError {
    fn from(error: DbError) -> Self {
        SchedulingError::Core(error.into())
    }
}

impl From<SchedulingError> for CoreError {
    fn from(error: SchedulingError) -> Self {
        match error {
            SchedulingError::Core(error) => error,
            SchedulingError::GenerationBusy(text) | SchedulingError::LoadedHourFree(text) | SchedulingError::ScreenMoveCut(text) => {
                CoreError::InvalidOperation(text)
            }
        }
    }
}

impl TransactionError for SchedulingError {
    fn db_error(&self) -> Option<&DbError> {
        match self {
            SchedulingError::Core(error) => error.db_error(),
            _ => None,
        }
    }
}
