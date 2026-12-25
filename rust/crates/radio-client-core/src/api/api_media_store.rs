//! Médiathèque par l'API. Porte de `ApiMediaStore.cs`.

use std::fs::{self, File};
use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use radio_contracts::{
    CategoryCreateRequest, CategoryDto, MediaCategoryMembershipRequest, MediaCategoryMembershipResultDto, MediaDeleteRequest,
    MediaDeleteResultDto, MediaDetailDto, MediaHistoryDto, MediaMoveRequest, MediaMoveResultDto, MediaMoveUndoDto, MediaPageDto,
    MediaQueryDto, MediaTreeDto, MediaUpdateRequest, MediaUploadRequest, MediaUploadResultDto, VirtualFolderCreateRequest,
    VirtualFolderDto, VirtualFolderMoveRequest, VirtualFolderMoveResultDto, media_category_rules, media_delete_rules, perm, text,
    virtual_folder_move_rules,
};

use super::api_client::ApiClient;
use super::api_stores::found;
use crate::client_json::EmptyBody;
use crate::error::{Error, Result};
use crate::files::escape_data;
use crate::media_store::{MediaStore, unsupported};
use crate::runtime::{Progress, blocking};

/// Message d'un serveur antérieur au contrat 1.19 : il ne connaît pas ces routes (404 sans corps).
pub const SERVER_TOO_OLD: &str = "ce serveur est trop ancien pour ranger la médiathèque (contrat 1.19 requis) : mettez-le à jour.";
/// Message d'un serveur antérieur au contrat 1.36 : il ne déplace pas les dossiers.
pub const FOLDER_MOVE_TOO_OLD: &str = "ce serveur est trop ancien pour déplacer un dossier (contrat 1.36 requis) : mettez-le à jour.";
/// Premier contrat où le serveur supprime une catégorie (DELETE S/categories/{id}) et remplit `CategoryDto::delete_blockers`.
pub const CATEGORY_DELETE_CONTRACT_MINOR: i32 = 25;
pub const CATEGORY_CREATE_TOO_OLD: &str = "ce serveur est trop ancien pour créer une catégorie (contrat 1.14 requis) : mettez-le à jour.";
pub const CATEGORY_DELETE_TOO_OLD: &str =
    "ce serveur est trop ancien pour supprimer une catégorie (contrat 1.25 requis) : mettez-le à jour.";
pub const SECONDARY_TOO_OLD: &str =
    "ce serveur est trop ancien pour ranger un titre dans plusieurs catégories (contrat 1.33 requis) : mettez-le à jour.";
const DELETE_TOO_OLD: &str = "ce serveur est trop ancien pour supprimer (contrat 1.24 requis) : mettez-le à jour.";

/// Médiathèque par l'API : arbre, pages, fiche, historique, mise à jour (403 si le rôle ne suffit pas).
#[derive(Debug, Clone)]
pub struct ApiMediaStore {
    api: Arc<ApiClient>,
    code: String,
    station: String,
}

impl ApiMediaStore {
    pub fn new(api: Arc<ApiClient>, station_code: &str) -> Self {
        ApiMediaStore {
            api,
            code: station_code.to_owned(),
            station: format!("/api/stations/{station_code}"),
        }
    }

    fn knows(&self, contract_minor: i32) -> bool {
        self.api.server_contract_minor() >= contract_minor
    }
}

/// Une route inconnue répond sans corps ; une erreur du serveur porte son message (station ou catégorie inconnue, nom refusé).
fn or_too_old<T>(answer: Result<T>, too_old: &str) -> Result<T> {
    match answer {
        Err(Error::Api(e)) if matches!(e.status, 404 | 405) && e.error.is_none() => unsupported(too_old),
        answer => answer,
    }
}

#[async_trait]
impl MediaStore for ApiMediaStore {
    async fn tree(&self) -> Result<MediaTreeDto> {
        self.api.get(&format!("{}/media/tree", self.station)).await
    }

