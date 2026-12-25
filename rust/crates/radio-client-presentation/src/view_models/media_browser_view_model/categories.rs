//! Gerer les categories depuis le poste : en creer une, supprimer une categorie vide et inutilisee. Le serveur dit, pour chaque categorie, ce qui l'empeche de
//! partir : le geste reste grise avec ces raisons ; il reverifie au moment du geste. Rien ne touche aux fichiers.

use radio_client_core::Error;
use radio_contracts::{CategoryCreateRequest, CategoryDto};

use super::MediaBrowserViewModel;
use crate::services::{ConfirmRequest, category_rules, wording};

/// Un serveur trop ancien ne dit pas ce qui empeche de supprimer : il ne sait pas le faire.
pub const CATEGORY_DELETE_TOO_OLD_HINT: &str =
    "Ce serveur est trop ancien pour supprimer une catégorie (contrat 1.25 requis) : mettez-le à jour.";

/// Le refus tel que le serveur l'ecrit, sinon le message de l'erreur.
pub fn server_reason(error: &Error) -> String {
    match error.api().and_then(|api| api.error.as_ref()) {
        Some(refusal) => refusal
            .detail
            .clone()
            .filter(|detail| !detail.trim().is_empty())
            .unwrap_or_else(|| refusal.error.clone()),
        None => error.to_string(),
    }
}

impl MediaBrowserViewModel {
    /// « Nouvelle catégorie… » et « Supprimer la catégorie… » se montrent : le droit, et un magasin qui sait le faire.
    pub fn can_manage_categories(&self) -> bool {
        self.can_classify && self.store.can_manage_categories()
    }

