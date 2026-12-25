//! Médiathèque vue du poste. Porte de `IMediaStore.cs`, avec la traduction des chemins (`PathMapping`, rangé dans `IStationLink.cs` en C#).

use std::path::Path;

use async_trait::async_trait;
use radio_contracts::{
    CategoryCreateRequest, CategoryDto, MediaCategoryMembershipRequest, MediaCategoryMembershipResultDto, MediaDeleteRequest,
    MediaDeleteResultDto, MediaDetailDto, MediaHistoryDto, MediaMoveRequest, MediaMoveResultDto, MediaMoveUndoDto, MediaPageDto,
    MediaQueryDto, MediaTreeDto, MediaUpdateRequest, MediaUploadRequest, MediaUploadResultDto, VirtualFolderDto,
    VirtualFolderMoveResultDto,
};

use crate::error::{Error, Result};
use crate::runtime::Progress;

pub(crate) fn unsupported<T>(message: &str) -> Result<T> {
    Err(Error::NotSupported(message.to_owned()))
}

/// Médiathèque vue du poste : arbre, pages, fiche, historique, mise à jour. Implémentée par l'API, et en mémoire pour la démonstration. Les méthodes à implémentation par défaut sont pour les
/// magasins qui ne savent pas faire (démo, doubles de test).
#[async_trait]
pub trait MediaStore: Send + Sync {
    async fn tree(&self) -> Result<MediaTreeDto>;
    async fn page(&self, query: &MediaQueryDto) -> Result<MediaPageDto>;
    async fn detail(&self, media_item_id: i64) -> Result<Option<MediaDetailDto>>;
    async fn history(&self, media_item_id: i64, take: i32) -> Result<Option<MediaHistoryDto>>;
    /// Rôle Programmer côté serveur ; erreur 403 sinon.
    async fn update(&self, media_item_id: i64, request: &MediaUpdateRequest) -> Result<MediaDetailDto>;
    /// Catégories de la station (pour la fiche).
    async fn categories(&self) -> Result<Vec<CategoryDto>>;

    // ---- Médiathèque « vraie base » (ADR-0035) : ajout, suppression définitive (contrat 1.24, plus de corbeille).

    /// Le magasin sait recevoir des fichiers du poste (serveur relié avec le rôle Programmer).
    fn can_upload(&self) -> bool {
        false
    }
    /// Supprimer, et remettre en diffusion une fiche hors diffusion : un droit à part d'ajouter ; par défaut, le même.
    fn can_delete_media(&self) -> bool {
        self.can_upload()
    }
    /// Le magasin supprime pour de bon ([`delete`](Self::delete) : serveur 1.24 ou plus, démonstration). Faux face à un serveur plus ancien : le poste met alors hors diffusion par
    /// [`disable`](Self::disable) (l'ancienne corbeille, réversible) et le dit.
    fn deletes_for_good(&self) -> bool {
        false
    }

    /// Envoie un fichier du poste dans le stockage du serveur, dans la catégorie demandée : copie, analyse, fiche. `progress` = part envoyée (0..1).
    async fn upload(
        &self,
        _local_path: &Path,
        _request: &MediaUploadRequest,
        _progress: Option<&Progress<f64>>,
    ) -> Result<MediaUploadResultDto> {
        unsupported("Ce magasin ne recoit pas de fichiers.")
    }

    /// Suppression définitive (contrat 1.24) : sans `confirmed`, l'aperçu du serveur (question, refus, heures à venir), rien n'est écrit ; confirmée, la fiche et son fichier partent.
    async fn delete(&self, _request: &MediaDeleteRequest) -> Result<MediaDeleteResultDto> {
        unsupported("Ce magasin ne supprime pas.")
    }

    /// Met hors diffusion (fiche désactivée, fichier gardé) : seulement face à un serveur de moins de 1.24, qui n'a que l'ancienne corbeille. Faux si introuvable ou déjà hors diffusion.
    async fn disable(&self, _media_item_id: i64) -> Result<bool> {
        unsupported("Ce magasin ne met pas hors diffusion.")
    }

    /// Remet en diffusion une fiche hors diffusion (ancienne corbeille, migration). Faux si introuvable ou déjà diffusable.
    async fn restore(&self, _media_item_id: i64) -> Result<bool> {
        unsupported("Ce magasin ne remet pas en diffusion.")
    }

    // ---- Ranger sans bouger les fichiers (contrat 1.19) : catégorie, dossiers virtuels.

    /// Le magasin sait ranger (serveur relié avec le rôle Programmer, ou démonstration).
    fn can_move_media(&self) -> bool {
        false
    }

    /// Un seul appel, une transaction ; `applied` faux : le serveur demande confirmation et n'a rien écrit.
    async fn move_media(&self, _request: &MediaMoveRequest) -> Result<MediaMoveResultDto> {
        unsupported("Ce magasin ne range pas.")
    }

