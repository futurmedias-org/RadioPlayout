//! Recherche, lignes affichees, tri et selection.

use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};

use radio_audio::TimeSpan;
use radio_client_core::Result;
use radio_contracts::{MediaItemDto, MediaPageDto, MediaQueryDto};

use super::{
    BULK_PAGE_SIZE, MediaBrowserViewModel, MediaNodeViewModel, MediaRowViewModel, MediaSelection, PAGE_SIZE, RowPlace, SILENT_MERGE_LIMIT,
    is_server_sort_key, matches_local, sort_rows, total_words,
};
use crate::{numbers::french_integer, view_models::list_sync::sync_in_place};

type Row = Rc<MediaRowViewModel>;

fn find(rows: &[Row], id: i64) -> Option<Row> {
    rows.iter().find(|row| row.id() == id).cloned()
}

impl MediaBrowserViewModel {
    /// Requete serveur : noeud de l'arbre, pastille de type, filtre rapide serveur, tri si le serveur le connait.
    pub fn build_query(&self, skip: i32, take: i32) -> MediaQueryDto {
        let node = self.selected_node.get();
        let node = node.as_ref().map(|node| node.dto());
        let mut filter = node.and_then(|node| node.filter.clone());
        let mut category_id = node.and_then(|node| node.category_id);
        match self.active_quick_filter.get() {
            Some(quick @ ("recent" | "missing" | "trash")) => filter = Some(quick.to_owned()),
            Some("new") => category_id = self.new_category_id.get().or(category_id),
            _ => {}
        }
        // Le type d'un noeud de type filtre la liste. Sur une categorie, c'est seulement sa nature par defaut : un dossier montre tout ce qu'il compte, et
        // seule la pastille choisie le filtre.
        let node_kind = node.filter(|node| node.category_id.is_none()).and_then(|node| node.kind);
        let sort_key = self.sort_key.get();
        let is_server_sort = is_server_sort_key(&sort_key);
        MediaQueryDto {
            text: Some(self.search_text.with(|text| text.trim().to_owned())).filter(|text| !text.is_empty()),
            kind: node_kind.or(self.kind_filter.get()),
            category_id,
            folder_id: node.and_then(|node| node.folder_id),
            filter,
            order_by: Some(if is_server_sort { sort_key } else { "artist".to_owned() }),
            descending: is_server_sort && self.sort_descending.get(),
            skip,
            take,
            // Une categorie montre aussi les titres qui y sont en secondaire ; un serveur plus ancien ne le demande pas.
            include_secondary: self.store.has_secondary_categories() && category_id.is_some(),
        }
    }

    async fn page(&self, query: MediaQueryDto) -> Result<MediaPageDto> {
        self.ask(|store| async move { store.page(&query).await }).await
    }

    fn next_query_version(&self) -> u64 {
        let version = self.query_version.get() + 1;
        self.query_version.set(version);
        version
    }

    /// Une recherche plus recente est partie entre-temps.
    fn is_outdated(&self, version: u64) -> bool {
        self.query_version.get() != version
    }

    pub(super) fn start_search(&self) {
        self.run_detached(|browser| async move { browser.search().await });
    }

    /// Premiere page tout de suite, puis complement par grandes pages tant que le total reste sous la limite.
    pub async fn search(&self) {
        let version = self.next_query_version();
        self.search_remaining.set(None);
        let query = self.build_query(0, PAGE_SIZE);
        self.run(self.search_now(version, query)).await;
    }

    async fn search_now(&self, version: u64, query: MediaQueryDto) -> Result<()> {
        let page = self.page(query).await?;
        if self.is_outdated(version) {
            return Ok(());
        }
        self.all.replace_all(self.rows_of(page.items));
        self.total.set(page.total);
        self.project();
        while !self.is_complete() && self.total.get() <= self.auto_load_limit.get() {
            let more = self.page(self.build_query(self.all.len() as i32, BULK_PAGE_SIZE)).await?;
            if self.is_outdated(version) {
                return Ok(());
            }
            if more.items.is_empty() {
                // Le serveur a moins de lignes qu'annonce : on s'arrete proprement.
                break;
            }
            self.append(more);
        }
        self.project_if_local();
        Ok(())
    }