    async fn page(&self, query: &MediaQueryDto) -> Result<MediaPageDto> {
        let mut parts = Vec::new();
        if let Some(text) = query.text.as_deref().filter(|t| !text::is_blank(Some(t))) {
            parts.push(format!("q={}", escape_data(text)));
        }
        if let Some(kind) = query.kind {
            parts.push(format!(
                "kind={}",
                kind.name().map_or_else(|| kind.value().to_string(), str::to_owned)
            ));
        }
        if let Some(category) = query.category_id {
            parts.push(format!("category={category}"));
        }
        if let Some(folder) = query.folder_id {
            parts.push(format!("folder={folder}"));
        }
        for (name, value) in [("filter", &query.filter), ("orderBy", &query.order_by)] {
            if let Some(value) = value.as_deref().filter(|v| !v.is_empty()) {
                parts.push(format!("{name}={}", escape_data(value)));
            }
        }
        if query.descending {
            parts.push("desc=true".to_owned());
        }
        if query.include_secondary {
            // Contrat 1.33 : un serveur plus ancien ignore le paramètre.
            parts.push("secondary=true".to_owned());
        }
        parts.push(format!("skip={}&take={}", query.skip, query.take));
        self.api.get(&format!("{}/media/page?{}", self.station, parts.join("&"))).await
    }

    async fn detail(&self, media_item_id: i64) -> Result<Option<MediaDetailDto>> {
        found(self.api.get(&format!("/api/media/{media_item_id}/detail")).await)
    }

    async fn history(&self, media_item_id: i64, take: i32) -> Result<Option<MediaHistoryDto>> {
        found(self.api.get(&format!("/api/media/{media_item_id}/history?take={take}")).await)
    }

    async fn update(&self, media_item_id: i64, request: &MediaUpdateRequest) -> Result<MediaDetailDto> {
        self.api.put(&format!("/api/media/{media_item_id}"), request).await
    }

    async fn categories(&self) -> Result<Vec<CategoryDto>> {
        self.api.get(&format!("{}/categories", self.station)).await
    }

    // ---- ADR-0035 : ajout depuis le poste, suppression définitive (contrat 1.24) ----

    /// Le compte connecté peut ajouter des sons sur cette station (le serveur le vérifie de toute façon : 403).
    fn can_upload(&self) -> bool {
        self.api.allows(perm::MEDIATHEQUE_AJOUTER, &self.code)
    }

    fn can_delete_media(&self) -> bool {
        self.api.allows(perm::MEDIATHEQUE_SUPPRIMER, &self.code)
    }

    /// Le serveur connaît POST S/media/delete (contrat 1.24) ; plus ancien, il n'a que l'ancienne corbeille (DELETE S/media/{id}, réversible).
    fn deletes_for_good(&self) -> bool {
        self.knows(media_delete_rules::FIRST_CONTRACT_MINOR)
    }

    /// Envoie le fichier local en flux (corps brut) ; le nom et la taille manquants sont pris sur le fichier.
    async fn upload(
        &self,
        local_path: &Path,
        request: &MediaUploadRequest,
        progress: Option<&Progress<f64>>,
    ) -> Result<MediaUploadResultDto> {
        let path = local_path.to_owned();
        let missing = || Error::FileNotFound("Fichier introuvable sur le poste".to_owned());
        let (file, size) = blocking(move || {
            let size = fs::metadata(&path).ok().filter(fs::Metadata::is_file).ok_or_else(missing)?.len();
            Ok::<_, Error>((File::open(path)?, size))
        })
        .await?;
        let own_name = local_path.file_name().unwrap_or_default().to_string_lossy();
        let name = if text::is_blank(Some(&request.file_name)) {
            own_name.as_ref()
        } else {
            &request.file_name
        };
        let length = u64::try_from(request.length).ok().filter(|n| *n > 0).unwrap_or(size);
        let mut parts = format!(
            "categoryId={}&fileName={}&length={length}&keepFileTags={}",
            request.category_id,
            escape_data(name),
            request.keep_file_tags
        );
        if let Some(title) = request.title.as_deref().filter(|t| !text::is_blank(Some(t))) {
            parts += &format!("&title={}", escape_data(title));
        }
        if let Some(artist) = &request.artist {
            parts += &format!("&artist={}", escape_data(artist));
        }
        let path = format!("{}/media/upload?{parts}", self.station);
        self.api
            .post_stream(&path, file, length, progress, "application/octet-stream")
            .await
    }

    /// Aperçu (non confirmé) ou suppression définitive (confirmée), en un seul appel quel que soit le nombre d'éléments.
    async fn delete(&self, request: &MediaDeleteRequest) -> Result<MediaDeleteResultDto> {
        if !self.deletes_for_good() {
            return unsupported(DELETE_TOO_OLD);
        }
        self.api.post(&format!("{}/media/delete", self.station), request).await
    }

