//! Ce qui se fait sur des lignes : inserer, pre-ecouter, copier, supprimer, remettre en diffusion, ajouter des fichiers.

use std::{path::PathBuf, rc::Rc};

use radio_contracts::{MediaDeleteRequest, MediaDetailDto, MediaItemDto, MediaUploadResultDto, media_delete_rules, text};

use super::{MediaBrowserViewModel, MediaNodeViewModel, MediaRowViewModel, PAGE_SIZE, RowPlace, item_of, moves::ids_of};
use crate::{
    abstractions::start,
    services::ConfirmRequest,
    shortcuts::shortcut_catalog::display,
    view_models::{MediaImportItem, MediaImportQueue, time_text},
};

type Row = Rc<MediaRowViewModel>;

impl MediaBrowserViewModel {
    // ------------------------------------------------------------------ insertion

    /// Lignes a inserer : sans les fichiers manquants ni les fiches hors diffusion.
    fn insertable_rows(&self) -> Vec<Row> {
        let mut rows = self.target_rows();
        rows.retain(|row| !row.is_missing() && !row.is_disabled());
        rows
    }

    pub(super) fn can_insert(&self) -> bool {
        !self.insertable_rows().is_empty() && self.target.as_ref().is_some_and(|target| target.can_insert())
    }

    /// « En suivant » empile juste apres la ligne courante : on insere du dernier au premier pour garder l'ordre affiche.
    pub(super) async fn insert(&self, at_end: bool) {
        let Some(target) = &self.target else { return };
        let mut rows = self.insertable_rows();
        if rows.is_empty() {
            return;
        }
        let selected = self.selected_rows.len();
        let skipped = if selected > 1 { selected.saturating_sub(rows.len()) } else { 0 };
        let mut text = match rows.as_slice() {
            [row] => target.confirmation(&row.headline(), at_end),
            rows => format!(
                "{} éléments ajoutés {} ({})",
                rows.len(),
                if at_end { "en fin" } else { "en suivant" },
                target.label()
            ),
        };
        if !at_end {
            rows.reverse();
        }
        let (mut warning, mut notice) = (None, None);
        for row in rows {
            if let Some(refusal) = target.insert(row.id(), at_end).await {
                self.set_status(refusal, true);
                return;
            }
            warning = warning.or_else(|| target.last_warning());
            notice = notice.or_else(|| target.last_notice());
        }
        if skipped > 0 {
            let s = if skipped > 1 { "s" } else { "" };
            text.push_str(&format!(" · {skipped} fichier{s} manquant{s} ignoré{s}"));
        }
        // Recalage par les gardes du direct : ou l'element est alle, et pourquoi.
        if let Some(notice) = notice {
            text.push_str(&format!(" · {notice}"));
        }
        if let Some(warning) = warning {
            text.push_str(&format!(" · attention : {warning}"));
        }
        self.set_status(text, false);
    }

    // ------------------------------------------------------------------ pre-ecoute

    pub fn is_pfl_playing(&self) -> bool {
        self.pfl_title.with(Option::is_some)
    }

    pub fn pfl_label(&self) -> String {
        self.pfl_title
            .get()
            .map_or_else(|| "PFL".to_owned(), |title| format!("PFL : {title}"))
    }

    pub(super) fn can_audition(&self) -> bool {
        self.pfl.as_ref().is_some_and(|pfl| pfl.is_available())
    }

    fn stop_pfl(&self) {
        if let Some(pfl) = &self.pfl {
            pfl.stop();
        }
        self.clear_pfl_indicator();
    }

    /// Arrete la pre-ecoute en cours, sinon lance celle de la ligne courante.
    pub(super) async fn toggle_pfl(&self) {
        if self.is_pfl_playing() {
            self.stop_pfl();
        } else if let Some(row) = self.selected_item.get() {
            self.start_pfl(row).await;
        }
    }