    pub(super) async fn load_more(&self) {
        let query = self.build_query(self.all.len() as i32, BULK_PAGE_SIZE);
        let version = self.query_version.get();
        self.run(async {
            let page = self.page(query).await?;
            if !self.is_outdated(version) {
                self.append(page);
                self.project_if_local();
            }
            Ok(())
        })
        .await;
    }

    /// Une lecture : occupe pendant ce temps, l'echec s'ecrit.
    pub(super) async fn run(&self, reading: impl Future<Output = Result<()>>) {
        self.is_busy.set(true);
        match reading.await {
            Ok(()) => {
                self.load_failed.set(false);
                if self.has_error.get() {
                    self.set_status("", false);
                }
            }
            Err(error) => {
                self.set_status(format!("Médiathèque : {error}"), true);
                self.load_failed.set(true);
            }
        }
        self.is_busy.set(false);
    }

    fn rows_of(&self, items: Vec<MediaItemDto>) -> Vec<Row> {
        items.into_iter().map(|item| self.to_row(item)).collect()
    }

    pub(super) fn to_row(&self, dto: MediaItemDto) -> Row {
        let category = dto.category_id.and_then(|id| self.category(id));
        let secondary = dto.secondary_category_ids.as_deref().unwrap_or_default();
        // La ligne est-elle dans la categorie affichee par une categorie secondaire seulement ?
        let is_secondary_here = !secondary.is_empty()
            && self.target_category_id().is_some_and(|shown| {
                !self.is_in_category(dto.category_id, shown) && secondary.iter().any(|id| self.is_in_category(Some(*id), shown))
            });
        let name_of = |id: &i32| self.category(*id).map_or_else(|| format!("n° {id}"), |category| category.name);
        let place = RowPlace {
            secondary_names: secondary.iter().map(name_of).collect(),
            is_secondary_here,
            is_disabled: self.is_disabled_view(),
            category_color: category.as_ref().and_then(|category| category.color.clone()),
            category_name: category.map(|category| category.name).unwrap_or_default(),
        };
        MediaRowViewModel::new(dto, place, (self.utc_now)())
    }

    /// La categorie est-elle `root` ou l'une de ses sous-categories ? (un dossier montre aussi ses sous-dossiers)
    pub(super) fn is_in_category(&self, category_id: Option<i32>, root: i32) -> bool {
        self.categories.with(|categories| {
            let parent = |id: &i32| categories.get(id).and_then(|category| category.parent_id);
            std::iter::successors(category_id, parent).take(32).any(|id| id == root)
        })
    }

    /// Ajoute des lignes deja triees par le serveur, sans reinitialiser la liste (la selection reste).
    fn append(&self, page: MediaPageDto) {
        let rows = self.rows_of(page.items);
        self.total.set(page.total);
        self.all.extend(rows.iter().cloned());
        self.items.extend(rows.into_iter().filter(|row| self.passes_local_filter(row)));
        self.update_local_counts();
    }

    fn project_if_local(&self) {
        if !is_server_sort_key(&self.sort_key.get()) || self.has_local_filter() {
            self.project();
        } else {
            self.update_local_counts();
        }
    }

    pub(super) fn passes_local_filter(&self, row: &MediaRowViewModel) -> bool {
        self.active_quick_filter.get().is_none_or(|key| matches_local(key, row))
    }

    /// Les lignes a afficher : filtre local, puis tri local.
    fn projected(&self) -> Vec<Row> {
        let mut rows = self.all.to_vec();
        rows.retain(|row| self.passes_local_filter(row));
        sort_rows(&mut rows, &self.sort_key.get(), self.sort_descending.get());
        rows
    }

    /// Une seule notification pour la liste, selection conservee par identifiant.
    pub(super) fn project(&self) {
        let rows = self.projected();
        let keep = self.selected_item.get().map(|row| row.id());
        self.items.replace_all(rows.iter().cloned());
        // La liste repart de zero : la ligne courante est retrouvee, une selection multiple retombe sur elle (comme la vue).
        let current = keep.and_then(|id| find(&rows, id));
        self.selected_item.set(current.clone());
        self.selected_rows.replace_all(current);
        self.update_local_counts();
    }