    /// Ancienne corbeille d'un serveur de moins de 1.24 : la fiche passe hors diffusion, le fichier reste. Jamais appelée face à un serveur 1.24.
    async fn disable(&self, media_item_id: i64) -> Result<bool> {
        self.api.delete(&format!("{}/media/{media_item_id}", self.station)).await
    }

    async fn restore(&self, media_item_id: i64) -> Result<bool> {
        self.api
            .post(&format!("{}/media/{media_item_id}/restore", self.station), &EmptyBody::new())
            .await
    }

    // ---- Contrat 1.19 : ranger sans bouger les fichiers ----

    fn can_move_media(&self) -> bool {
        self.api.allows(perm::MEDIATHEQUE_CLASSER, &self.code)
    }

    async fn move_media(&self, request: &MediaMoveRequest) -> Result<MediaMoveResultDto> {
        or_too_old(
            self.api.post(&format!("{}/media/move", self.station), request).await,
            SERVER_TOO_OLD,
        )
    }

    async fn undo_move(&self, undo: &MediaMoveUndoDto) -> Result<MediaMoveResultDto> {
        or_too_old(
            self.api.post(&format!("{}/media/move/undo", self.station), undo).await,
            SERVER_TOO_OLD,
        )
    }

    /// Le parent fait partie du contrat 1.19, comme la route : un serveur qui sait créer un dossier sait le créer dans un autre.
    async fn create_folder(&self, name: &str, parent_id: Option<i32>) -> Result<VirtualFolderDto> {
        let body = VirtualFolderCreateRequest {
            name: name.to_owned(),
            parent_id,
        };
        or_too_old(
            self.api.post(&format!("{}/media/folders", self.station), &body).await,
            SERVER_TOO_OLD,
        )
    }

    /// Droit de classer et serveur 1.36.
    fn can_move_folders(&self) -> bool {
        self.can_move_media() && self.knows(virtual_folder_move_rules::FIRST_CONTRACT_MINOR)
    }

    async fn move_folder(&self, folder_id: i32, parent_id: Option<i32>, confirmed: bool) -> Result<VirtualFolderMoveResultDto> {
        if !self.knows(virtual_folder_move_rules::FIRST_CONTRACT_MINOR) {
            return unsupported(FOLDER_MOVE_TOO_OLD);
        }
        let body = VirtualFolderMoveRequest { parent_id, confirmed };
        or_too_old(
            self.api
                .post(&format!("{}/media/folders/{folder_id}/move", self.station), &body)
                .await,
            FOLDER_MOVE_TOO_OLD,
        )
    }

    async fn delete_folder(&self, folder_id: i32) -> Result<bool> {
        or_too_old(
            self.api.delete(&format!("{}/media/folders/{folder_id}", self.station)).await,
            SERVER_TOO_OLD,
        )
    }

    // ---- gérer les catégories (création : contrat 1.14 ; suppression : contrat 1.25) ----

    fn can_manage_categories(&self) -> bool {
        self.can_move_media()
    }

    async fn create_category(&self, request: &CategoryCreateRequest) -> Result<CategoryDto> {
        or_too_old(
            self.api.post(&format!("{}/categories", self.station), request).await,
            CATEGORY_CREATE_TOO_OLD,
        )
    }

    /// Jamais appelée face à un serveur de moins de 1.25 : il ne connaît pas la route, et un 404 sans corps ne dirait pas pourquoi.
    async fn delete_category(&self, category_id: i32) -> Result<CategoryDto> {
        if !self.knows(CATEGORY_DELETE_CONTRACT_MINOR) {
            return unsupported(CATEGORY_DELETE_TOO_OLD);
        }
        self.api.delete(&format!("{}/categories/{category_id}", self.station)).await
    }

    // ---- catégories secondaires (contrat 1.33) ----

    fn has_secondary_categories(&self) -> bool {
        self.knows(media_category_rules::FIRST_CONTRACT_MINOR)
    }

    /// Jamais appelée face à un serveur plus ancien (les gestes sont masqués) ; si elle l'était, le 404 sans corps devient « trop ancien ».
    async fn set_secondary_category(&self, request: &MediaCategoryMembershipRequest) -> Result<MediaCategoryMembershipResultDto> {
        if !self.has_secondary_categories() {
            return unsupported(SECONDARY_TOO_OLD);
        }
        or_too_old(
            self.api.post(&format!("{}/media/categories", self.station), request).await,
            SECONDARY_TOO_OLD,
        )
    }
}
