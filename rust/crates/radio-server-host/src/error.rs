//! Ce qui arrete une commande, et la facon de le dire.

use std::fmt;

use radio_audio::AudioError;
use radio_contracts::ArgumentError;
use radio_server_api::ApiError;
use radio_server_core::CoreError;
use radio_server_core::scheduling::SchedulingError;
use radio_server_data::DbError;
use radio_server_data::scanning::ScanError;

#[derive(Debug)]
pub enum HostError {
    Api(ApiError),
    /// Une panne d'un autre type : son nom dans la version C#, et son texte.
    Other(&'static str, String),
}

pub type Result<T> = std::result::Result<T, HostError>;

impl HostError {
    pub fn argument(text: impl Into<String>) -> Self {
        CoreError::Argument(text.into()).into()
    }

    pub fn invalid(text: impl Into<String>) -> Self {
        CoreError::InvalidOperation(text.into()).into()
    }

    /// Un refus attendu (un droit mal ecrit, le dernier super administrateur), pas une panne.
    pub fn is_refusal(&self) -> bool {
        let argument = matches!(
            self,
            HostError::Api(ApiError::Core(CoreError::Argument(_)) | ApiError::Permission(_))
        );
        argument || self.is_invalid_operation()
    }

    pub fn is_invalid_operation(&self) -> bool {
        matches!(
            self,
            HostError::Api(ApiError::Core(
                CoreError::InvalidOperation(_) | CoreError::Db(DbError::InvalidOperation(_))
            ))
        )
    }

    fn type_name(&self) -> &'static str {
        match self {
            HostError::Other(name, _) => name,
            HostError::Api(ApiError::Core(error)) => match error {
                CoreError::Argument(_) | CoreError::Db(DbError::Config(_)) => "System.ArgumentException",
                CoreError::InvalidOperation(_) | CoreError::Db(DbError::InvalidOperation(_)) => "System.InvalidOperationException",
                CoreError::Format(_) => "System.FormatException",
                CoreError::NotFound(_) => "System.Collections.Generic.KeyNotFoundException",
                CoreError::Io(_) => "System.IO.IOException",
                CoreError::Db(_) => "Base de donnees",
            },
            HostError::Api(_) => "Refus",
        }
    }
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HostError::Api(error) => error.fmt(f),
            HostError::Other(_, text) => f.write_str(text),
        }
    }
}

/// Avec la nature de la panne, pour le journal.
pub struct Detailed<'a>(pub &'a HostError);

impl fmt::Display for Detailed<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.0.type_name(), self.0)
    }
}

impl From<ApiError> for HostError {
    fn from(error: ApiError) -> Self {
        HostError::Api(error)
    }
}

impl From<CoreError> for HostError {
    fn from(error: CoreError) -> Self {
        HostError::Api(error.into())
    }
}

impl From<DbError> for HostError {
    fn from(error: DbError) -> Self {
        HostError::Api(error.into())
    }
}

impl From<SchedulingError> for HostError {
    fn from(error: SchedulingError) -> Self {
        HostError::Api(error.into())
    }
}

impl From<ArgumentError> for HostError {
    fn from(error: ArgumentError) -> Self {
        CoreError::from(error).into()
    }
}

impl From<ScanError> for HostError {
    fn from(error: ScanError) -> Self {
        match error {
            ScanError::Db(error) => error.into(),
            ScanError::Io(error) => error.into(),
            ScanError::Canceled => HostError::Other("System.OperationCanceledException", error.to_string()),
        }
    }
}

impl From<AudioError> for HostError {
    fn from(error: AudioError) -> Self {
        let text = error.to_string();
        match error {
            AudioError::InvalidArgument(_) => HostError::argument(text),
            AudioError::InvalidOperation(_) => HostError::invalid(text),
            AudioError::NotSupported(_) => HostError::Other("System.NotSupportedException", text),
            AudioError::Disposed(_) => HostError::Other("System.ObjectDisposedException", text),
            AudioError::FileNotFound { .. } => HostError::Other("System.IO.FileNotFoundException", text),
            AudioError::InvalidData(_) => HostError::Other("System.IO.InvalidDataException", text),
            AudioError::Io { .. } => HostError::Other("System.IO.IOException", text),
            AudioError::Canceled => HostError::Other("System.OperationCanceledException", text),
        }
    }
}

impl From<std::io::Error> for HostError {
    fn from(error: std::io::Error) -> Self {
        CoreError::from(error).into()
    }
}
