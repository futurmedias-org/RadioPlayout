//! Piges via l'API du serveur. Porte de `ApiAircheckStore.cs`.

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::NaiveDate;
use radio_contracts::{AircheckDayDto, AircheckSettingsDto, AircheckSettingsUpdateDto};

use super::api_client::ApiClient;
use crate::aircheck_store::AircheckStore;
use crate::error::Result;
use crate::runtime::Progress;

/// Liste, téléchargement en flux (sans délai global, reprise par plage HTTP), rétention et qualité.
#[derive(Debug, Clone)]
pub struct ApiAircheckStore {
    api: Arc<ApiClient>,
    base: String,
}

impl ApiAircheckStore {
    pub fn new(api: Arc<ApiClient>, station_code: &str) -> Self {
        ApiAircheckStore {
            api,
            base: format!("/api/stations/{station_code}/airchecks"),
        }
    }
}

#[async_trait]
impl AircheckStore for ApiAircheckStore {
    async fn list(&self, from: NaiveDate, to: NaiveDate) -> Result<Vec<AircheckDayDto>> {
        self.api.get(&format!("{}?from={from}&to={to}", self.base)).await
    }

    async fn download(&self, date: NaiveDate, hour: i32, target: &Path, progress: Option<&Progress<f64>>) -> Result<()> {
        self.api
            .download_file(&format!("{}/{date}/{hour}", self.base), target, progress)
            .await
    }

    /// `?ecoute=true` : le serveur juge piges.ecouter et note une écoute ; un serveur de moins de 1.21 l'ignore.
    async fn fetch_for_listening(&self, date: NaiveDate, hour: i32, target: &Path, progress: Option<&Progress<f64>>) -> Result<()> {
        self.api
            .download_file(&format!("{}/{date}/{hour}?ecoute=true", self.base), target, progress)
            .await
    }

    async fn settings(&self) -> Result<AircheckSettingsDto> {
        self.api.get(&format!("{}/settings", self.base)).await
    }

    async fn save_settings(&self, retention_days: i32, bitrate_kbps: Option<i32>) -> Result<AircheckSettingsDto> {
        let body = AircheckSettingsUpdateDto {
            retention_days,
            bitrate_kbps,
        };
        self.api.put(&format!("{}/settings", self.base), &body).await
    }
}
