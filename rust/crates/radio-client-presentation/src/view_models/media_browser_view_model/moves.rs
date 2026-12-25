//! Ranger : cibles, deplacement en un seul appel, annulation, dossiers virtuels. Le fichier ne bouge jamais : c'est un classement. La regle de confirmation est au
//! serveur ; le poste pose la question qu'il rend.

use std::{collections::HashSet, rc::Rc};

use radio_audio::TimeSpan;
use radio_contracts::{MediaItemDto, MediaMoveRequest, MediaMoveResultDto, MediaMoveUndoDto, media_move_rules, text};

use super::{MediaBrowserViewModel, MediaNodeViewModel, MediaRowViewModel, PAGE_SIZE, is_no_answer, parent_folder_id};
use crate::{
    numbers::french_integer,
    services::{ConfirmRequest, wording},
};

/// En dessous de ce nombre de categories et de dossiers, la liste se parcourt d'un coup d'oeil : pas de champ de filtre.
pub const TREE_FILTER_MINIMUM: usize = 12;
/// Temps de survol d'un dossier replie, pendant un glisser, avant qu'il se deplie.
pub const DROP_HOVER_DELAY: TimeSpan = TimeSpan::from_millis(600);
/// Combien de temps la phrase qui suit un deplacement reste ecrite ; l'annulation au clavier marche encore apres.
pub const MOVE_NOTICE_LIFETIME: TimeSpan = TimeSpan::from_secs(20);
/// La phrase du geste : ce que la rotation fera, et ce qui ne bouge pas.
pub const ROTATION_SENTENCE: &str = "La rotation les tirera de là à la prochaine génération ; les heures déjà générées et les lignes déjà dans la playlist ne changent pas.";
const ROTATION_SENTENCE_ONE: &str =
    "La rotation le tirera de là à la prochaine génération ; les heures déjà générées et les lignes déjà dans la playlist ne changent pas.";

type Row = Rc<MediaRowViewModel>;

/// Ou ranger des elements : une categorie (unique par element) ou un dossier virtuel (une appartenance).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaMoveTarget {
    pub is_folder: bool,
    pub id: i32,
    pub name: String,
}

/// Ce qu'un noeud de l'arbre recoit ; `None` pour Tout, un groupe, un etat.
pub fn target_of(node: &MediaNodeViewModel) -> Option<MediaMoveTarget> {
    let dto = node.dto();
    let (is_folder, id) = dto.category_id.map(|id| (false, id)).or(dto.folder_id.map(|id| (true, id)))?;
    Some(MediaMoveTarget {
        is_folder,
        id,
        name: node.display_label().to_owned(),
    })
}

pub(super) fn count_of(count: usize) -> String {
    match count {
        1 => "1 élément".to_owned(),
        _ => format!("{} éléments", french_integer(count as i64)),
    }
}

/// « « Artiste — Titre » » pour une ligne, « 12 éléments » sinon.
pub(super) fn what(rows: &[Row]) -> String {
    match rows {
        [row] => format!("« {} »", row.headline()),
        _ => count_of(rows.len()),
    }
}

pub(super) fn ids_of(rows: &[Row]) -> Vec<i64> {
    rows.iter().map(|row| row.id()).collect()
}

impl MediaBrowserViewModel {
    // ------------------------------------------------------------------ deplacer

    /// Le magasin sait ranger, et le compte a le droit de classer.
    pub fn can_move(&self) -> bool {
        self.can_edit && self.store.can_move_media()
    }