    /// Remet l'état rendu par [`move_media`](Self::move_media).
    async fn undo_move(&self, _undo: &MediaMoveUndoDto) -> Result<MediaMoveResultDto> {
        unsupported("Ce magasin ne range pas.")
    }

    /// Crée un dossier virtuel à la racine, ou sous `parent_id` (contrat 1.19). Le nom est unique dans son dossier parent. Erreur 400 / 409 : nom ou parent refusé, le message le dit.
    async fn create_folder(&self, _name: &str, _parent_id: Option<i32>) -> Result<VirtualFolderDto> {
        unsupported("Ce magasin ne range pas.")
    }

    /// Le magasin déplace un dossier virtuel (serveur 1.36) ; faux : le geste est grisé, la raison écrite.
    fn can_move_folders(&self) -> bool {
        false
    }

    /// Déplace un dossier virtuel sous `parent_id` (`None` : à la racine), avec ses sous-dossiers et ses éléments (contrat 1.36). Sans `confirmed`, `applied` faux quand le déplacement change
    /// ce que tire une horloge ou une séquence : rien n'est écrit, la question est à poser. Erreur 409 : dans lui-même ou un de ses sous-dossiers, nom déjà pris, écriture refusée ; 400 :
    /// parent inconnu ; 404 écrit : dossier inconnu.
    async fn move_folder(&self, _folder_id: i32, _parent_id: Option<i32>, _confirmed: bool) -> Result<VirtualFolderMoveResultDto> {
        unsupported("Ce magasin ne déplace pas les dossiers.")
    }

    /// Supprime un dossier virtuel (l'appartenance, jamais les éléments). Faux s'il est inconnu.
    async fn delete_folder(&self, _folder_id: i32) -> Result<bool> {
        unsupported("Ce magasin ne range pas.")
    }

    // ---- Gérer les catégories : créer (contrat 1.14), supprimer (contrat 1.25).

    /// Le magasin crée et supprime des catégories (serveur relié avec le droit mediatheque.classer, ou démonstration).
    fn can_manage_categories(&self) -> bool {
        false
    }

    /// Crée une catégorie à la racine, mêmes règles que l'administration web. Erreur 400 / 409 : saisie refusée, le message le dit.
    async fn create_category(&self, _request: &CategoryCreateRequest) -> Result<CategoryDto> {
        unsupported("Ce magasin ne crée pas de catégorie.")
    }

    /// Supprime une catégorie vide et inutilisée (contrat 1.25) ; rend la catégorie supprimée. Le poste ne la propose que si `delete_blockers` est vide ; le serveur revérifie : erreur 409 avec
    /// la raison en détail, 404 si elle n'existe plus ; [`Error::NotSupported`] face à un serveur de moins de 1.25.
    async fn delete_category(&self, _category_id: i32) -> Result<CategoryDto> {
        unsupported("Ce magasin ne supprime pas de catégorie.")
    }

    // ---- Catégories secondaires (contrat 1.33) : un titre dans plusieurs catégories, sans le déplacer.

    /// Le serveur connaît les catégories secondaires ; faux face à un serveur plus ancien : aucun geste, la catégorie principale seule.
    fn has_secondary_categories(&self) -> bool {
        false
    }

    /// Ajoute des éléments à une catégorie secondaire, ou les en retire ; refus nommés dans la réponse. [`Error::NotSupported`] face à un serveur trop ancien.
    async fn set_secondary_category(&self, _request: &MediaCategoryMembershipRequest) -> Result<MediaCategoryMembershipResultDto> {
        unsupported("Ce magasin ne range pas un titre dans plusieurs catégories.")
    }
}

/// Translation des chemins serveur (Linux, SMB) vers le poste client (lettre réseau).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathMapping {
    pub server_prefix: String,
    pub client_prefix: String,
}

impl PathMapping {
    pub fn new(server_prefix: impl Into<String>, client_prefix: impl Into<String>) -> Self {
        PathMapping {
            server_prefix: server_prefix.into(),
            client_prefix: client_prefix.into(),
        }
    }

    pub fn map(&self, server_path: &str) -> String {
        const SEPARATORS: [char; 2] = ['/', '\\'];
        // Casse indifférente, caractère par caractère : les deux textes n'ont pas forcément la même longueur en octets.
        let mut rest = server_path.chars();
        let known = !self.server_prefix.is_empty()
            && self.server_prefix.chars().all(|p| {
                rest.next()
                    .is_some_and(|c| radio_contracts::text::upper_char(c) == radio_contracts::text::upper_char(p))
            });
        if !known {
            return server_path.to_owned();
        }
        let (separator, other) = if self.client_prefix.contains('\\') {
            ("\\", '/')
        } else {
            ("/", '\\')
        };
        let rest = rest.as_str().trim_start_matches(SEPARATORS).replace(other, separator);
        format!("{}{separator}{rest}", self.client_prefix.trim_end_matches(SEPARATORS))
    }
}
