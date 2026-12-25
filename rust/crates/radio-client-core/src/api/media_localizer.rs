//! Fichiers de la médiathèque lisibles depuis le poste. Porte de `MediaLocalizer.cs`.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use radio_contracts::{ManualCuesDto, MediaCueDto};

use super::api_client::ApiClient;
use crate::cue_store::CueStore;
use crate::error::Result;
use crate::files;
use crate::media_store::PathMapping;
use crate::runtime::blocking;
use crate::shared_work::SharedWork;

/// Correspondance de chemins (lettre réseau SMB) quand elle est configurée et que le fichier y est visible, sinon téléchargement HTTP par l'API dans le cache local (une fois, atomique).
/// Utilisé par l'éditeur de cue (pré-écoute) et le voice tracking (écoute du précédent et du suivant).
#[derive(Debug)]
pub struct MediaLocalizer {
    api: Arc<ApiClient>,
    mapping: Option<PathMapping>,
    directory: PathBuf,
    in_flight: SharedWork<i64, PathBuf>,
}

impl MediaLocalizer {
    pub fn new(api: Arc<ApiClient>, mapping: Option<PathMapping>, cache_directory: impl Into<PathBuf>) -> Self {
        MediaLocalizer {
            api,
            mapping,
            directory: cache_directory.into(),
            in_flight: SharedWork::default(),
        }
    }

    pub fn local_path_for(&self, media_item_id: i64, server_path: &str) -> PathBuf {
        self.directory
            .join(format!("media-{media_item_id}{}", files::extension(server_path)))
    }

    /// Chemin local prêt à lire ; erreur si ni le partage ni le téléchargement n'aboutissent. Plusieurs demandes du même média partagent un téléchargement, qui s'arrête quand plus personne ne
    /// l'attend.
    pub async fn ensure(&self, media_item_id: i64, server_path: &str) -> Result<PathBuf> {
        let mapped = self.mapping.as_ref().map(|m| PathBuf::from(m.map(server_path)));
        let candidates: Vec<PathBuf> = mapped.into_iter().chain([PathBuf::from(server_path)]).collect();
        if let Some(visible) = blocking(move || candidates.into_iter().find(|p| p.is_file())).await {
            return Ok(visible);
        }
        let (api, local) = (self.api.clone(), self.local_path_for(media_item_id, server_path));
        self.in_flight.run(media_item_id, move || download(api, media_item_id, local)).await
    }
}

async fn download(api: Arc<ApiClient>, media_item_id: i64, local: PathBuf) -> Result<PathBuf> {
    let path = local.clone();
    if !blocking(move || fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() > 0)).await {
        api.download_media(media_item_id, &local).await?;
    }
    Ok(local)
}

/// Magasin de cues qui remplace le chemin serveur par un chemin lisible localement (pour la pré-écoute).
#[derive(Clone)]
pub struct LocalizingCueStore {
    inner: Arc<dyn CueStore>,
    localizer: Arc<MediaLocalizer>,
}

impl LocalizingCueStore {
    pub fn new(inner: Arc<dyn CueStore>, localizer: Arc<MediaLocalizer>) -> Self {
        LocalizingCueStore { inner, localizer }
    }
}

impl fmt::Debug for LocalizingCueStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LocalizingCueStore")
    }
}

#[async_trait]
impl CueStore for LocalizingCueStore {
    async fn get(&self, media_item_id: i64) -> Result<Option<MediaCueDto>> {
        let Some(mut dto) = self.inner.get(media_item_id).await? else {
            return Ok(None);
        };
        if !dto.file_path.is_empty() {
            match self.localizer.ensure(media_item_id, &dto.file_path).await {
                Ok(local) => dto.file_path = path_text(&local),
                // Pré-écoute indisponible, l'édition des marqueurs reste possible.
                Err(e) => tracing::debug!("Pré-écoute du média {media_item_id} indisponible : {e}"),
            }
        }
        Ok(Some(dto))
    }

    async fn save(&self, media_item_id: i64, manual: &ManualCuesDto) -> Result<MediaCueDto> {
        self.inner.save(media_item_id, manual).await
    }

    fn none_unavailable_reason(&self) -> Option<&'static str> {
        self.inner.none_unavailable_reason()
    }
}

fn path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}
