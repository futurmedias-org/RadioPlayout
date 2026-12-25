//! Categories secondaires en etiquettes : une par categorie, avec son ✕, et un champ « + Ajouter une catégorie » qui propose au fil de la frappe celles que la
//! nature du titre admet. Chaque geste part tout de suite au serveur, sans passer par Enregistrer. La categorie principale reste a part : elle se change en
//! deplacant le titre. Face a un serveur plus ancien, sans le droit de classer ou hors diffusion, les etiquettes sont en lecture seule et la raison est ecrite.

use std::{collections::HashSet, rc::Rc};

use radio_contracts::{CategoryDto, MediaCategoryMembershipRequest, media_category_rules};
use radio_ui::{bindable, model::Observable};

use super::MediaDetailViewModel;
use crate::{
    services::{category_order, wording},
    view_models::{
        CategoryItem,
        media_browser_view_model::{SECONDARY_TOO_OLD, is_no_answer},
    },
};

pub const SECONDARY_NO_RIGHT: &str =
    "Votre compte n'a pas le droit de classer la médiathèque de cette station : les étiquettes sont en lecture seule.";
pub const SECONDARY_DISABLED: &str = "Remettez d'abord la fiche en diffusion : une fiche hors diffusion ne se range pas.";
pub const SECONDARY_NO_PRIMARY: &str = "Rangez d'abord le titre dans une catégorie principale (Déplacer vers…).";

/// Une etiquette : une categorie secondaire du titre. Son chemin (« Danse › Club ») distingue deux categories de meme nom.
#[derive(Debug)]
pub struct SecondaryCategoryTag {
    pub id: i32,
    pub name: String,
    pub path: String,
}

bindable!(SecondaryCategoryTag {
    id,
    name,
    path,
    fn tip,
    fn remove_tip
});

impl SecondaryCategoryTag {
    pub fn tip(&self) -> String {
        format!("Aussi dans « {} » : la rotation peut aussi le tirer là.", self.path)
    }

    pub fn remove_tip(&self) -> String {
        format!("Retirer de « {} » : le titre reste dans sa catégorie principale.", self.name)
    }
}

/// Une categorie proposee par le champ d'ajout.
#[derive(Debug)]
pub struct SecondaryCategorySuggestion {
    category: Rc<CategoryItem>,
    /// La proposition qu'Entrée ajoute (mise en evidence).
    pub is_selected: Observable<bool>,
}

bindable!(SecondaryCategorySuggestion {
    fn name,
    fn path,
    fn parent_path,
    fn has_parent,
    fn parent_text,
    is_selected
});

impl SecondaryCategorySuggestion {
    fn new(category: Rc<CategoryItem>) -> Rc<Self> {
        Rc::new(Self {
            category,
            is_selected: Observable::default(),
        })
    }

    pub fn category(&self) -> &CategoryDto {
        self.category.dto()
    }

    pub fn name(&self) -> String {
        self.category.name.clone()
    }

    pub fn path(&self) -> String {
        self.category.path().to_owned()
    }

    /// « Musique › Danse » sous le nom « Club » ; vide pour une categorie de premier niveau.
    pub fn parent_path(&self) -> &str {
        self.category
            .path()
            .rsplit_once(category_order::SEPARATOR)
            .map_or("", |(parent, _)| parent)
    }

    pub fn has_parent(&self) -> bool {
        !self.parent_path().is_empty()
    }

    pub fn parent_text(&self) -> String {
        if self.has_parent() {
            format!("dans {}", self.parent_path())
        } else {
            String::new()
        }
    }
}

impl MediaDetailViewModel {
    pub(super) fn secondary_ids(&self) -> Vec<i32> {
        self.dto
            .with(|dto| dto.as_ref().and_then(|dto| dto.secondary_category_ids.clone()))
            .unwrap_or_default()
    }

    /// Les etiquettes se changent ici : serveur assez recent, droit de classer, fiche chargee, diffusable, rangee.
    pub fn can_edit_secondary(&self) -> bool {
        self.is_loaded.get() && self.secondary_read_only_reason().is_empty()
    }

    pub fn show_secondary_add(&self) -> bool {
        self.can_edit_secondary()
    }

    /// Pourquoi les etiquettes sont en lecture seule ; vide si elles se changent.
    pub fn secondary_read_only_reason(&self) -> String {
        if !self.store.has_secondary_categories() {
            return SECONDARY_TOO_OLD.to_owned();
        }
        if !self.can_edit || !self.store.can_move_media() {
            return SECONDARY_NO_RIGHT.to_owned();
        }
        let Some(dto) = self.dto.get().filter(|_| !self.is_deleted.get()) else {
            return String::new();
        };
        if !self.is_enabled.get() {
            return SECONDARY_DISABLED.to_owned();
        }
        if dto.category_id.is_none() {
            return SECONDARY_NO_PRIMARY.to_owned();
        }
        let is_possible = |category: &Rc<CategoryItem>| {
            Some(category.id) != dto.category_id && media_category_rules::can_also_belong(dto.kind, category.kind)
        };
        if self.categories.with(|all| all.iter().any(is_possible)) {
            String::new()
        } else {
            format!(
                "Nature « {} » : ce titre n'entre dans aucune autre catégorie.",
                wording::kind_name(dto.kind)
            )
        }
    }