    pub fn move_disabled_reason(&self) -> &'static str {
        if self.can_move() {
            ""
        } else if self.can_edit {
            "Indisponible sur ce poste"
        } else {
            "Votre compte n'a pas le droit de classer la médiathèque de cette station"
        }
    }

    /// Le dossier virtuel ouvert : c'est celui que la selection quitte quand elle part vers un autre dossier.
    pub fn current_folder(&self) -> Option<MediaMoveTarget> {
        let node = self.current_folder_node()?;
        Some(MediaMoveTarget {
            is_folder: true,
            id: node.dto().folder_id?,
            name: node.display_label().to_owned(),
        })
    }

    pub fn shows_folder(&self) -> bool {
        self.selected_node.with(|node| node.as_ref().is_some_and(|node| node.is_folder()))
    }

    pub fn take_out_of_folder_label(&self) -> String {
        let folder = self.current_folder();
        folder
            .map(|folder| format!("Retirer du dossier « {} »", folder.name))
            .unwrap_or_default()
    }

    pub fn delete_folder_label(&self) -> String {
        let folder = self.current_folder();
        folder
            .map(|folder| format!("Supprimer le dossier « {} »…", folder.name))
            .unwrap_or_default()
    }

    pub(super) fn can_move_rows(&self) -> bool {
        self.can_move() && !self.is_disabled_view() && self.has_target_rows()
    }

    /// Clic droit dans un dossier virtuel : la selection en sort, et reste en mediatheque.
    pub(super) async fn take_out_of_folder(&self) {
        if let Some(folder) = self.current_folder() {
            let rows = self.target_rows();
            let request = MediaMoveRequest {
                ids: ids_of(&rows),
                from_folder_id: Some(folder.id),
                ..MediaMoveRequest::default()
            };
            self.apply_move(&rows, request, None).await;
        }
    }

    /// Pourquoi ces lignes ne vont pas sur cette cible ; `None` si le depot est possible.
    pub fn move_refusal(&self, rows: &[Row], target: Option<&MediaMoveTarget>) -> Option<String> {
        let Some(target) = target else {
            return Some("Déposez sur une catégorie ou un dossier.".to_owned());
        };
        if !self.can_move() {
            return Some(self.move_disabled_reason().to_owned());
        }
        if self.is_disabled_view() {
            return Some("Remettez d'abord ces fiches en diffusion : une fiche hors diffusion ne se range pas.".to_owned());
        }
        if rows.is_empty() {
            return Some("Choisissez d'abord des lignes.".to_owned());
        }
        if target.is_folder {
            let is_there = self.current_folder().is_some_and(|folder| folder.id == target.id);
            is_there.then(|| format!("Déjà dans le dossier « {} ».", target.name))
        } else {
            let are_there = rows.iter().all(|row| row.dto().category_id == Some(target.id));
            are_there.then(|| format!("Déjà dans « {} ».", target.name))
        }
    }

    /// Ce que le geste va faire, en une phrase : ecrit pendant le glisser et dans « Déplacer vers… », avant que rien ne parte.
    pub fn move_preview(&self, rows: &[Row], target: &MediaMoveTarget) -> String {
        let (what, name, one) = (what(rows), &target.name, rows.len() == 1);
        if !target.is_folder {
            let sentence = if one { ROTATION_SENTENCE_ONE } else { ROTATION_SENTENCE };
            return format!("Déplacer {what} vers « {name} ». {sentence}");
        }
        match self.current_folder() {
            Some(from) => {
                let (leaves, keeps) = if one {
                    ("il quitte", "garde sa")
                } else {
                    ("ils quittent", "gardent leur")
                };
                format!(
                    "Déplacer {what} vers le dossier « {name} » : {leaves} « {} » et {keeps} catégorie.",
                    from.name
                )
            }
            None => {
                let keeps = if one { "il garde sa" } else { "ils gardent leur" };
                format!("Ajouter {what} au dossier « {name} » : {keeps} catégorie.")
            }
        }
    }

    /// Range des lignes sur une cible : un seul appel ; le serveur demande confirmation si le geste le justifie. Vrai si le geste a abouti.
    pub async fn move_rows(&self, rows: &[Row], target: &MediaMoveTarget) -> bool {
        if let Some(refusal) = self.move_refusal(rows, Some(target)) {
            self.set_status(refusal, true);
            return false;
        }
        let ids = ids_of(rows);
        let request = if target.is_folder {
            MediaMoveRequest {
                ids,
                folder_id: Some(target.id),
                from_folder_id: self.current_folder().map(|folder| folder.id),
                ..MediaMoveRequest::default()
            }
        } else {
            MediaMoveRequest {
                ids,
                category_id: Some(target.id),
                ..MediaMoveRequest::default()
            }
        };
        self.apply_move(rows, request, Some(target)).await
    }

    async fn apply_move(&self, rows: &[Row], mut request: MediaMoveRequest, target: Option<&MediaMoveTarget>) -> bool {
        let send = |request: MediaMoveRequest| self.ask(|store| async move { store.move_media(&request).await });
        let mut answer = send(request.clone()).await;
        if let Ok(result) = &answer
            && !result.applied
        {
            let question = result
                .confirm_question
                .clone()
                .unwrap_or_else(|| "Déplacer ces éléments ?".to_owned());
            let detail = result.confirm_detail.clone().unwrap_or_default();
            if !self.confirm(ConfirmRequest::normal(question, detail, "Déplacer")).await {
                return false;
            }
            request.confirmed = true;
            answer = send(request.clone()).await;
        }
        let result = match answer {
            Ok(result) => result,
            Err(error) => {
                self.set_status(format!("Déplacement impossible : {error} Rien n'a changé."), true);
                return false;
            }
        };
        self.set_status("", false);
        // Avant d'ecrire la phrase : la ligne deplacee sort peut-etre de la liste.
        let outcome = self.move_outcome(rows, &request, target, &result);
        if let Some(undo) = result.undo {
            self.last_membership.replace(None);
            self.last_move.replace(Some((undo.clone(), ids_of(rows))));
            self.undo_changed.raise();
            self.apply_move_locally(&request, &undo);
        }
        self.show_move_notice(outcome);
        self.refresh_tree().await;
        true
    }

    /// La phrase ecrite apres le geste : ce qui a change, ce qui ne bouge pas, ce qui reste a part.
    fn move_outcome(
        &self,
        rows: &[Row],
        request: &MediaMoveRequest,
        target: Option<&MediaMoveTarget>,
        result: &MediaMoveResultDto,
    ) -> String {
        let (moved, one) = (result.moved, result.moved == 1);
        let what = if one && rows.len() == 1 {
            what(rows)
        } else {
            count_of(moved.max(0) as usize)
        };
        let done = |verb: &str| format!("{verb}{}", if one { "" } else { "s" });
        let mut parts = Vec::new();
        match target {
            None if moved == 0 => parts.push("Rien à retirer de ce dossier.".to_owned()),
            Some(target) if moved == 0 => parts.push(format!("Rien à déplacer : déjà dans « {} ».", target.name)),
            None => {
                let stays = if one { "il reste" } else { "ils restent" };
                parts.push(format!("{what} {} du dossier ; {stays} en médiathèque.", done("retiré")));
            }
            Some(target) if target.is_folder && request.from_folder_id.is_none() => {
                parts.push(format!("{what} {} au dossier « {} ».", done("ajouté"), target.name));
            }
            Some(target) if target.is_folder => {
                parts.push(format!("{what} {} vers le dossier « {} ».", done("déplacé"), target.name));
            }
            Some(target) => {
                parts.push(format!("{what} {} vers « {} ».", done("déplacé"), target.name));
                parts.push(if one { ROTATION_SENTENCE_ONE } else { ROTATION_SENTENCE }.to_owned());
            }
        }
        if moved > 0 && result.unchanged > 0 {
            let were = if result.unchanged == 1 { "y était" } else { "y étaient" };
            parts.push(format!("{} {were} déjà.", count_of(result.unchanged as usize)));
        }
        let category = request.category_id.and_then(|id| self.category(id));
        if let Some(category) = category.filter(|_| result.kind_changed > 0) {
            let pass = if result.kind_changed == 1 { "passe" } else { "passent" };
            parts.push(format!(
                "Nature : {} {pass} en {}.",
                result.kind_changed,
                wording::kind_name(category.kind)
            ));
        }
        match result.secondary_removed {
            ..=0 => {}
            1 => parts.push("1 catégorie secondaire retirée : la nouvelle nature ne va plus avec elle.".to_owned()),
            n => parts.push(format!(
                "{n} catégories secondaires retirées : la nouvelle nature ne va plus avec elles."
            )),
        }
        if result.ignored > 0 {
            let unknown = if result.ignored == 1 { "inconnu" } else { "inconnus" };
            parts.push(format!("{} {unknown} du serveur.", count_of(result.ignored as usize)));
        }
        parts.join(" ")
    }

    /// La liste suit tout de suite : ce qui n'a plus sa place dans la vue en sort (une ligne voisine devient courante), le reste ecrit sa nouvelle categorie.
    /// L'arbre et la synchronisation relisent derriere.
    fn apply_move_locally(&self, request: &MediaMoveRequest, undo: &MediaMoveUndoDto) {
        let query = self.build_query(0, PAGE_SIZE);
        let mut leaving = Vec::new();
        if query.folder_id.is_some() && undo.from_folder_id == query.folder_id {
            leaving.extend(&undo.folder_removed);
        }
        let category = request.category_id.and_then(|id| self.category(id));
        if let Some(category) = category {
            let moved: HashSet<i64> = undo.categories.iter().flat_map(|group| &group.ids).copied().collect();
            let mut changed = false;
            for (index, row) in self.all.to_vec().iter().enumerate().filter(|(_, row)| moved.contains(&row.id())) {
                let kind = media_move_rules::kind_after_move(row.kind(), category.kind);
                let stays = query.category_id.is_none_or(|shown| self.is_in_category(Some(category.id), shown))
                    && query.kind.is_none_or(|shown| shown == kind);
                if !stays {
                    leaving.push(row.id());
                    continue;
                }
                let mut dto = MediaItemDto {
                    category_id: Some(category.id),
                    kind,
                    ..row.dto().clone()
                };
                if let Some(secondary) = &mut dto.secondary_category_ids {
                    secondary.retain(|id| *id != category.id);
                }
                self.all.set(index, self.to_row(dto));
                changed = true;
            }
            if changed {
                self.project_in_place();
            }
        }
        self.remove_rows(&leaving);
    }

    // ------------------------------------------------------------------ phrase du geste

    pub fn has_move_notice(&self) -> bool {
        self.move_notice.with(|notice| !notice.is_empty())
    }

    pub(super) fn show_move_notice(&self, text: String) {
        self.move_notice.set(text);
        self.move_notice_remaining.set(MOVE_NOTICE_LIFETIME);
    }

    pub(super) fn tick_move_notice(&self, delta: TimeSpan) {
        if self.has_move_notice() {
            self.move_notice_remaining.set(self.move_notice_remaining.get() - delta);
            if self.move_notice_remaining.get() <= TimeSpan::ZERO {
                self.move_notice.set("");
            }
        }
    }

    // ------------------------------------------------------------------ annuler

    /// Le dernier geste qui se defait (une suppression est definitive, elle ne se defait pas).
    pub fn undo_label(&self) -> String {
        self.undo_changed.track();
        if self.last_move.borrow().is_some() {
            return "Annuler le dernier déplacement".to_owned();
        }
        match &*self.last_membership.borrow() {
            Some(undo) if undo.was_add => format!("Annuler l'ajout à « {} »", undo.name),
            Some(undo) => format!("Annuler le retrait de « {} »", undo.name),
            None => "Annuler".to_owned(),
        }
    }

    pub(super) fn can_undo_last(&self) -> bool {
        self.undo_changed.track();
        self.can_move() && (self.last_move.borrow().is_some() || self.last_membership.borrow().is_some())
    }

    /// Oublie le deplacement a defaire.
    pub(super) fn take_last_move(&self) -> Option<(MediaMoveUndoDto, Vec<i64>)> {
        let last = self.last_move.take();
        if last.is_some() {
            self.undo_changed.raise();
        }
        last
    }

    pub(super) async fn undo_last(&self) {
        let Some((undo, ids)) = self.take_last_move() else {
            self.undo_membership().await;
            return;
        };
        self.move_notice.set("");
        let undone = match self.ask(|store| async move { store.undo_move(&undo).await }).await {
            Ok(undone) => undone,
            Err(error) => {
                self.set_status(format!("Annulation impossible : {error}"), true);
                return;
            }
        };
        self.search().await;
        let row = self.items.with(|items| items.iter().find(|row| ids.contains(&row.id())).cloned());
        if let Some(row) = row {
            self.selected_item.set(row.clone());
            self.reveal_requested.raise(&row);
        }
        let back = match ids.len() {
            1 => "l'élément est de retour".to_owned(),
            count => format!("{} éléments de retour", french_integer(count as i64)),
        };
        let secondary = match undone.secondary_removed {
            0 => String::new(),
            1 => " · 1 catégorie secondaire retirée : la nature remise ne va plus avec elle".to_owned(),
            n => format!(" · {n} catégories secondaires retirées : la nature remise ne va plus avec elles"),
        };
        self.set_status(format!("Déplacement annulé : {back}{secondary}"), false);
        self.refresh_tree().await;
    }

    // ------------------------------------------------------------------ dossiers virtuels

    /// Cree un dossier a la racine, ou dans `parent` ; rend sa cible, ou `None` (saisie refusee : le message est ecrit).
    pub async fn create_folder(&self, name: &str, parent: Option<&MediaMoveTarget>) -> Option<MediaMoveTarget> {
        let parent = parent.filter(|parent| parent.is_folder);
        let parent_id = parent.map(|parent| parent.id);
        let sent = name.to_owned();
        let error = match self
            .ask(move |store| async move { store.create_folder(&sent, parent_id).await })
            .await
        {
            Ok(folder) => {
                self.refresh_tree().await;
                let place = parent.map(|parent| format!(" dans « {} »", parent.name)).unwrap_or_default();
                self.set_status(format!("Dossier « {} » créé{place} : glissez-y des lignes", folder.name), false);
                return Some(MediaMoveTarget {
                    is_folder: true,
                    id: folder.id,
                    name: folder.name,
                });
            }
            Err(error) => error,
        };
        if !is_no_answer(&error) {
            self.set_status(format!("Dossier non créé : {error}"), true);
            return None;
        }
        // Sans reponse, le dossier est peut-etre cree : l'arbre relu le dit (jamais un echec que le serveur n'a pas dit).
        let name = name.trim();
        if !self.refresh_tree().await {
            self.set_status(
                format!(
                    "Le serveur n'a pas répondu : le dossier « {name} » est peut-être créé. L'arbre n'a pas pu être relu ; vérifiez-le avant de recommencer."
                ),
                false,
            );
            return None;
        }
        let made = self.nodes.with(|nodes| {
            let is_made = |node: &&Rc<MediaNodeViewModel>| {
                node.is_folder() && parent_folder_id(node) == parent_id && text::eq_ignore_case(node.display_label(), name)
            };
            nodes.iter().find(is_made).and_then(|node| target_of(node))
        });
        self.set_status(
            match &made {
                Some(made) => format!(
                    "Dossier « {} » créé (le serveur a répondu en retard, l'arbre relu le montre)",
                    made.name
                ),
                None => format!(
                    "Le serveur n'a pas répondu et le dossier « {name} » n'apparaît pas encore dans l'arbre relu : le serveur l'a peut-être encore en cours, relisez avant de recommencer."
                ),
            },
            false,
        );
        made
    }

    /// Clic droit sur un dossier : il disparait apres confirmation, ses elements restent en mediatheque.
    pub(super) async fn delete_folder(&self) {
        let Some((folder, node)) = self.current_folder().zip(self.selected_node.get()) else {
            return;
        };
        let members = match node.count.get() {
            0 => "Il est vide.".to_owned(),
            1 => "L'élément qu'il contient reste dans la médiathèque.".to_owned(),
            n => format!("Les {n} éléments qu'il contient restent dans la médiathèque."),
        };
        let question = ConfirmRequest::destructive(
            format!("Supprimer le dossier « {} » ?", folder.name),
            format!("{members} Les fichiers ne bougent pas."),
            "Supprimer le dossier",
        );
        if !self.confirm(question.or_else("Garder le dossier")).await {
            return;
        }
        match self.ask(move |store| async move { store.delete_folder(folder.id).await }).await {
            Ok(_) => {
                self.selected_node.set(self.first_node());
                self.refresh_tree().await;
                self.set_status(format!("Dossier « {} » supprimé", folder.name), false);
            }
            Err(error) => self.set_status(format!("Dossier non supprimé : {error}"), true),
        }
    }
}