    /// Comme [`project`](Self::project), mais par insertions et retraits : la selection et le defilement de la liste survivent.
    pub(super) fn project_in_place(&self) {
        let rows = self.projected();
        let keep = self.selected_item.get().map(|row| row.id());
        let keep_rows: HashSet<i64> = self.selected_rows.with(|rows| rows.iter().map(|row| row.id()).collect());
        let kept = self.items.with(|items| {
            let shown: HashSet<*const MediaRowViewModel> = items.iter().map(Rc::as_ptr).collect();
            rows.iter().filter(|row| shown.contains(&Rc::as_ptr(row))).count()
        });
        let is_bulk = (rows.len() - kept) + (self.items.len() - kept) > SILENT_MERGE_LIMIT;
        if is_bulk {
            self.items.replace_all(rows.iter().cloned());
        } else {
            sync_in_place(&self.items, &rows);
        }
        let current = keep.and_then(|id| find(&rows, id));
        self.selected_item.set(current.clone());
        let selection: Vec<Row> = rows.into_iter().filter(|row| keep_rows.contains(&row.id())).collect();
        if selection.len() > 1 {
            self.selected_rows.replace_all(selection);
        } else {
            self.selected_rows.replace_all(current.clone());
        }
        self.update_local_counts();
        if let Some(current) = current.filter(|_| is_bulk) {
            self.reveal_requested.raise(&current);
        }
    }

    fn update_local_counts(&self) {
        self.is_summarized.set(true);
        for filter in self.quick_filters.iter().filter(|filter| filter.is_local) {
            let count = self
                .all
                .with(|rows| rows.iter().filter(|row| matches_local(filter.key, row)).count());
            filter.count.set(self.is_complete().then_some(count as i32));
        }
    }

    /// Tri par colonne : un second clic sur la meme colonne inverse l'ordre. Local quand tout est charge, sinon la requete repart si le serveur connait la cle.
    pub(super) async fn sort(&self, key: &str) {
        let key = key.to_lowercase();
        if self.sort_key.set(key.clone()) {
            self.sort_descending.set(false);
        } else {
            self.sort_descending.set(!self.sort_descending.get());
        }
        self.preferences_changed.raise(&());
        if self.is_complete() || !is_server_sort_key(&key) {
            self.project();
        } else {
            self.search().await;
        }
    }

    // ------------------------------------------------------------------ ce qui s'ecrit sur la liste

    /// Toutes les lignes de la requete sont chargees : le tri est local et le compteur exact.
    pub fn is_complete(&self) -> bool {
        self.all.len() as i64 >= i64::from(self.total.get())
    }

    pub fn has_more(&self) -> bool {
        !self.is_complete()
    }

    pub fn has_local_filter(&self) -> bool {
        let key = self.active_quick_filter.get();
        self.quick_filters.iter().any(|filter| filter.is_local && Some(filter.key) == key)
    }

    pub fn count_text(&self) -> String {
        let count = |count: usize| french_integer(count as i64);
        let (total, all, shown) = (self.total.get(), self.all.len(), self.items.len());
        let total_text = french_integer(total.into());
        if total == 0 {
            "aucun élément".to_owned()
        } else if !self.is_complete() {
            format!("{} chargés sur {total_text}", count(all))
        } else if shown != all {
            format!("{} sur {total_text} éléments", count(shown))
        } else {
            format!("{total_text} élément{}", if total > 1 { "s" } else { "" })
        }
    }

    pub fn total_duration_text(&self) -> String {
        if !self.is_summarized.get() {
            return String::new();
        }
        let total = self.items.with(|rows| rows.iter().map(|row| row.duration.ticks()).sum());
        total_words(TimeSpan::from_ticks(total))
    }

    /// Compteur, duree cumulee et tri ; « chargement… n / total » pendant le complement.
    pub fn summary_text(&self) -> String {
        if !self.is_summarized.get() {
            return String::new();
        }
        let total = self.total.get();
        if self.is_busy.get() && !self.is_complete() && total <= self.auto_load_limit.get() {
            format!(
                "chargement… {} / {}",
                french_integer(self.all.len() as i64),
                french_integer(total.into())
            )
        } else if total == 0 {
            "aucun élément".to_owned()
        } else {
            format!(
                "{} · {} · tri : {}",
                self.count_text(),
                self.total_duration_text(),
                self.sort_label()
            )
        }
    }

