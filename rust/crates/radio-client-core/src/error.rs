//! Erreurs du poste. Pas d'équivalent dans `src/` : chaque variante reprend une exception du C#, et [`Display`](fmt::Display) donne son message, celui que l'écran montre.

use std::fmt;
use std::io;
use std::sync::Arc;

use radio_audio::AudioError;
use radio_contracts::{ApiErrorDto, GenerationJobDto, api_error_codes};

use crate::generation_tracking::GenerationRunning;

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Erreur renvoyée par l'API (`ApiException`), avec son code HTTP et son message français.
#[derive(Debug, Clone, PartialEq)]
pub struct ApiError {
    pub status: u16,
    pub error: Option<ApiErrorDto>,
    /// Corps reçu, quand ce n'est pas une erreur du contrat.
    pub raw: String,
    /// La session du poste est expirée (`ApiClient::session_expired` a été levé) : une boucle doit s'arrêter, pas réessayer.
    pub is_session_expired: bool,
}

impl ApiError {
    pub fn new(status: u16, error: Option<ApiErrorDto>, raw: impl Into<String>) -> Self {
        ApiError {
            status,
            error,
            raw: raw.into(),
            is_session_expired: false,
        }
    }

    /// Code stable de l'erreur (contrat 1.15, [`api_error_codes`]) ; `None` quand le serveur n'en donne pas (serveur 1.14, erreur sans code).
    pub fn code(&self) -> Option<&str> {
        self.error.as_ref()?.code.as_deref()
    }

    pub fn is_contract_mismatch(&self) -> bool {
        self.status == 426
    }

    pub fn is_unauthorized(&self) -> bool {
        self.status == 401
    }

    /// 404 « station_not_hosted » (contrat 1.15, ADR-0049 du serveur) : la station existe, mais son antenne ne tourne pas sur ce serveur (arrêtée, en démarrage, en attente, en erreur, ou
    /// tenue par un autre serveur). C'est un état de la station, pas une panne du serveur : le serveur a répondu. Une station inconnue reste un 404 sans code.
    pub fn is_station_not_hosted(&self) -> bool {
        self.status == 404 && self.code() == Some(api_error_codes::STATION_NOT_HOSTED)
    }

    /// Mot de passe bon, deuxième étape attendue (contrat 1.20) : code du téléphone, ou appli à relier. Reconnue seulement avec son code d'erreur et son défi.
    pub fn is_second_factor_required(&self) -> bool {
        self.status == 403
            && matches!(
                self.code(),
                Some(api_error_codes::TOTP_REQUIRED | api_error_codes::TOTP_ENROLLMENT_REQUIRED)
            )
            && self
                .error
                .as_ref()
                .and_then(|e| e.challenge.as_deref())
                .is_some_and(|c| !c.is_empty())
    }

    /// La session attend le code du téléphone, redemandé à intervalle régulier (contrat 1.23) : rien n'a été changé, le geste reviendra avec le code.
    pub fn is_code_due(&self) -> bool {
        self.status == 403 && self.code() == Some(api_error_codes::TOTP_SESSION_REQUIRED)
    }

    /// Session terminée sur le serveur (contrat 1.23 : déconnexion, jeton de renouvellement expiré, mot de passe changé) : il faut le mot de passe.
    pub fn is_session_ended(&self) -> bool {
        self.status == 401 && self.code() == Some(api_error_codes::SESSION_ENDED)
    }

    /// Raison lisible d'un 404 « station_not_hosted » : le détail du serveur sans le rappel du code et de l'état (« TEST : arrêtée — station désactivée » → « station désactivée »), le
    /// détail entier sinon ; `None` pour une autre erreur.
    pub fn not_hosted_reason(&self) -> Option<&str> {
        if !self.is_station_not_hosted() {
            return None;
        }
        let detail = self.error.as_ref()?.detail.as_deref()?.trim();
        if detail.is_empty() {
            return None;
        }
        Some(match detail.split_once(" — ") {
            Some((_, reason)) if !reason.is_empty() => reason.trim(),
            _ => detail,
        })
    }

    /// 502, 503 ou 504 sans erreur du contrat, 404 / 405 sans corps du contrat : voir les magasins.
    pub(crate) fn is_missing_route(&self) -> bool {
        self.status == 404 && self.error.is_none()
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.error {
            None => write!(f, "HTTP {} : {}", self.status, self.raw),
            Some(e) => match &e.detail {
                None => f.write_str(&e.error),
                Some(detail) => write!(f, "{} : {detail}", e.error),
            },
        }
    }
}

impl std::error::Error for ApiError {}

