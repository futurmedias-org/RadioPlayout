//! Un titre dans plusieurs categories : « Ajouter aussi à… » le met dans une categorie secondaire sans le deplacer, « Retirer de cette catégorie » l'en sort. La
//! categorie principale ne bouge pas. Face a un serveur plus ancien, aucun de ces gestes n'est offert.

use std::{collections::HashSet, rc::Rc};

use indexmap::IndexMap;
use radio_contracts::{MediaCategoryMembershipRequest, MediaCategoryMembershipResultDto, media_category_rules};

use super::{
    MediaBrowserViewModel, MediaMoveTarget, MediaRowViewModel,
    moves::{ids_of, what},
};

/// Ce que le geste veut dire, en une phrase.
pub const ALSO_SENTENCE: &str = "Il garde sa catégorie principale ; la rotation pourra le tirer dans chacune, sans le passer plus souvent (les séparations comptent pour le titre).";
const ALSO_SENTENCE_MANY: &str = "Ils gardent leur catégorie principale ; la rotation pourra les tirer dans chacune, sans les passer plus souvent (les séparations comptent pour le titre).";
pub const SECONDARY_TOO_OLD: &str = "Le serveur est trop ancien pour ranger un titre dans plusieurs catégories : mettez-le à jour.";

type Row = Rc<MediaRowViewModel>;

/// Le dernier ajout ou retrait : les categories touchees et leurs elements ; l'annulation fait le geste inverse.
#[derive(Debug)]
pub(super) struct MembershipUndo {
    groups: Vec<(i32, Vec<i64>)>,
    pub was_add: bool,
    pub name: String,
}

fn secondary_ids(row: &MediaRowViewModel) -> &[i32] {
    row.dto().secondary_category_ids.as_deref().unwrap_or_default()
}

/// Deja dans cette categorie, principale ou secondaire.
pub(crate) fn is_in(row: &MediaRowViewModel, category_id: i32) -> bool {
    row.dto().category_id == Some(category_id) || secondary_ids(row).contains(&category_id)
}

impl MediaBrowserViewModel {
    /// Le magasin connait les categories secondaires et le compte a le droit de classer.
    pub fn can_also_add(&self) -> bool {
        self.can_move() && self.store.has_secondary_categories()
    }

    /// Le menu « Ajouter aussi à… » existe ; masque face a un serveur plus ancien.
    pub fn shows_secondary_gestures(&self) -> bool {
        self.store.has_secondary_categories() && !self.is_disabled_view()
    }

