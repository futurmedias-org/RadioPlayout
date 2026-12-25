//! Piges vues du poste. Porte de `IAircheckStore.cs`.

use std::path::Path;

use async_trait::async_trait;
use chrono::NaiveDate;
use radio_contracts::{AircheckDayDto, AircheckSettingsDto};

use crate::error::Result;
use crate::runtime::Progress;

/// Les heures enregistrées par le logger d'antenne du serveur (liste par journée), le téléchargement d'une heure vers un fichier local avec progression, la rétention et la qualité.
/// Implémenté par l'API, et en mémoire pour la démonstration.
#[async_trait]
pub trait AircheckStore: Send + Sync {
    /// Journées (date locale de la station) de `from` à `to` incluses qui ont au moins une pige, la plus récente en premier.
    async fn list(&self, from: NaiveDate, to: NaiveDate) -> Result<Vec<AircheckDayDto>>;

    /// Télécharge la pige d'une heure vers `target` (écriture atomique, reprise d'un « .part » interrompu), `progress` = part reçue (0..1). Erreur pour l'heure en cours d'enregistrement
    /// (409 côté serveur) et pour une heure sans fichier (404).
    async fn download(&self, date: NaiveDate, hour: i32, target: &Path, progress: Option<&Progress<f64>>) -> Result<()>;

    /// Copie locale pour l'écoute au casque (droit piges.ecouter, contrat 1.21) ; un magasin qui ne fait pas la différence télécharge.
    async fn fetch_for_listening(&self, date: NaiveDate, hour: i32, target: &Path, progress: Option<&Progress<f64>>) -> Result<()> {
        self.download(date, hour, target, progress).await
    }

    async fn settings(&self) -> Result<AircheckSettingsDto>;

    /// 1 à 365 jours ; qualité parmi `aircheck_conventions::BITRATE_CHOICES`, `None` = inchangée. Un seul envoi pour les deux réglages, appliqués à la prochaine heure ronde.
    async fn save_settings(&self, retention_days: i32, bitrate_kbps: Option<i32>) -> Result<AircheckSettingsDto>;
}
