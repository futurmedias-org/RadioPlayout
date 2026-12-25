//! Deplacer un dossier virtuel : le glisser sur un autre dossier, ou sur « Dossiers » pour le mettre a la racine, ou « Déplacer le dossier vers… ». Il emporte
//! ses sous-dossiers et ses elements. Memes refus que le serveur, dits avant le geste.

use std::{collections::HashMap, rc::Rc};

use radio_contracts::{text, virtual_folder_move_rules};

use super::{MediaBrowserViewModel, MediaNodeViewModel, is_no_answer};
use crate::services::ConfirmRequest;

/// Cle du groupe « Dossiers » de l'arbre : y deposer un dossier le met a la racine.
pub const FOLDERS_ROOT_KEY: &str = "folders";
pub const FOLDER_MOVE_TOO_OLD: &str = "Ce serveur est trop ancien pour déplacer un dossier (contrat 1.36 requis) : mettez-le à jour.";

/// Dossier parent d'un noeud de dossier (aucun a la racine).
pub fn parent_folder_id(folder: &MediaNodeViewModel) -> Option<i32> {
    folder.parent().and_then(|parent| parent.dto().folder_id)
}

/// Destination d'un depot de dossier : `Some(Some(id))` pour un dossier, `Some(None)` pour la racine, `None` ailleurs.
pub fn folder_destination(node: &MediaNodeViewModel) -> Option<Option<i32>> {
    let id = node.dto().folder_id;
    (id.is_some() || node.key() == FOLDERS_ROOT_KEY).then_some(id)
}

fn place_of(destination: &MediaNodeViewModel) -> String {
    if destination.is_folder() {
        format!("« {} »", destination.display_label())
    } else {
        "la racine des dossiers".to_owned()
    }
}

impl MediaBrowserViewModel {
    /// Droit de classer et serveur assez recent.
    pub fn can_move_folders(&self) -> bool {
        self.can_move() && self.store.can_move_folders()
    }

    /// « Déplacer le dossier vers… » se montre sur un dossier quand le compte peut classer ; grise face a un serveur plus ancien.
    pub fn shows_folder_move(&self) -> bool {
        self.can_move() && self.shows_folder()
    }

    pub fn has_folder_move_reason(&self) -> bool {
        self.shows_folder_move() && !self.store.can_move_folders()
    }