/// Tout ce qui peut échouer dans le poste. L'annulation par l'appelant n'y figure pas : on annule en lâchant le futur ou par [`crate::runtime::Task::cancel`], et rien ne revient alors.
#[derive(Debug, Clone)]
pub enum Error {
    /// Le serveur a répondu par une erreur (`ApiException`).
    Api(Box<ApiError>),
    /// Le certificat du serveur a été refusé par la politique du poste (`CertificateRejectedException`) : le message est celui à montrer à l'opérateur, tel quel.
    CertificateRejected(String),
    /// Liaison impossible ou coupée (`HttpRequestException`).
    Http(String),
    /// Lecture ou écriture d'un fichier (`IOException`, `UnauthorizedAccessException`), ou réponse interrompue.
    Io(Arc<io::Error>),
    /// Fichier absent (`FileNotFoundException`), avec la phrase du C#.
    FileNotFound(String),
    /// JSON illisible (`JsonException`).
    Json(String),
    /// Délai dépassé sans que l'appelant ait rien annulé (`OperationCanceledException`).
    Timeout(String),
    /// Le magasin ou le serveur ne sait pas faire (`NotSupportedException`).
    NotSupported(String),
    /// Appel impossible dans l'état courant (`InvalidOperationException`).
    InvalidOperation(String),
    /// Argument refusé (`ArgumentException`).
    InvalidArgument(String),
    /// Refus : une génération tourne déjà pour la station.
    GenerationInProgress(Box<GenerationRunning>),
    /// La génération suivie s'est arrêtée en route sur le serveur : la tâche dit pourquoi et ce qui est déjà écrit.
    GenerationInterrupted(Box<GenerationJobDto>),
    /// Le poste ne sait pas ce qu'est devenue une génération : jamais « refusée », le serveur l'a peut-être faite, ou la fait encore.
    GenerationOutcomeUnknown(String),
    /// Une édition du LOG est partie sans réponse du serveur : elle a peut-être abouti. Le poste le dit et relit l'heure ; il n'affiche jamais « refusé ».
    LogEditOutcomeUnknown(String),
    /// Le retrait groupé de lignes du log n'a pas eu de réponse (contrat 1.32) : les lignes sont peut-être retirées.
    LogRemovalUnknown,
    /// La suppression d'une séquence musicale n'a pas eu de réponse (contrat 1.28) : la séquence est peut-être supprimée.
    SequenceDeleteUnknown,
    /// Gestion des comptes : message français complet, code HTTP quand il vient du serveur.
    UserAdmin { message: String, status: Option<u16> },
    /// Traitement intégré et sorties : message français complet, code HTTP quand il vient du serveur.
    StereoTool { message: String, status: Option<u16> },
    /// Moteur audio.
    Audio(Arc<AudioError>),
}

impl Error {
    /// L'erreur de l'API, si c'en est une.
    pub fn api(&self) -> Option<&ApiError> {
        match self {
            Error::Api(e) => Some(e),
            _ => None,
        }
    }

    /// `HttpRequestException` : liaison impossible, certificat refusé compris.
    pub fn is_http(&self) -> bool {
        matches!(self, Error::Http(_) | Error::CertificateRejected(_))
    }

    /// Échec de transport (pas une réponse du serveur) : réseau, liaison coupée, délai du poste dépassé. Le serveur a pu recevoir la demande et la traiter.
    pub fn is_transport(&self) -> bool {
        self.is_http() || matches!(self, Error::Io(_) | Error::FileNotFound(_) | Error::Timeout(_))
    }

    pub(crate) fn timeout() -> Self {
        Error::Timeout("The operation was canceled.".to_owned())
    }
}

/// Message d'une erreur du système sans le « (os error N) » que Rust ajoute.
pub(crate) fn io_message(e: &io::Error) -> String {
    let text = e.to_string();
    match text.rfind(" (os error ") {
        Some(at) if text.ends_with(')') => text[..at].to_owned(),
        _ => text,
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Api(e) => e.fmt(f),
            Error::Io(e) => f.write_str(&io_message(e)),
            Error::CertificateRejected(m)
            | Error::Http(m)
            | Error::FileNotFound(m)
            | Error::Json(m)
            | Error::Timeout(m)
            | Error::NotSupported(m)
            | Error::InvalidOperation(m)
            | Error::InvalidArgument(m)
            | Error::GenerationOutcomeUnknown(m)
            | Error::LogEditOutcomeUnknown(m)
            | Error::UserAdmin { message: m, .. }
            | Error::StereoTool { message: m, .. } => f.write_str(m),
            Error::GenerationInProgress(running) => f.write_str(&running.message),
            Error::GenerationInterrupted(job) => f.write_str(job.error.as_deref().unwrap_or("génération interrompue sur le serveur")),
            Error::LogRemovalUnknown => f.write_str(crate::log_removal_outcome::NO_ANSWER),
            Error::SequenceDeleteUnknown => f.write_str(crate::sequence_delete_outcome::NO_ANSWER),
            Error::Audio(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for Error {}

impl From<ApiError> for Error {
    fn from(e: ApiError) -> Self {
        Error::Api(Box::new(e))
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Io(Arc::new(e))
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error::Json(e.to_string())
    }
}

impl From<AudioError> for Error {
    fn from(e: AudioError) -> Self {
        Error::Audio(Arc::new(e))
    }
}