    pub fn also_add_disabled_reason(&self) -> &'static str {
        if self.can_also_add() {
            ""
        } else if self.store.has_secondary_categories() {
            self.move_disabled_reason()
        } else {
            SECONDARY_TOO_OLD
        }
    }

    /// Pourquoi ces lignes ne vont pas aussi dans cette categorie ; `None` si c'est possible.
    pub fn also_add_refusal(&self, rows: &[Row], target: Option<&MediaMoveTarget>) -> Option<String> {
        let Some(target) = target.filter(|target| !target.is_folder) else {
            return Some("Déposez sur une catégorie : un dossier se range déjà sans rien remplacer.".to_owned());
        };
        if !self.can_also_add() {
            return Some(self.also_add_disabled_reason().to_owned());
        }
        if self.is_disabled_view() {
            return Some("Remettez d'abord ces fiches en diffusion : une fiche hors diffusion ne se range pas.".to_owned());
        }
        if rows.is_empty() {
            return Some("Choisissez d'abord des lignes.".to_owned());
        }
        let are_there = rows.iter().all(|row| is_in(row, target.id));
        are_there.then(|| format!("Déjà dans « {} ».", target.name))
    }

    /// Ce que « Ajouter aussi » va faire, avant que rien ne parte.
    pub fn also_add_preview(&self, rows: &[Row], target: &MediaMoveTarget) -> String {
        let sentence = if rows.len() == 1 { ALSO_SENTENCE } else { ALSO_SENTENCE_MANY };
        format!("Ajouter {} aussi à « {} ». {sentence}", what(rows), target.name)
    }

    /// Met les lignes aussi dans une categorie : un seul appel ; les refus (nature, categorie principale) sont ecrits. Vrai si l'appel a abouti.
    pub async fn also_add_rows(&self, rows: &[Row], target: &MediaMoveTarget) -> bool {
        if let Some(refusal) = self.also_add_refusal(rows, Some(target)) {
            self.set_status(refusal, true);
            return false;
        }
        let answer = self.set_membership(ids_of(rows), target.id, false).await;
        let result = match answer {
            Ok(result) => result,
            Err(error) => {
                self.set_status(format!("Ajout impossible : {error} Rien n'a changé."), true);
                return false;
            }
        };
        self.set_status("", false);
        let mut notice = media_category_rules::summary(&result, &target.name, false, only_headline(rows).as_deref());
        notice.push('.');
        if result.changed > 0 {
            // L'annulation defait exactement ce que le serveur dit avoir ajoute ; s'il ne le dit pas : ceux qui n'y etaient pas d'apres la liste.
            let added = result
                .changed_ids
                .unwrap_or_else(|| rows.iter().filter(|row| !is_in(row, target.id)).map(|row| row.id()).collect());
            self.remember_membership(vec![(target.id, added)], true, &target.name);
            notice.push(' ');
            notice.push_str(if result.changed == 1 { ALSO_SENTENCE } else { ALSO_SENTENCE_MANY });
        }
        self.show_move_notice(notice);
        self.search().await;
        self.refresh_tree().await;
        true
    }

    async fn set_membership(
        &self,
        ids: Vec<i64>,
        category_id: i32,
        remove: bool,
    ) -> radio_client_core::Result<MediaCategoryMembershipResultDto> {
        let request = MediaCategoryMembershipRequest { ids, category_id, remove };
        self.ask(|store| async move { store.set_secondary_category(&request).await }).await
    }

    /// Les etiquettes de la fiche ont change : liste (marque AUSSI ICI, « +1 ») et compteurs de l'arbre relus ; la ligne reste choisie.
    pub async fn on_secondary_changed_in_sheet(&self, id: i64) {
        self.search().await;
        let row = self.items.with(|items| items.iter().find(|row| row.id() == id).cloned());
        if row.is_some() {
            self.selected_item.set(row);
        }
        self.refresh_tree().await;
    }

    // ------------------------------------------------------------------ retirer de cette categorie

    /// Lignes visees qui sont dans la categorie affichee par une categorie secondaire (marque « AUSSI ICI »).
    fn secondary_here_rows(&self) -> Vec<Row> {
        let mut rows = self.target_rows();
        rows.retain(|row| row.is_secondary_here());
        rows
    }

    pub(super) fn can_remove_from_category(&self) -> bool {
        self.can_also_add() && !self.is_disabled_view() && self.target_category_id().is_some() && !self.secondary_here_rows().is_empty()
    }

    /// Menu « Retirer de « Danse » » : visible dans une categorie, actif sur une ligne marquee « AUSSI ICI ».
    pub fn remove_from_category_label(&self) -> String {
        match self.target_category_name() {
            Some(name) => format!("Retirer de « {name} »"),
            None => "Retirer de cette catégorie".to_owned(),
        }
    }

    pub fn shows_remove_from_category(&self) -> bool {
        self.shows_secondary_gestures() && self.target_category_id().is_some()
    }

    /// Sort les lignes marquees « AUSSI ICI » de la categorie affichee (et de ses sous-categories) ; elles restent dans leur categorie principale et quittent la
    /// liste. Les lignes rangees ici ne bougent pas : on les deplace.
    pub(super) async fn remove_from_category(&self) {
        let Some(shown) = self.target_category_id() else { return };
        let rows = self.secondary_here_rows();
        let skipped = self.target_rows().len() - rows.len();
        let name = self.target_category_name().unwrap_or_else(|| "cette catégorie".to_owned());
        // Une ligne peut etre la par une sous-categorie : un appel par categorie secondaire du sous-arbre affiche.
        let mut by_category: IndexMap<i32, Vec<i64>> = IndexMap::new();
        for row in &rows {
            for id in secondary_ids(row).iter().filter(|id| self.is_in_category(Some(**id), shown)) {
                let ids = by_category.entry(*id).or_default();
                if !ids.contains(&row.id()) {
                    ids.push(row.id());
                }
            }
        }
        let mut total = MediaCategoryMembershipResultDto::default();
        for (category, ids) in &by_category {
            match self.set_membership(ids.clone(), *category, true).await {
                Ok(result) => {
                    total.changed += result.changed;
                    total.refused.extend(result.refused);
                }
                Err(error) => {
                    self.set_status(format!("Retrait impossible : {error}"), true);
                    self.search().await;
                    return;
                }
            }
        }
        self.set_status("", false);
        let mut text = media_category_rules::summary(&total, &name, true, only_headline(&rows).as_deref());
        if total.changed > 0 {
            text.push_str(if rows.len() == 1 {
                " : il reste dans sa catégorie principale."
            } else {
                " : ils restent dans leur catégorie principale."
            });
        }
        match skipped {
            0 => {}
            1 => text.push_str(" 1 élément rangé ici n'a pas bougé : déplacez-le pour l'en sortir."),
            n => text.push_str(&format!(
                " {n} éléments rangés ici n'ont pas bougé : déplacez-les pour les en sortir."
            )),
        }
        let refused: HashSet<i64> = total.refused.iter().map(|refusal| refusal.id).collect();
        let accepted = |ids: Vec<i64>| ids.into_iter().filter(|id| !refused.contains(id)).collect::<Vec<_>>();
        if total.changed > 0 {
            let groups = by_category.into_iter().map(|(category, ids)| (category, accepted(ids))).collect();
            self.remember_membership(groups, false, &name);
        }
        self.show_move_notice(text);
        self.remove_rows(&accepted(ids_of(&rows)));
        self.refresh_tree().await;
    }

    // ------------------------------------------------------------------ annuler

    /// Un seul geste a defaire : le dernier.
    fn remember_membership(&self, groups: Vec<(i32, Vec<i64>)>, was_add: bool, name: &str) {
        self.last_move.replace(None);
        self.last_membership.replace(Some(MembershipUndo {
            groups,
            was_add,
            name: name.to_owned(),
        }));
        self.undo_changed.raise();
    }

    pub(super) async fn undo_membership(&self) {
        let Some(undo) = self.last_membership.take() else { return };
        self.undo_changed.raise();
        self.move_notice.set("");
        for (category, ids) in undo.groups.into_iter().filter(|(_, ids)| !ids.is_empty()) {
            if let Err(error) = self.set_membership(ids, category, undo.was_add).await {
                self.set_status(format!("Annulation impossible : {error}"), true);
                return;
            }
        }
        self.search().await;
        self.set_status(
            if undo.was_add {
                format!("Ajout annulé : plus dans « {} »", undo.name)
            } else {
                format!("Retrait annulé : de nouveau dans « {} »", undo.name)
            },
            false,
        );
        self.refresh_tree().await;
    }
}

/// Le nom de l'element quand il est seul.
fn only_headline(rows: &[Row]) -> Option<String> {
    match rows {
        [row] => Some(row.headline()),
        _ => None,
    }
}