    pub fn folder_move_reason(&self) -> &'static str {
        if self.has_folder_move_reason() { FOLDER_MOVE_TOO_OLD } else { "" }
    }

    pub fn move_folder_label(&self) -> String {
        self.current_folder()
            .map(|folder| format!("Déplacer le dossier « {} » vers…", folder.name))
            .unwrap_or_default()
    }

    /// Le noeud du dossier choisi dans l'arbre.
    pub fn current_folder_node(&self) -> Option<Rc<MediaNodeViewModel>> {
        self.selected_node.get().filter(|node| node.is_folder())
    }

    /// Pourquoi `folder` ne peut pas aller dans `destination` ; `None` : le geste est possible.
    pub fn folder_move_refusal(&self, folder: &Rc<MediaNodeViewModel>, destination: Option<&Rc<MediaNodeViewModel>>) -> Option<String> {
        if !self.can_move() {
            return Some(self.move_disabled_reason().to_owned());
        }
        if !self.store.can_move_folders() {
            return Some(FOLDER_MOVE_TOO_OLD.to_owned());
        }
        let Some(id) = folder.dto().folder_id else {
            return Some("Seul un dossier se déplace ainsi.".to_owned());
        };
        let Some((destination, parent_id)) = destination.and_then(|node| Some((node, folder_destination(node)?))) else {
            return Some("Déposez le dossier sur un autre dossier, ou sur « Dossiers » pour le mettre à la racine.".to_owned());
        };
        let name = folder.display_label();
        let folders: HashMap<i32, Rc<MediaNodeViewModel>> = self.nodes.with(|nodes| {
            let folders = nodes.iter().filter_map(|node| Some((node.dto().folder_id?, node.clone())));
            folders.collect()
        });
        if virtual_folder_move_rules::is_inside_itself(id, parent_id, |id| parent_folder_id(folders.get(&id)?)) {
            return Some(virtual_folder_move_rules::into_itself(name));
        }
        if parent_folder_id(folder) == parent_id {
            return Some(format!("Le dossier « {name} » est déjà dans {}.", place_of(destination)));
        }
        let has_twin = folders
            .values()
            .any(|node| node != folder && parent_folder_id(node) == parent_id && text::eq_ignore_case(node.display_label(), name));
        has_twin.then(|| format!("Le dossier « {name} » existe déjà dans {}.", place_of(destination)))
    }

    /// Ce que le geste fera, avant qu'il parte.
    pub fn folder_move_preview(&self, folder: &MediaNodeViewModel, destination: &MediaNodeViewModel) -> String {
        format!(
            "Déplacer le dossier « {} » dans {}, avec ses sous-dossiers et ses éléments. Les fichiers ne bougent pas.",
            folder.display_label(),
            place_of(destination)
        )
    }

    /// Deplace le dossier ; vrai s'il est deplace. Quand le serveur demande confirmation (une horloge ou une sequence tire dans un ancien ou un nouveau dossier
    /// ancetre), la question est posee avant d'ecrire. Sans reponse, l'arbre est relu et le poste dit ce qu'il y voit : jamais un echec que le serveur n'a pas dit.
    pub async fn move_folder(&self, folder: &Rc<MediaNodeViewModel>, destination: &Rc<MediaNodeViewModel>) -> bool {
        if let Some(refusal) = self.folder_move_refusal(folder, Some(destination)) {
            self.set_status(refusal, true);
            return false;
        }
        let Some((id, parent_id)) = folder.dto().folder_id.zip(folder_destination(destination)) else {
            return false;
        };
        let (name, place) = (folder.display_label(), place_of(destination));
        let send = |confirmed: bool| self.ask(move |store| async move { store.move_folder(id, parent_id, confirmed).await });
        let mut answer = send(false).await;
        if let Ok(result) = &answer
            && !result.applied
        {
            let question = result
                .confirm_question
                .clone()
                .unwrap_or_else(|| format!("Déplacer le dossier « {name} » ?"));
            let request = ConfirmRequest::normal(question, result.confirm_detail.clone().unwrap_or_default(), "Déplacer le dossier");
            // Sans dialogue, personne ne peut confirmer.
            if self.dialogs.is_none() || !self.confirm(request).await {
                self.set_status(format!("Dossier « {name} » laissé à sa place"), false);
                return false;
            }
            answer = send(true).await;
        }
        match answer {
            Ok(result) if result.applied => {
                // L'arbre se rebatit, le noeud choisi est retrouve par sa cle.
                self.refresh_tree().await;
                self.set_status(format!("Dossier « {name} » déplacé dans {place}"), false);
                true
            }
            Ok(result) => {
                // Le serveur n'a toujours rien ecrit malgre la confirmation : on ne dit jamais « deplace » a sa place.
                self.refresh_tree().await;
                let why = result.confirm_question.unwrap_or_default();
                let text = format!("Dossier « {name} » non déplacé : le serveur ne l'a pas appliqué malgré la confirmation. {why}");
                self.set_status(text.trim_end(), true);
                false
            }
            Err(error) if is_no_answer(&error) => self.look_for_moved_folder(folder.key(), name, parent_id, &place).await,
            Err(error) => {
                self.set_status(format!("Dossier non déplacé : {error}"), true);
                false
            }
        }
    }

    async fn look_for_moved_folder(&self, key: &str, name: &str, parent_id: Option<i32>, place: &str) -> bool {
        if !self.refresh_tree().await {
            self.set_status(
                format!(
                    "Le serveur n'a pas répondu : le dossier « {name} » est peut-être déplacé. L'arbre n'a pas pu être relu ; vérifiez-le avant de recommencer."
                ),
                false,
            );
            return false;
        }
        let moved = self.nodes.with(|nodes| {
            let node = nodes.iter().find(|node| node.key() == key);
            node.is_some_and(|node| parent_folder_id(node) == parent_id)
        });
        self.set_status(
            if moved {
                format!("Dossier « {name} » déplacé dans {place} (le serveur a répondu en retard, l'arbre relu le montre)")
            } else {
                format!(
                    "Le serveur n'a pas répondu et le dossier « {name} » n'apparaît pas encore dans {place} dans l'arbre relu : le serveur l'a peut-être encore en cours, relisez avant de recommencer."
                )
            },
            false,
        );
        moved
    }
}
