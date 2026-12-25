use crate::view_models::PlayoutMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlertKind {
    Silence,
    EncoderDown,
    DatabaseLost,
    MissingFile,
    ControlLost,
}

/// Alerte d'antenne : toujours un libelle, la couleur ne porte jamais seule l'information.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlertMessage {
    pub kind: AlertKind,
    pub label: String,
    pub active: bool,
}

/// Demande de changement de mode (clavier, GPIO, API) : le ViewModel principal arbitre.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModeChangeRequest(pub PlayoutMode);