    pub fn sort_label(&self) -> String {
        let arrow = if self.sort_descending.get() { "↓" } else { "↑" };
        self.sort_key.with(|key| format!("{} {arrow}", sort_key_label(key)))
    }

    // ------------------------------------------------------------------ recherche au clavier

    /// Vide la recherche et relance tout de suite (sans attendre la temporisation).
    pub(super) fn clear_search(&self) {
        if !self.search_text.with(String::is_empty) {
            self.silently(|| self.search_text.set(""));
            self.start_search();
        }
    }

    /// Échap : d'abord la recherche, puis le filtre de l'arbre. Faux : rien a effacer.
    pub fn handle_escape(&self) -> bool {
        if self.search_text.with(|text| !text.is_empty()) {
            self.clear_search();
            true
        } else {
            self.tree_filter.set("")
        }
    }

    // ------------------------------------------------------------------ selection

    pub fn has_selection(&self) -> bool {
        self.selected_item.with(Option::is_some)
    }

    pub fn show_detail(&self) -> bool {
        self.is_detail_visible.get() && self.has_selection()
    }

    pub(super) fn on_selected_item(&self, row: Option<&Row>) {
        if self.selected_rows.len() <= 1 {
            self.selected_rows.replace_all(row.cloned());
        }
    }

    /// Selection multiple transmise par la vue ; l'ordre de la liste est retabli (l'insertion respecte l'ordre affiche).
    pub fn set_selected_rows(&self, rows: &[Row]) {
        let wanted: HashSet<*const MediaRowViewModel> = rows.iter().map(Rc::as_ptr).collect();
        if wanted.len() <= 1 {
            self.selected_rows.replace_all(rows.first().cloned());
        } else {
            let ordered = self.items.with(|items| {
                let chosen = items.iter().filter(|row| wanted.contains(&Rc::as_ptr(row)));
                chosen.cloned().collect::<Vec<_>>()
            });
            self.selected_rows.replace_all(ordered);
        }
    }

    pub fn selected_rows(&self) -> Vec<Row> {
        self.selected_rows.to_vec()
    }

    pub fn selection_count(&self) -> i32 {
        self.selected_rows.len() as i32
    }

    pub fn has_multi_selection(&self) -> bool {
        self.selected_rows.len() > 1
    }

    pub fn selection_text(&self) -> String {
        self.selected_rows.with(|rows| {
            if rows.len() < 2 {
                return String::new();
            }
            let total = rows.iter().map(|row| row.duration.ticks()).sum();
            format!("{} sélectionnés · {}", rows.len(), total_words(TimeSpan::from_ticks(total)))
        })
    }

    /// Lignes visees par une action : la selection multiple, sinon la ligne courante.
    pub fn target_rows(&self) -> Vec<Row> {
        if self.has_multi_selection() {
            self.selected_rows()
        } else {
            self.selected_item.get().into_iter().collect()
        }
    }

    pub(super) fn has_target_rows(&self) -> bool {
        self.has_multi_selection() || self.has_selection()
    }

    /// Selection a garder quand l'ecran est quitte : la vue sortante vide ses selections en se detachant.
    pub fn keep_selection(&self) -> MediaSelection {
        MediaSelection {
            node: self.selected_node.get(),
            item: self.selected_item.get(),
            rows: self.selected_rows(),
        }
    }

    /// Remet une selection gardee, sans relancer de recherche : seulement ce que la vue a vide et qui existe encore.
    pub fn restore_selection(&self, kept: &MediaSelection) {
        let node = kept.node.as_ref().filter(|node| self.nodes.index_of(node).is_some());
        if let Some(node) = node.filter(|_| self.selected_node.with(Option::is_none)) {
            self.silently(|| self.selected_node.set(node.clone()));
        }
        let item = kept.item.as_ref().filter(|item| self.items.index_of(item).is_some());
        if let Some(item) = item.filter(|_| !self.has_selection()) {
            self.selected_item.set(item.clone());
            let rows: Vec<Row> = kept.rows.iter().filter(|row| self.items.index_of(row).is_some()).cloned().collect();
            self.set_selected_rows(&rows);
        }
    }