    /// Pre-ecoute de cette ligne (remplace celle en cours) ; une seconde fois sur la meme ligne l'arrete.
    pub(super) async fn audition_row(&self, row: Row) {
        if self.is_pfl_playing() {
            let is_same = self.pfl_row.borrow().as_ref() == Some(&row);
            self.stop_pfl();
            if is_same {
                return;
            }
        }
        self.start_pfl(row).await;
    }

    async fn start_pfl(&self, row: Row) {
        let Some(pfl) = &self.pfl else { return };
        match pfl.play(&row.to_playlist_item(row.id())).await {
            Err(error) => self.set_status(format!("Pré-écoute impossible : {error}"), true),
            Ok(false) => self.set_status(
                format!("Pré-écoute impossible : fichier de « {} » introuvable depuis ce poste", row.title()),
                true,
            ),
            Ok(true) => {
                row.is_auditioning.set(true);
                self.pfl_title.set(row.title().to_owned());
                self.set_status(
                    format!("Pré-écoute : {} · {} pour arrêter", row.headline(), display("Ctrl+P")),
                    false,
                );
                self.pfl_row.replace(Some(row));
            }
        }
    }

    pub(super) fn clear_pfl_indicator(&self) {
        if let Some(row) = self.pfl_row.take() {
            row.is_auditioning.set(false);
        }
        self.pfl_title.set(None);
    }

    // ------------------------------------------------------------------ presse-papiers

    /// Chemin du fichier ; ceux de la selection multiple, un par ligne.
    pub(super) fn copy_path(&self) {
        let rows = self.target_rows();
        let (Some(clipboard), Some(first)) = (&self.clipboard, rows.first()) else {
            return;
        };
        let paths: Vec<_> = rows.iter().map(|row| row.file_path()).collect();
        start(clipboard.set_text(&paths.join(LINE_END)));
        self.set_status(
            match rows.len() {
                1 => format!("Chemin copié : {}", first.file_path()),
                count => format!("{count} chemins copiés"),
            },
            false,
        );
    }

    // ------------------------------------------------------------------ ligne relue

    /// Apres modification d'une fiche : la ligne est relue pour refleter le changement.
    pub async fn refresh_item(&self, id: i64) {
        let Ok(Some(detail)) = self.ask(move |store| async move { store.detail(id).await }).await else {
            return;
        };
        let found = self
            .all
            .with(|rows| rows.iter().position(|row| row.id() == id).map(|at| (at, rows[at].clone())));
        let Some((index, was)) = found else { return };
        let dto = MediaItemDto {
            title: detail.title,
            artist: detail.artist,
            album: detail.album,
            year: detail.year,
            kind: detail.kind,
            category_id: detail.category_id,
            ..was.dto().clone()
        };
        let place = RowPlace {
            category_name: detail.category_name.unwrap_or_default(),
            category_color: detail
                .category_id
                .and_then(|id| self.category(id))
                .and_then(|category| category.color),
            ..RowPlace::default()
        };
        let row = MediaRowViewModel::new(dto, place, (self.utc_now)());
        self.all.set(index, row.clone());
        if let Some(shown) = self.items.with(|items| items.iter().position(|row| row.id() == id)) {
            self.items.set(shown, row.clone());
        }
        self.selected_item.set(row);
    }

    // ------------------------------------------------------------------ ajout de fichiers

    /// Categorie cible des ajouts : le noeud de categorie choisi, ou la categorie Nouveautés si ce filtre rapide est actif ; `None` = a choisir dans la bande.
    pub fn target_category_id(&self) -> Option<i32> {
        let is_new = self.active_quick_filter.get() == Some("new");
        let new_category = self.new_category_id.get().filter(|_| is_new);
        new_category.or_else(|| self.selected_node.with(|node| node.as_ref()?.dto().category_id))
    }

    pub fn target_category_name(&self) -> Option<String> {
        self.target_category_id()
            .and_then(|id| self.category(id))
            .map(|category| category.name)
    }