    pub fn has_secondary_read_only_reason(&self) -> bool {
        self.is_loaded.get() && !self.secondary_read_only_reason().is_empty()
    }

    /// « Aucune » quand le titre n'a pas de categorie secondaire et qu'on ne peut pas en ajouter.
    pub fn show_no_secondary(&self) -> bool {
        self.secondary_tags.is_empty() && !self.can_edit_secondary()
    }

    fn wanted_text(&self) -> String {
        self.new_secondary_text.with(|text| text.trim().to_owned())
    }

    /// La liste des propositions est ouverte : le champ a le focus, ou du texte y est tape.
    pub fn is_suggesting(&self) -> bool {
        self.can_edit_secondary() && (self.is_secondary_field_focused.get() || !self.wanted_text().is_empty())
    }

    pub fn has_no_suggestion(&self) -> bool {
        self.is_suggesting() && self.category_suggestions.is_empty()
    }

    pub fn no_suggestion_text(&self) -> String {
        let wanted = self.wanted_text();
        if wanted.is_empty() {
            "Toutes les catégories possibles sont déjà là.".to_owned()
        } else {
            format!("Aucune catégorie « {wanted} » ne peut accueillir ce titre en plus.")
        }
    }

    /// Etiquettes, propositions et cases, quand les categories du titre ou la fiche changent.
    pub(super) fn refresh_secondary_tags(&self) {
        let tag = |id: i32| {
            let known = self.categories.with(|all| all.iter().find(|category| category.id == id).cloned());
            let name = known
                .as_ref()
                .map_or_else(|| format!("catégorie n° {id}"), |category| category.name.clone());
            Rc::new(SecondaryCategoryTag {
                id,
                path: known.map_or_else(|| name.clone(), |category| category.path().to_owned()),
                name,
            })
        };
        self.secondary_tags.replace_all(self.secondary_ids().into_iter().map(tag));
        self.refresh_suggestions();
        self.refresh_category_checks();
    }

    /// Ni la principale, ni celles deja en etiquette, et seulement celles que la nature enregistree du titre admet. Avec du texte : celles dont le chemin contient
    /// tous les mots, les noms qui commencent par la frappe d'abord.
    pub(super) fn refresh_suggestions(&self) {
        let dto = self.dto.get().filter(|_| self.can_edit_secondary());
        let wanted = self.wanted_text();
        let mut found = Vec::new();
        if let Some(dto) = dto {
            let tagged: HashSet<i32> = self.secondary_ids().into_iter().collect();
            found = self.categories.to_vec();
            found.retain(|category| {
                Some(category.id) != dto.category_id
                    && !tagged.contains(&category.id)
                    && media_category_rules::can_also_belong(dto.kind, category.kind)
            });
            if !wanted.is_empty() {
                let folded = category_order::fold(&wanted);
                found.retain(|category| category_order::matches_filter(&category_order::fold(category.path()), &wanted));
                // Tri stable : l'ordre de l'arbre ensuite.
                found.sort_by_key(|category| !category_order::fold(&category.name).starts_with(&folded));
            }
        }
        self.category_suggestions
            .replace_all(found.into_iter().map(SecondaryCategorySuggestion::new));
        let first = if wanted.is_empty() {
            None
        } else {
            self.category_suggestions.get(0)
        };
        self.selected_suggestion.set(first);
    }

    pub(super) fn highlight(&self, suggestion: Option<Rc<SecondaryCategorySuggestion>>) {
        let before = self.highlighted.replace(suggestion.clone());
        if let Some(before) = before {
            before.is_selected.set(false);
        }
        if let Some(suggestion) = suggestion {
            suggestion.is_selected.set(true);
        }
    }

    /// ↑ ↓ depuis le champ : la frappe reste au champ, la proposition choisie change.
    pub fn move_suggestion(&self, delta: i32) {
        let count = self.category_suggestions.len() as i32;
        if count == 0 {
            return;
        }
        let selected = self.selected_suggestion.get();
        let index = match selected.and_then(|suggestion| self.category_suggestions.index_of(&suggestion)) {
            Some(index) => index as i32,
            None if delta > 0 => -1,
            None => count,
        };
        let next = (index + delta).clamp(0, count - 1);
        self.selected_suggestion.set(self.category_suggestions.get(next as usize));
    }

    pub(super) fn can_change_secondary(&self) -> bool {
        self.can_edit_secondary() && !self.is_secondary_busy.get() && !self.is_busy.get()
    }