    pub fn manage_categories_disabled_reason(&self) -> &'static str {
        if self.can_manage_categories() {
            ""
        } else if self.can_classify {
            "Indisponible sur ce poste"
        } else {
            "Votre compte n'a pas le droit de classer la médiathèque de cette station"
        }
    }

    /// La categorie choisie dans l'arbre, telle que la liste de la station la decrit.
    pub fn selected_category(&self) -> Option<CategoryDto> {
        let id = self.selected_node.with(|node| node.as_ref()?.dto().category_id)?;
        self.category(id)
    }

    /// Le menu de l'arbre propose la suppression : le droit, sur une categorie.
    pub fn shows_category_delete(&self) -> bool {
        self.can_manage_categories() && self.category_name().is_some()
    }

    /// Nom de la categorie choisie dans l'arbre.
    fn category_name(&self) -> Option<String> {
        self.selected_node.with(|node| {
            let node = node.as_ref().filter(|node| node.is_category())?;
            Some(node.display_label().to_owned())
        })
    }

    pub fn delete_category_label(&self) -> String {
        match self.category_name() {
            Some(name) => format!("Supprimer la catégorie « {name} »…"),
            None => "Supprimer la catégorie…".to_owned(),
        }
    }

    /// Ce qui empeche de supprimer la categorie choisie : les raisons du serveur ; `None` s'il est trop ancien pour les dire ; vide : elle peut partir. Si le
    /// serveur ne voyait rien mais que l'arbre, relu depuis, montre des sous-categories ou des elements, l'arbre l'emporte.
    pub fn delete_category_blockers(&self) -> Option<Vec<String>> {
        let node = self.selected_node.get().filter(|node| node.is_category());
        let Some((node, category)) = node.zip(self.selected_category()) else {
            return Some(Vec::new());
        };
        // Les sous-categories du noeud changent avec l'arbre.
        self.nodes.len();
        let reasons = category.delete_blockers?;
        Some(if !reasons.is_empty() {
            reasons
        } else if node.has_child(|child| child.is_category()) {
            vec![category_rules::has_children(&category.code)]
        } else if let count @ 1.. = node.count.get() {
            vec![category_rules::has_items(&category.code, count as usize)]
        } else {
            reasons
        })
    }

    /// Pourquoi la suppression est grisee, une raison par ligne, ecrit sous le geste dans le menu ; vide quand la categorie peut partir.
    pub fn delete_category_reason(&self) -> String {
        if !self.shows_category_delete() || self.selected_category().is_none() {
            return String::new();
        }
        self.delete_category_blockers()
            .map_or_else(|| CATEGORY_DELETE_TOO_OLD_HINT.to_owned(), |reasons| reasons.join("\n"))
    }

    pub fn has_delete_category_reason(&self) -> bool {
        !self.delete_category_reason().is_empty()
    }

    /// Infobulle : pourquoi c'est grise, ou ce que le geste fera.
    pub fn delete_category_hint(&self) -> String {
        if !self.can_manage_categories() {
            return self.manage_categories_disabled_reason().to_owned();
        }
        let Some(name) = self.category_name() else {
            return "Choisissez d'abord une catégorie dans l'arbre".to_owned();
        };
        if self.selected_category().is_none() {
            return "Catégorie inconnue de ce poste : actualisez la médiathèque (F5)".to_owned();
        }
        let reason = self.delete_category_reason();
        if reason.is_empty() {
            format!("Supprimer « {name} » : elle est vide et rien ne s'en sert (confirmation)")
        } else {
            reason
        }
    }

    pub(super) fn can_delete_category(&self) -> bool {
        self.can_manage_categories()
            && self.selected_category().is_some()
            && self.delete_category_blockers().is_some_and(|reasons| reasons.is_empty())
    }

    /// La categorie disparait apres confirmation. Un refus du serveur (remplie ou mise dans une horloge depuis la liste lue) s'ecrit tel quel, et la liste se relit
    /// pour griser le geste.
    pub(super) async fn delete_category(&self) {
        let Some((node, category)) = self.selected_node.get().zip(self.selected_category()) else {
            return;
        };
        let name = node.display_label().to_owned();
        let question = ConfirmRequest::destructive(
            format!("Supprimer la catégorie « {name} » ?"),
            "Elle ne contient aucun élément et aucune horloge, séquence ni racine de scan ne s'en sert. Ses réglages de rotation propres partent avec elle. C'est définitif.",
            "Supprimer la catégorie",
        );
        if !self.confirm(question.or_else("Garder la catégorie")).await {
            return;
        }
        if let Err(error) = self.ask(|store| async move { store.delete_category(category.id).await }).await {
            let reason = server_reason(&error);
            self.set_status(format!("Catégorie « {name} » non supprimée : {reason}"), true);
            self.reload_silently().await;
            // La phrase du serveur est souvent longue, la barre d'etat etroite : elle s'ecrit aussi en entier.
            if let Some(dialogs) = &self.dialogs {
                dialogs.info(&format!("Catégorie « {name} » non supprimée"), &reason).await;
            }
            return;
        }
        if self.selected_node.get().as_ref() == Some(&node) {
            self.selected_node.set(self.first_node());
        }
        self.reload_silently().await;
        self.set_status(format!("Catégorie « {name} » supprimée"), false);
    }

    /// Cree une categorie a la racine, relit categories, arbre et resultats, et la choisit dans l'arbre, vide, prete a recevoir des fichiers. Un refus est rendu tel
    /// que le serveur l'ecrit : rien n'est cree alors.
    pub async fn create_category(&self, request: CategoryCreateRequest) -> Result<CategoryDto, String> {
        if !self.can_manage_categories() {
            return Err(self.manage_categories_disabled_reason().to_owned());
        }
        let created = self.ask(|store| async move { store.create_category(&request).await }).await;
        let created = created.map_err(|error| server_reason(&error))?;
        self.reload_silently().await;
        let node = self
            .nodes
            .with(|nodes| nodes.iter().find(|node| node.dto().category_id == Some(created.id)).cloned());
        if node.is_some() {
            self.selected_node.set(node);
        }
        self.set_status(
            format!(
                "Catégorie « {} » créée ({}) : glissez-y des fichiers ou des lignes",
                created.name,
                wording::kind_name(created.kind)
            ),
            false,
        );
        Ok(created)
    }
}