    /// Met des chemins (fichiers ou dossiers) en file d'import. `node` : noeud de l'arbre recevant le depot (sa categorie, ou a choisir pour un type ou un filtre) ;
    /// `None` : la cible courante. Rend le nombre de fichiers audio retenus.
    pub async fn enqueue_files(&self, paths: Vec<PathBuf>, node: Option<&MediaNodeViewModel>) -> usize {
        if !self.can_upload() {
            self.set_status(self.upload_disabled_reason(), true);
            return 0;
        }
        let category = match node {
            Some(node) => node.dto().category_id,
            None => self.target_category_id(),
        };
        let name = category
            .and_then(|id| self.category(id))
            .map(|category| category.name)
            .or_else(|| Some(node?.label().to_owned()))
            .filter(|_| category.is_some());
        let added = self.imports.enqueue(paths, category, name.as_deref()).await;
        if added == 0 {
            let formats = MediaImportQueue::AUDIO_EXTENSIONS
                .map(|extension| extension.trim_start_matches('.'))
                .join(", ");
            self.set_status(format!("Aucun fichier audio à ajouter (formats : {formats})"), true);
            return 0;
        }
        let count = match added {
            1 => "1 fichier".to_owned(),
            _ => format!("{added} fichiers"),
        };
        let name = name.unwrap_or_default();
        self.set_status(
            if category.is_none() {
                format!("{count} à ajouter : choisissez la catégorie dans la bande « Ajouts », puis « Démarrer les envois »")
            } else if self.imports.keep_file_tags.get() {
                format!("{count} à ajouter dans {name}")
            } else {
                format!("{count} à ajouter dans {name} : « Démarrer les envois » dans la bande « Ajouts »")
            },
            false,
        );
        added
    }

    /// Un envoi a abouti : la ligne entre dans la liste si elle repond au filtre courant (tri respecte) et devient la ligne courante.
    pub(super) fn on_import_completed(&self, _import: &Rc<MediaImportItem>, result: &MediaUploadResultDto) {
        let detail = &result.item;
        let category = detail.category_id.and_then(|id| self.category(id));
        let category_name = detail.category_name.clone().or_else(|| Some(category.as_ref()?.name.clone()));
        let mut row = self.all.with(|rows| rows.iter().find(|row| row.id() == detail.id).cloned());
        if row.is_none() && self.matches(detail) {
            let place = RowPlace {
                category_name: category_name.clone().unwrap_or_default(),
                category_color: category.and_then(|category| category.color),
                is_disabled: self.is_disabled_view(),
                ..RowPlace::default()
            };
            let added = MediaRowViewModel::new(item_of(detail), place, (self.utc_now)());
            self.all.push(added.clone());
            self.total.set(self.total.get() + 1);
            self.project();
            row = Some(added);
        }
        if let Some(row) = row.as_ref().filter(|row| self.passes_local_filter(row)) {
            self.selected_item.set(row.clone());
            self.selected_rows.replace_all([row.clone()]);
            self.reveal_requested.raise(row);
        }
        let headline = time_text::item_label(&detail.artist, &detail.title);
        let place = category_name.unwrap_or_else(|| "la médiathèque".to_owned());
        let mut text = if result.created {
            format!("« {headline} » ajouté dans {place}")
        } else {
            format!("« {headline} » était déjà dans {place} : rien n'a été créé")
        };
        if row.is_none() {
            text.push_str(" (hors du filtre affiché)");
        }
        if let Some(warning) = &result.warning {
            text.push_str(&format!(" · attention : {warning}"));
        }
        self.set_status(text, false);
    }