    /// Entrée dans le champ (la proposition choisie) ou clic sur une proposition : le titre entre aussi dans cette categorie.
    pub(super) async fn add_secondary(&self, suggestion: Option<Rc<SecondaryCategorySuggestion>>) {
        let Some(suggestion) = suggestion.or_else(|| self.selected_suggestion.get()) else {
            if !self.wanted_text().is_empty() {
                self.set_status(self.no_suggestion_text(), true);
            }
            return;
        };
        let category = suggestion.category();
        if self.change_secondary(category.id, &category.name, false).await {
            self.new_secondary_text.set("");
        }
    }

    /// Un ajout ou un retrait, un appel au serveur. Vrai si le serveur a repondu sans refus.
    pub(super) async fn change_secondary(&self, category_id: i32, name: &str, remove: bool) -> bool {
        self.is_secondary_busy.set(true);
        let is_done = self.send_secondary(category_id, name, remove).await;
        self.is_secondary_busy.set(false);
        is_done
    }

    async fn send_secondary(&self, category_id: i32, name: &str, remove: bool) -> bool {
        let id = self.media_item_id;
        let request = MediaCategoryMembershipRequest {
            ids: vec![id],
            category_id,
            remove,
        };
        let answer = self.ask(|store| async move { store.set_secondary_category(&request).await }).await;
        let result = match answer {
            Ok(result) => result,
            Err(error) if is_no_answer(&error) => {
                self.tell_no_answer(category_id, name, remove).await;
                return false;
            }
            Err(error) => {
                self.set_status(format!("{} impossible : {error}", if remove { "Retrait" } else { "Ajout" }), true);
                return false;
            }
        };
        if result.ignored > 0 {
            // Le serveur ne connait plus ce titre : rien n'a change ici.
            self.set_status(
                "Fiche introuvable sur le serveur : elle a peut-être été supprimée ailleurs. Rien n'a changé.",
                true,
            );
            return false;
        }
        let mut text = media_category_rules::summary(&result, name, remove, Some(&self.window_title.get()));
        if result.refused.is_empty() {
            // Ajoute (ou deja la), retire (ou deja parti) : l'etat est connu sans relire.
            let mut ids = self.secondary_ids();
            ids.retain(|other| *other != category_id);
            if !remove {
                ids.push(category_id);
            }
            self.write_secondary_ids(Some(ids));
            text.push_str(match (result.changed > 0, remove) {
                (true, true) => " : il reste dans sa catégorie principale.",
                (true, false) => ". Il garde sa catégorie principale.",
                (false, _) => ".",
            });
            self.set_status(text, false);
        } else {
            // Refus nomme (nature, categorie devenue principale ailleurs) : la fiche relit ses categories pour montrer l'etat du serveur.
            self.reread_secondary().await;
            text.push('.');
            self.set_status(text, true);
        }
        if result.changed > 0 {
            self.secondary_categories_changed.raise(&id);
        }
        result.refused.is_empty()
    }

    /// Sans reponse, le geste a peut-etre abouti : la fiche relue le dit, jamais « refusé ».
    async fn tell_no_answer(&self, category_id: i32, name: &str, remove: bool) {
        let is_reread = self.reread_secondary().await;
        let is_there = self.secondary_ids().contains(&category_id);
        let is_done = is_there != remove;
        let what = if remove {
            format!("retiré de « {name} »")
        } else {
            format!("ajouté à « {name} »")
        };
        let text = if !is_reread {
            format!(
                "Le serveur n'a pas répondu : le titre est peut-être {what}. La fiche n'a pas pu être relue ; rechargez-la avant de recommencer."
            )
        } else if is_done {
            format!("Le serveur n'a pas répondu à temps, mais la fiche relue le confirme : titre {what}.")
        } else {
            let place = if is_there { "toujours dans" } else { "toujours hors de" };
            format!("Le serveur n'a pas répondu à temps. La fiche relue montre le titre {place} « {name} » : recommencez si besoin.")
        };
        self.set_status(text, !is_reread || !is_done);
        self.secondary_categories_changed.raise(&self.media_item_id);
    }

    fn write_secondary_ids(&self, ids: Option<Vec<i32>>) {
        if self.dto.with(Option::is_some) {
            self.update_dto(|dto| dto.secondary_category_ids = ids);
            self.secondary_version.set(self.secondary_version.get() + 1);
        }
        self.refresh_secondary_tags();
    }

    /// Relit les categories secondaires du titre : les autres champs, peut-etre en cours d'edition, ne bougent pas. Faux si la lecture a echoue.
    async fn reread_secondary(&self) -> bool {
        let id = self.media_item_id;
        let fresh = self.ask(move |store| async move { store.detail(id).await }).await;
        match fresh {
            Ok(Some(fresh)) if self.dto.with(Option::is_some) => {
                self.write_secondary_ids(fresh.secondary_category_ids);
                true
            }
            _ => false,
        }
    }
}
