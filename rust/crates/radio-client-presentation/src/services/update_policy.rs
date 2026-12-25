//! Regles de mise a jour du poste (ADR-0037) : quand verifier, quoi faire d'une version telechargee, et ce qui s'affiche. Une antenne ouverte ne redemarre
//! jamais toute seule : le paquet attend la sortie du poste.

use radio_contracts::DateTime;
use radio_ui::bindable_enum;

bindable_enum! {
    /// Etape du cycle de mise a jour.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub enum UpdateStage {
        #[default]
        Idle,
        Checking,
        UpToDate,
        /// Une version plus recente est dans le flux ; le telechargement va demarrer.
        Available,
        Downloading,
        /// Paquet telecharge et verifie : reste a l'appliquer.
        Downloaded,
        Failed,
    }
}

/// Ce que le poste doit faire maintenant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateAction {
    None,
    /// Lancement hors installateur : aucune verification ; le dire dans Parametres seulement.
    ReportNotInstalled,
    /// Aucune adresse de flux ; le dire dans Parametres seulement.
    ReportNoFeed,
    Download,
    /// Telechargee alors qu'aucune antenne n'est ouverte.
    OfferRestart,
    /// Telechargee pendant qu'une antenne est ouverte, ou remise a plus tard : appliquee a la sortie, jamais de relance automatique.
    ApplyAtExit,
    /// Journal et Parametres seulement, jamais bloquant.
    LogError,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpdateSituation {
    pub is_installed: bool,
    pub has_feed: bool,
    pub stage: UpdateStage,
    pub antenna_open: bool,
    pub postponed: bool,
}

/// Periode des verifications en session ; la premiere a lieu au lancement.
pub const CHECK_INTERVAL: chrono::TimeDelta = chrono::TimeDelta::hours(6);

pub fn decide(s: &UpdateSituation) -> UpdateAction {
    if !s.is_installed {
        return UpdateAction::ReportNotInstalled;
    }
    if !s.has_feed {
        return UpdateAction::ReportNoFeed;
    }
    match s.stage {
        UpdateStage::Failed => UpdateAction::LogError,
        UpdateStage::Available => UpdateAction::Download,
        UpdateStage::Downloaded if s.antenna_open || s.postponed => UpdateAction::ApplyAtExit,
        UpdateStage::Downloaded => UpdateAction::OfferRestart,
        _ => UpdateAction::None,
    }
}

/// Une verification est due si aucune n'a eu lieu, ou si la derniere est trop ancienne.
pub fn is_check_due(last_check: Option<DateTime>, now: DateTime) -> bool {
    last_check.is_none_or(|last| now - last >= CHECK_INTERVAL)
}

/// Ligne de l'ecran de connexion.
pub fn status_line(stage: UpdateStage, current: &str, available: Option<&str>, progress: i32, error: Option<&str>) -> String {
    let available = available.unwrap_or_default();
    match stage {
        UpdateStage::Checking => "Recherche de mise à jour…".to_owned(),
        UpdateStage::Available => format!("Mise à jour {current} → {available} disponible : téléchargement…"),
        UpdateStage::Downloading => format!("Mise à jour {current} → {available} disponible : téléchargement… {progress} %"),
        UpdateStage::Downloaded => format!("Mise à jour {current} → {available} téléchargée."),
        UpdateStage::UpToDate => format!("Poste à jour ({current})."),
        UpdateStage::Failed => format!("Vérification des mises à jour impossible : {}", error.unwrap_or_default()),
        UpdateStage::Idle => String::new(),
    }
}