    /// La fiche repond-elle a la requete courante ? Approximation locale ; un dossier virtuel n'est pas connu du poste.
    pub fn matches(&self, detail: &MediaDetailDto) -> bool {
        const WEEK_MS: i64 = 7 * 24 * 3_600_000;
        let query = self.build_query(0, PAGE_SIZE);
        let now = (self.utc_now)();
        let passes_filter = match query.filter.as_deref() {
            Some("missing") => detail.is_missing,
            Some("trash" | "disabled") => !detail.is_enabled,
            Some("expired") => detail.end_date.is_some_and(|end| end < now),
            Some("recent") => detail.added_at >= now.add_ms(-WEEK_MS),
            Some("all") => true,
            _ => detail.is_enabled && !detail.is_missing,
        };
        let in_category = |shown: i32| self.is_in_category(detail.category_id, shown);
        let has_text = |wanted: String| {
            let album = detail.album.as_deref().unwrap_or_default();
            let text = text::upper(&format!("{} {} {album}", detail.artist, detail.title));
            wanted.split(' ').all(|word| text.contains(&text::upper(word)))
        };
        passes_filter
            && query.folder_id.is_none()
            && query.kind.is_none_or(|kind| detail.kind == kind)
            && query.category_id.is_none_or(in_category)
            && query.text.is_none_or(has_text)
    }

    // ------------------------------------------------------------------ suppression definitive, fiches hors diffusion

    /// Dans la vue hors diffusion, seulement face a un serveur qui supprime pour de bon : sinon il n'y a rien a faire.
    pub(super) fn can_delete(&self) -> bool {
        self.store.can_delete_media() && self.has_target_rows() && (self.store.deletes_for_good() || !self.is_disabled_view())
    }

    /// Le serveur dit d'abord ce qui se passera (refus nommes, heures a venir touchees), le poste le demande avec la question du serveur, en rouge, puis la meme
    /// demande confirmee supprime fiches et fichiers en un seul appel.
    pub(super) async fn delete(&self) {
        let rows = self.target_rows();
        if rows.is_empty() {
            return;
        }
        if !self.store.deletes_for_good() {
            self.disable_on_older_server(&rows).await;
            return;
        }
        self.take_last_move();
        self.move_notice.set("");
        let send = |ids: Vec<i64>, confirmed: bool| {
            let request = MediaDeleteRequest { ids, confirmed };
            self.ask(|store| async move { store.delete(&request).await })
        };
        let preview = match send(ids_of(&rows), false).await {
            Ok(preview) => preview,
            Err(error) => {
                self.set_status(format!("Suppression impossible : {error}"), true);
                return;
            }
        };
        if preview.deletable == 0 {
            // Les refus disent pourquoi (a l'antenne, dans la playlist, creneau d'horloge, campagne…).
            self.set_status(
                if preview.refused.is_empty() {
                    "Rien à supprimer : ces éléments n'existent plus".to_owned()
                } else {
                    media_delete_rules::summary(&preview)
                },
                true,
            );
            return;
        }
        let question = preview
            .confirm_question
            .clone()
            .unwrap_or_else(|| media_delete_rules::question(preview.deletable, None));
        let detail = preview
            .confirm_detail
            .clone()
            .unwrap_or_else(|| media_delete_rules::detail(preview.deletable, preview.future_lines, &preview.refused, 0));
        if !self
            .confirm(ConfirmRequest::destructive(question, detail, "Supprimer définitivement"))
            .await
        {
            return;
        }
        let mut ids = ids_of(&rows);
        ids.retain(|id| preview.refused.iter().all(|refusal| refusal.id != *id));
        let mut done = match send(ids, true).await {
            Ok(done) => done,
            Err(error) => {
                self.set_status(format!("Suppression impossible : {error}"), true);
                self.search().await;
                return;
            }
        };
        let deleted: Vec<i64> = done.deleted.iter().map(|item| item.id).collect();
        self.remove_rows(&deleted);
        if self.is_disabled_view() {
            self.bump_disabled_count(-(deleted.len() as i32));
        }
        done.refused.splice(..0, preview.refused);
        self.set_status(media_delete_rules::summary(&done), deleted.is_empty() || !done.refused.is_empty());
        self.refresh_tree().await;
    }