    // ------------------------------------------------------------------ relecture silencieuse

    /// Resultats de la requete courante relus (autant de lignes qu'avant), lignes inchangees gardees, puis projection sur place.
    pub(super) async fn refresh_results_silently(&self) {
        let version = self.next_query_version();
        let wanted = self.all.len();
        let Ok(page) = self.page(self.build_query(0, PAGE_SIZE)).await else {
            return;
        };
        if self.is_outdated(version) {
            return;
        }
        let (mut items, mut total) = (page.items, page.total);
        while (items.len() as i64) < i64::from(total) && (total <= self.auto_load_limit.get() || items.len() < wanted) {
            let Ok(more) = self.page(self.build_query(items.len() as i32, BULK_PAGE_SIZE)).await else {
                return;
            };
            if self.is_outdated(version) {
                return;
            }
            if more.items.is_empty() {
                break;
            }
            total = more.total;
            items.extend(more.items);
        }
        let old: HashMap<i64, Row> = self.all.with(|rows| rows.iter().rev().map(|row| (row.id(), row.clone())).collect());
        let rows: Vec<Row> = items
            .into_iter()
            .map(|item| match old.get(&item.id) {
                Some(row) if self.says_the_same(row, &item) => row.clone(),
                _ => self.to_row(item),
            })
            .collect();
        self.all.replace_all(rows);
        self.total.set(total);
        self.project_in_place();
    }

    /// La ligne affichee dit-elle encore la meme chose ? (fiche, categorie et sa couleur, vue hors diffusion)
    fn says_the_same(&self, row: &MediaRowViewModel, item: &MediaItemDto) -> bool {
        // Sans categorie secondaire, un serveur envoie une liste vide, un autre rien.
        let secondary = |item: &MediaItemDto| item.secondary_category_ids.clone().filter(|ids| !ids.is_empty());
        let plain = |item: &MediaItemDto| MediaItemDto {
            secondary_category_ids: secondary(item),
            ..item.clone()
        };
        let category = item.category_id.and_then(|id| self.category(id));
        let (name, color) = category.map(|category| (category.name, category.color)).unwrap_or_default();
        row.is_disabled() == self.is_disabled_view()
            && row.category_name() == name
            && row.category_color() == color
            && plain(row.dto()) == plain(item)
    }

    /// Retire des lignes de la liste (suppression, remise en diffusion) et garde une ligne courante voisine pour enchainer au clavier.
    pub(super) fn remove_rows(&self, ids: &[i64]) {
        if ids.is_empty() {
            return;
        }
        let ids: HashSet<i64> = ids.iter().copied().collect();
        let first = self.items.with(|items| items.iter().position(|row| ids.contains(&row.id())));
        let rest: Vec<Row> = self
            .all
            .with(|rows| rows.iter().filter(|row| !ids.contains(&row.id())).cloned().collect());
        self.all.replace_all(rest);
        self.items.retain(|row| !ids.contains(&row.id()));
        self.total.set((self.total.get() - ids.len() as i32).max(0));
        let last = self.items.len().saturating_sub(1);
        let current = self.items.get(first.unwrap_or(0).min(last));
        self.selected_item.set(current.clone());
        self.selected_rows.replace_all(current);
        self.update_local_counts();
    }

    /// Noeud « Tout », a defaut le premier.
    pub(super) fn first_node(&self) -> Option<Rc<MediaNodeViewModel>> {
        self.nodes
            .with(|nodes| nodes.iter().find(|node| node.key() == "all").or_else(|| nodes.first()).cloned())
    }
}

fn sort_key_label(key: &str) -> &'static str {
    match key {
        "title" => "titre",
        "year" => "année",
        "added" => "ajout",
        "lastplayed" => "dernier passage",
        "duration" => "durée",
        "album" => "album",
        "kind" => "type",
        "intro" => "intro",
        "category" => "catégorie",
        "playcount" => "passages",
        _ => "artiste",
    }
}
