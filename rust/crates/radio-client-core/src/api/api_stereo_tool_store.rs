//! Traitement Stereo Tool intégré et sorties de diffusion par l'API. Porte de `ApiStereoToolStore.cs`.

use std::fs::{self, File};
use std::path::Path;
use std::sync::Arc;

use radio_contracts::{
    BroadcastOutputDto, BroadcastOutputUpsertDto, OutputTestResultDto, StereoToolBypassRequest, StereoToolLicenceRequest,
    StereoToolStatusDto, StereoToolStsUploadResultDto, StereoToolUiTicketDto, text,
};
use url::Url;

use super::api_client::ApiClient;
use super::api_user_admin_store::server_detail;
use crate::error::{ApiError, Error, Result};
use crate::files::escape_data;
use crate::runtime::{Progress, blocking};

/// S/stereotool (contrat 1.7, ADR-0041) : état (tous), bypass, preset, licence et ticket de l'interface web (administrateur). Chaque erreur HTTP devient une [`Error::StereoTool`] en
/// français. Le poste ne s'en sert plus depuis 0.3.4 (ces réglages sont dans l'administration web du serveur) : client typé des tests d'intégration de l'API.
#[derive(Debug, Clone)]
pub struct ApiStereoToolStore {
    api: Arc<ApiClient>,
    base: String,
}

impl ApiStereoToolStore {
    pub fn new(api: Arc<ApiClient>, station_code: &str) -> Self {
        ApiStereoToolStore {
            api,
            base: format!("/api/stations/{}/stereotool", escape_data(station_code)),
        }
    }

    pub async fn status(&self) -> Result<StereoToolStatusDto> {
        guard(self.api.get(&self.base).await)
    }

    pub async fn set_bypass(&self, bypass: bool) -> Result<StereoToolStatusDto> {
        guard(
            self.api
                .post(&format!("{}/bypass", self.base), &StereoToolBypassRequest { bypass })
                .await,
        )
    }

    pub async fn upload_sts(&self, local_path: &Path, progress: Option<&Progress<f64>>) -> Result<StereoToolStsUploadResultDto> {
        let path = local_path.to_owned();
        let (file, length) = blocking(move || {
            let length = fs::metadata(&path)
                .ok()
                .filter(fs::Metadata::is_file)
                .map(|m| m.len())
                .ok_or_else(|| Error::StereoTool {
                    message: format!("Fichier introuvable : {}", path.display()),
                    status: None,
                })?;
            Ok::<_, Error>((File::open(path)?, length))
        })
        .await?;
        let name = local_path.file_name().unwrap_or_default().to_string_lossy();
        let path = format!("{}/sts?fileName={}&length={length}", self.base, escape_data(&name));
        guard(
            self.api
                .post_stream(&path, file, length, progress, "application/octet-stream")
                .await,
        )
    }

    pub async fn download_active_sts(&self, local_path: &Path) -> Result<()> {
        guard(self.api.download_file(&format!("{}/sts", self.base), local_path, None).await)
    }

    pub async fn set_licence(&self, key: &str) -> Result<StereoToolStatusDto> {
        let body = StereoToolLicenceRequest { key: key.to_owned() };
        guard(self.api.put(&format!("{}/licence", self.base), &body).await)
    }

    pub async fn clear_licence(&self) -> Result<StereoToolStatusDto> {
        guard(self.api.delete(&format!("{}/licence", self.base)).await)
    }

    /// Adresse de l'interface web du traitement, avec son ticket.
    pub async fn open_ui(&self) -> Result<Url> {
        let ticket: StereoToolUiTicketDto = guard(self.api.post(&format!("{}/ui-ticket", self.base), &()).await)?;
        self.api
            .base_address()
            .join(&ticket.url)
            .map_err(|e| Error::InvalidOperation(e.to_string()))
    }
}

fn guard<T>(answer: Result<T>) -> Result<T> {
    let failed = |message, status| Error::StereoTool { message, status };
    answer.map_err(|e| match e {
        Error::Api(e) => failed(describe(&e), Some(e.status)),
        Error::CertificateRejected(m) => failed(m, None),
        Error::Http(m) => failed(format!("Serveur injoignable : {m}"), None),
        Error::Json(m) => failed(format!("Réponse du serveur illisible : {m}"), None),
        Error::Timeout(_) => failed("Le serveur ne répond pas (délai dépassé).".to_owned(), None),
        e => e,
    })
}

/// Phrase française pour une erreur du traitement intégré ou des sorties.
pub fn describe(e: &ApiError) -> String {
    let detail = server_detail(e);
    let title = e.error.as_ref().map(|e| e.error.as_str());
    match e.status {
        403 => "Accès refusé : votre compte n'a pas le droit de régler le traitement.".to_owned(),
        401 => "Session expirée : reconnectez-vous.".to_owned(),
        404 => match title {
            Some(title) if title.contains("station non tenue") => "Ce serveur ne tient pas cette station à l'antenne.".to_owned(),
            None => "Ce serveur ne connaît pas encore cette fonction : mettez-le à jour.".to_owned(),
            _ if detail.is_empty() => "Introuvable sur le serveur.".to_owned(),
            _ => format!("{}.", capitalized(&detail)),
        },
        409 => format!("Opération refusée : {detail}"),
        400 => match title {
            Some(title) if !title.is_empty() => format!("{} : {detail}", capitalized(title)),
            _ => format!("Requête refusée : {detail}"),
        },
        426 => "Mettez à jour le poste : le contrat de l'API a changé.".to_owned(),
        _ => format!("Erreur du serveur : {e}"),
    }
}

fn capitalized(sentence: &str) -> String {
    let mut chars = sentence.chars();
    chars
        .next()
        .map(|first| format!("{}{}", text::upper_char(first), chars.as_str()))
        .unwrap_or_default()
}

/// Sorties de diffusion par l'API (S/outputs, contrat 1.7, administrateur) ; client typé des tests d'intégration de l'API.
#[derive(Debug, Clone)]
pub struct ApiBroadcastOutputStore {
    api: Arc<ApiClient>,
    base: String,
}

impl ApiBroadcastOutputStore {
    pub fn new(api: Arc<ApiClient>, station_code: &str) -> Self {
        ApiBroadcastOutputStore {
            api,
            base: format!("/api/stations/{}/outputs", escape_data(station_code)),
        }
    }

    pub async fn list(&self) -> Result<Vec<BroadcastOutputDto>> {
        guard(self.api.get(&self.base).await)
    }

    pub async fn save(&self, output: &BroadcastOutputUpsertDto) -> Result<BroadcastOutputDto> {
        guard(self.api.put(&self.base, output).await)
    }

    pub async fn delete(&self, id: i64) -> Result<bool> {
        guard(self.api.delete(&format!("{}/{id}", self.base)).await)
    }

    pub async fn test(&self, output: &BroadcastOutputUpsertDto) -> Result<OutputTestResultDto> {
        guard(self.api.post(&format!("{}/test", self.base), output).await)
    }
}