    /// Un serveur qui n'a que l'ancienne corbeille, reversible : la question dit ce qui se passe vraiment (fiche hors diffusion, fichier garde).
    async fn disable_on_older_server(&self, rows: &[Row]) {
        let what = match rows {
            [row] => format!("« {} »", row.headline()),
            _ => format!("ces {} éléments", rows.len()),
        };
        let question = ConfirmRequest::normal(
            format!("Mettre {what} hors diffusion ?"),
            "Ce serveur ne supprime pas encore (contrat 1.24 requis) : la fiche sort des tirages et de l'antenne, son fichier est gardé. Le filtre « Hors diffusion » la remet en diffusion ; mettez le serveur à jour pour supprimer.",
            "Mettre hors diffusion",
        );
        if !self.confirm(question).await {
            return;
        }
        let (mut done, mut failed) = (Vec::new(), 0);
        for id in ids_of(rows) {
            match self.ask(move |store| async move { store.disable(id).await }).await {
                Ok(true) => done.push(id),
                Ok(false) => failed += 1,
                Err(error) => {
                    self.set_status(format!("Mise hors diffusion impossible : {error}"), true);
                    self.remove_rows(&done);
                    return;
                }
            }
        }
        self.remove_rows(&done);
        let mut text = match headline_of_only(rows, &done) {
            Some(headline) => format!("« {headline} » mis hors diffusion (fichier gardé)"),
            None => format!("{} éléments mis hors diffusion (fichiers gardés)", done.len()),
        };
        if failed > 0 {
            text.push_str(&format!(
                " · {failed} déjà hors diffusion ou introuvable{}",
                if failed > 1 { "s" } else { "" }
            ));
        }
        self.set_status(text, done.is_empty());
        self.bump_disabled_count(done.len() as i32);
        self.refresh_tree().await;
    }

    /// Dans la vue hors diffusion : la selection redevient diffusable.
    pub(super) async fn restore(&self) {
        let rows = self.target_rows();
        let mut restored = Vec::new();
        for id in ids_of(&rows) {
            match self.ask(move |store| async move { store.restore(id).await }).await {
                Ok(true) => restored.push(id),
                Ok(false) => {}
                Err(error) => {
                    self.set_status(format!("Remise en diffusion impossible : {error}"), true);
                    self.remove_rows(&restored);
                    return;
                }
            }
        }
        self.remove_rows(&restored);
        self.set_status(
            match headline_of_only(&rows, &restored) {
                Some(headline) => format!("« {headline} » remis en diffusion"),
                None => format!("{} éléments remis en diffusion", restored.len()),
            },
            restored.is_empty(),
        );
        self.bump_disabled_count(-(restored.len() as i32));
        self.refresh_tree().await;
    }

    fn is_loaded(&self, id: i64) -> bool {
        self.all.with(|rows| rows.iter().any(|row| row.id() == id))
    }

    /// La fiche a supprime l'element : sa ligne quitte la liste.
    pub async fn on_item_deleted_elsewhere(&self, id: i64) {
        if self.is_loaded(id) {
            if self.is_disabled_view() {
                self.bump_disabled_count(-1);
            }
            self.remove_rows(&[id]);
        }
        self.refresh_tree().await;
    }

    /// La fiche a remis l'element en diffusion, ou l'a mis hors diffusion : la ligne sort de la vue si elle n'y a plus sa place, sinon elle est relue.
    pub async fn on_item_enabled_elsewhere(&self, id: i64, enabled: bool) {
        if self.is_loaded(id) {
            let shows_all = self
                .selected_node
                .with(|node| node.as_ref().is_some_and(|node| node.dto().filter.as_deref() == Some("all")));
            if shows_all {
                self.refresh_item(id).await;
            } else if enabled == self.is_disabled_view() {
                self.remove_rows(&[id]);
            }
            self.bump_disabled_count(if enabled { -1 } else { 1 });
        }
        self.refresh_tree().await;
    }
}

const LINE_END: &str = if cfg!(windows) { "\r\n" } else { "\n" };

/// Le nom de l'element traite quand il n'y en a qu'un.
fn headline_of_only(rows: &[Row], ids: &[i64]) -> Option<String> {
    let [id] = ids else { return None };
    rows.iter().find(|row| row.id() == *id).map(|row| row.headline())
}
