//! Arbre : lecture, dossiers depliables, categories vides, filtre.

use std::{collections::HashMap, collections::HashSet, rc::Rc};

use radio_contracts::{CategoryDto, DateTime, MediaTreeDto, MediaTreeNodeDto};
use tokio::sync::oneshot;

use super::{CATEGORIES_ROOT_KEY, DROP_HOVER_DELAY, MediaBrowserViewModel, MediaNodeViewModel, TREE_FILTER_MINIMUM, flatten};
use crate::{
    services::category_order,
    view_models::{
        CategoryItem,
        list_sync::{sync_in_place, sync_ordered},
    },
};

type Node = Rc<MediaNodeViewModel>;

/// Des noeuds, reperes par leur adresse.
#[derive(Default)]
struct NodeSet(HashSet<*const MediaNodeViewModel>);

impl NodeSet {
    fn insert(&mut self, node: &Node) {
        self.0.insert(Rc::as_ptr(node));
    }

    fn insert_with_ancestors(&mut self, node: &Node) {
        self.insert(node);
        node.ancestors().for_each(|node| self.insert(&node));
    }

    fn has(&self, node: &Node) -> bool {
        self.0.contains(&Rc::as_ptr(node))
    }
}

impl MediaBrowserViewModel {
    // ------------------------------------------------------------------ chargement

    /// Categories, arbre, puis la premiere page.
    pub async fn initialize(&self) {
        self.run(async {
            let tree = self.ask(|store| async move { store.tree().await }).await?;
            let categories = self.ask(|store| async move { store.categories().await }).await;
            self.apply_categories(categories.unwrap_or_default());
            self.replace_nodes(&tree.nodes);
            if self.selected_node.with(Option::is_none) {
                self.selected_node.set(self.first_node());
            }
            self.update_quick_filter_counts(&tree.nodes);
            Ok(())
        })
        .await;
        if self.items.is_empty() {
            self.search().await;
        }
    }

    /// Categories de la station : couleurs et noms des lignes, categorie Nouveautés, liste de la bande AJOUTS (choix en attente garde).
    fn apply_categories(&self, categories: Vec<CategoryDto>) {
        self.new_category_id.set(find_new_category(&categories));
        // Ordre de l'arbre. Sans ce qui empeche de les supprimer : une relecture qui ne change rien d'autre ne touche pas la bande.
        let mut ordered = category_order::pre_order(&categories);
        ordered.iter_mut().for_each(|category| category.delete_blockers = None);
        let by_id: HashMap<i32, CategoryDto> = categories.into_iter().map(|category| (category.id, category)).collect();
        self.categories.set(Rc::new(by_id));
        let ordered = CategoryItem::list(&ordered);
        let imports = &self.imports;
        if imports.categories.with(|current| *current == *ordered) {
            return;
        }
        let pending = imports.pending_category.get().map(|category| category.id);
        let again = ordered.iter().find(|category| Some(category.id) == pending).cloned();
        imports.categories.replace_all(ordered);
        imports.pending_category.set(again);
    }

    /// La mediatheque a change ailleurs : categories, arbre et resultats de la requete en cours sont relus sans rien changer a ce que l'operateur a choisi, ni au
    /// defilement : ce qui n'a pas change garde son instance. Aucun etat de chargement. Des appels rapproches se regroupent : un appel pendant une relecture attend
    /// celle-ci, qui repasse une fois de plus, et se termine sur des donnees lues apres l'appel (un geste de ce poste s'y voit).
    pub async fn reload_silently(&self) {
        let (done, wait) = oneshot::channel();
        self.reload_waiters.borrow_mut().push(done);
        if self.reloading.replace(true) {
            self.reload_again.set(true);
        } else {
            self.run_detached(|browser| async move {
                browser.reload_until_settled().await;
                browser.reloading.set(false);
                for waiter in browser.reload_waiters.take() {
                    // Plus personne n'attend : rien a dire.
                    let _ = waiter.send(());
                }
            });
        }
        let _ = wait.await;
    }

    async fn reload_until_settled(&self) {
        loop {
            self.reload_again.set(false);
            let read = self
                .ask(|store| async move {
                    let tree = store.tree().await?;
                    Ok((tree, store.categories().await?))
                })
                .await;
            // Serveur injoignable : la prochaine synchronisation relira.
            let Ok((tree, categories)) = read else { return };
            self.apply_categories(categories);
            self.merge_nodes(&tree.nodes);
            self.update_quick_filter_counts(&tree.nodes);
            self.refresh_results_silently().await;
            if !self.reload_again.get() {
                return;
            }
        }
    }

    /// Arbre relu : noeuds inchanges gardes, noeuds apparus inseres, disparus retires ; noeud courant garde par cle.
    fn merge_nodes(&self, nodes: &[MediaTreeNodeDto]) {
        let old = self
            .nodes
            .with(|nodes| nodes.iter().map(|node| (node.key().to_owned(), node.clone())).collect());
        let keep = self.selected_node.get();
        let flat = flatten(nodes, &old);
        flat.iter().for_each(|node| self.restore_expansion(node));
        self.silently(|| {
            sync_in_place(&self.nodes, &flat);
            let selected = keep.and_then(|keep| flat.iter().find(|node| node.key() == keep.key()).cloned());
            if let Some(selected) = &selected {
                self.expand_ancestors(selected);
            }
            self.sync_visible_nodes_for(selected.as_ref());
            self.selected_node.set(selected.or_else(|| self.first_node()));
        });
    }

    /// Remplace l'arbre en gardant le noeud courant (retrouve par cle) et les dossiers deplies, sans relancer de recherche.
    fn replace_nodes(&self, nodes: &[MediaTreeNodeDto]) {
        let keep = self.selected_node.get();
        let flat = flatten(nodes, &HashMap::new());
        flat.iter().for_each(|node| self.restore_expansion(node));
        self.silently(|| {
            self.nodes.replace_all(flat.iter().cloned());
            let selected = keep.and_then(|keep| flat.iter().find(|node| node.key() == keep.key()).cloned());
            if let Some(selected) = &selected {
                self.expand_ancestors(selected);
            }
            self.sync_visible_nodes_for(selected.as_ref());
            self.selected_node.set(selected);
        });
    }

    /// Relit l'arbre apres un ajout ou une suppression : compteurs mis a jour sur place, arbre rebati si des noeuds sont apparus ou disparus. Faux si l'arbre n'a
    /// pas pu etre relu (serveur injoignable).
    pub async fn refresh_tree(&self) -> bool {
        let tree: MediaTreeDto = match self.ask(|store| async move { store.tree().await }).await {
            Ok(tree) => tree,
            Err(_) => return false,
        };
        // Ce qui empeche de supprimer une categorie a pu changer avec ce geste : la liste se relit avec l'arbre.
        if self.can_manage_categories()
            && let Ok(categories) = self.ask(|store| async move { store.categories().await }).await
        {
            self.apply_categories(categories);
        }
        let by_key: HashMap<String, Node> = self
            .nodes
            .with(|nodes| nodes.iter().map(|node| (node.key().to_owned(), node.clone())).collect());
        // Memes noeuds au meme endroit : compteurs sur place ; un noeud qui change de parent ou de nom rebatit l'arbre.
        let same = |dto: &MediaTreeNodeDto| {
            let was = by_key.get(&dto.key).map(|node| node.dto());
            was.is_some_and(|was| was.parent_key == dto.parent_key && was.label == dto.label)
        };
        if tree.nodes.len() == by_key.len() && tree.nodes.iter().all(same) {
            for dto in &tree.nodes {
                if let Some(node) = by_key.get(&dto.key) {
                    node.set_counts(dto);
                }
            }
            // Une categorie peut devenir vide (masquee) ou ne plus l'etre.
            self.sync_visible_nodes();
        } else {
            self.replace_nodes(&tree.nodes);
        }
        self.update_quick_filter_counts(&tree.nodes);
        true
    }

    fn update_quick_filter_counts(&self, nodes: &[MediaTreeNodeDto]) {
        let of_filter = |name: &str| {
            let node = nodes.iter().find(|node| node.filter.as_deref() == Some(name));
            node.map(|node| node.count)
        };
        for filter in &self.quick_filters {
            match filter.key {
                "new" => {
                    let id = self.new_category_id.get();
                    filter.is_available.set(id.is_some());
                    let node = id.and_then(|id| nodes.iter().find(|node| node.category_id == Some(id)));
                    filter.count.set(node.map(|node| node.count));
                }
                "recent" | "missing" => {
                    filter.count.set(of_filter(filter.key));
                }
                // Le serveur peut nommer ce noeud « trash » ou, plus ancien, « disabled ».
                "trash" => {
                    filter.count.set(of_filter("trash").or_else(|| of_filter("disabled")));
                    self.bump_disabled_count(0);
                }
                _ => {}
            }
        }
    }

    /// Compteur du filtre « Hors diffusion », tenu a jour avant que l'arbre ne soit relu ; la pastille disparait a zero, sauf si elle est choisie.
    pub(super) fn bump_disabled_count(&self, delta: i32) {
        if let Some(filter) = self.quick_filter("trash") {
            let count = filter.count.get().map(|count| (count + delta).max(0));
            filter.count.set(count);
            filter
                .is_available
                .set(count.is_some_and(|count| count > 0) || filter.is_selected.get());
        }
    }

    // ------------------------------------------------------------------ dossiers depliables

    pub(super) fn restore_expansion(&self, node: &MediaNodeViewModel) {
        node.is_expanded.set(self.expanded.borrow().contains(node.key()));
    }

    /// Deplie ou replie une categorie qui a des sous-categories. Replier le dossier du noeud courant ramene la selection sur le dossier replie : la liste montre alors
    /// tout le dossier.
    pub fn set_expanded(&self, node: &Node, expanded: bool) {
        if !node.is_category() || !node.has_children() || node.is_expanded.get() == expanded {
            return;
        }
        if !expanded && self.selected_node.get().is_some_and(|current| current.is_descendant_of(node)) {
            self.selected_node.set(node.clone());
        }
        node.is_expanded.set(expanded);
        if expanded {
            self.expanded.borrow_mut().insert(node.key().to_owned());
        } else {
            self.expanded.borrow_mut().shift_remove(node.key());
        }
        self.sync_visible_nodes();
        self.remember_preferences();
    }

    /// → dans l'arbre : deplie le dossier courant, ou passe a son premier enfant s'il l'est deja. Faux : rien a faire ici (la vue passe aux resultats).
    pub fn tree_right(&self) -> bool {
        let Some(node) = self.selected_node.get().filter(|node| node.is_expandable.get()) else {
            return false;
        };
        if !node.is_expanded.get() {
            self.set_expanded(&node, true);
            return true;
        }
        let first = node.children().into_iter().find(|child| self.is_visible(child));
        first.is_some_and(|first| {
            self.selected_node.set(Some(first));
            true
        })
    }

    /// ← dans l'arbre : replie le dossier courant, sinon remonte a la categorie parente. Faux : rien a faire.
    pub fn tree_left(&self) -> bool {
        let Some(node) = self.selected_node.get() else { return false };
        if node.is_expandable.get() && node.is_expanded.get() {
            self.set_expanded(&node, false);
            return true;
        }
        let parent = node
            .parent()
            .filter(|parent| node.is_category() && parent.is_category() && self.is_visible(parent));
        parent.is_some_and(|parent| {
            self.selected_node.set(Some(parent));
            true
        })
    }

    fn is_visible(&self, node: &Node) -> bool {
        self.visible_nodes.index_of(node).is_some()
    }

    /// Deplie les dossiers qui cachent un noeud ; vrai si l'arbre a change.
    pub(super) fn expand_ancestors(&self, node: &MediaNodeViewModel) -> bool {
        let mut changed = false;
        for parent in node.ancestors().filter(|parent| parent.is_category()) {
            if parent.is_expanded.set(true) {
                self.expanded.borrow_mut().insert(parent.key().to_owned());
                changed = true;
            }
        }
        changed
    }

    pub(super) fn on_selected_node(&self, node: Option<&Node>) {
        let Some(node) = node else { return };
        // Choisi par programme sous un dossier replie (ou vide masque) : ses dossiers se deplient pour qu'il se voie dans l'arbre.
        if !self.syncing_tree.get() && !self.is_visible(node) && self.nodes.index_of(node).is_some() && is_tree_node(node) {
            let expanded = self.expand_ancestors(node);
            self.sync_visible_nodes_for(Some(node));
            self.node_reveal_requested.raise(node);
            if expanded {
                self.remember_preferences();
            }
        }
        if !self.silent.get() {
            self.start_search();
        }
    }

    pub(super) fn sync_visible_nodes(&self) {
        self.sync_visible_nodes_for(self.selected_node.get().as_ref());
    }

    /// Recalcule l'arbre affiche (dossiers deplies, categories vides, chevrons) par insertions et retraits : la liste garde sa selection et son defilement.
    /// `keep_visible` (le noeud courant) et ses parents restent affiches meme vides, pour qu'un dossier vide choisi ne disparaisse pas sous le curseur.
    fn sync_visible_nodes_for(&self, keep_visible: Option<&Node>) {
        let nodes = self.nodes.to_vec();
        let mut forced = NodeSet::default();
        if let Some(node) = keep_visible {
            forced.insert_with_ancestors(node);
        }
        // Vide : rien de diffusable dans le noeud ni dans ses descendants. Les enfants suivent leur parent, on remonte donc a l'envers.
        let mut empty = NodeSet::default();
        for node in nodes.iter().rev() {
            if node.count.get() == 0 && !node.has_child(|child| !empty.has(child)) {
                empty.insert(node);
            }
        }
        // Filtre : ce qui correspond, vide ou pas, avec ses parents pour le situer.
        let filter = self.tree_filter.with(|filter| filter.trim().to_owned());
        let filtering = !filter.is_empty();
        let (mut matched, mut with_match) = (NodeSet::default(), NodeSet::default());
        if filtering {
            for node in &nodes {
                if node.is_move_target() && is_tree_node(node) && category_order::matches_filter(node.search_key(), &filter) {
                    matched.insert(node);
                    with_match.insert_with_ancestors(node);
                }
            }
        }
        let shows_empty = self.show_empty_categories.get() || self.rows_drag_active.get();
        let is_shown = |node: &Node| {
            is_tree_node(node)
                && (forced.has(node)
                    || if filtering {
                        with_match.has(node)
                    } else {
                        !node.is_category() || shows_empty || !empty.has(node)
                    })
        };
        let mut target = Vec::with_capacity(nodes.len());
        let mut hidden = NodeSet::default();
        for node in &nodes {
            if node.is_category() {
                node.is_expandable.set(!filtering && node.has_child(is_shown));
            }
            let parent_open = node
                .parent()
                .is_none_or(|parent| !hidden.has(&parent) && (filtering || !parent.is_category() || parent.is_expanded.get()));
            if parent_open && is_shown(node) {
                target.push(node.clone());
            } else {
                hidden.insert(node);
            }
            node.is_dimmed.set(if filtering { !matched.has(node) } else { empty.has(node) });
        }
        self.first_tree_match.replace(target.iter().find(|node| matched.has(node)).cloned());
        self.tree_filter_summary.set(match matched.0.len() {
            _ if !filtering => String::new(),
            0 => format!("Aucun dossier pour « {filter} »"),
            1 => "1 dossier".to_owned(),
            count => format!("{count} dossiers"),
        });
        let targets = nodes.iter().filter(|node| node.is_move_target()).count();
        self.show_tree_filter.set(filtering || targets >= TREE_FILTER_MINIMUM);

        let was_syncing = self.syncing_tree.replace(true);
        sync_ordered(&self.visible_nodes, &target);
        self.syncing_tree.set(was_syncing);
    }

    // ------------------------------------------------------------------ filtre de l'arbre

    pub fn is_tree_filtered(&self) -> bool {
        self.tree_filter.with(|filter| !filter.trim().is_empty())
    }

    pub(super) fn on_tree_filter(&self) {
        // Retour a l'arbre : le dossier choisi pendant le filtre reste visible, ses parents se deplient pour lui.
        let selected = self.selected_node.get().filter(|_| !self.is_tree_filtered());
        let opened = selected.is_some_and(|selected| self.expand_ancestors(&selected));
        self.sync_visible_nodes();
        if opened {
            self.remember_preferences();
        }
    }

    /// Entrée dans le filtre : le premier dossier trouve devient le dossier courant. Faux s'il n'y en a pas.
    pub fn select_first_tree_match(&self) -> bool {
        let first = self.first_tree_match.borrow().clone();
        first.is_some_and(|first| {
            self.selected_node.set(Some(first));
            true
        })
    }

    // ------------------------------------------------------------------ cibles pendant un glisser

    /// Un glisser de lignes commence ou finit : les categories vides sont des cibles comme les autres, elles se montrent le temps du geste.
    pub fn set_rows_drag_active(&self, active: bool) {
        if self.rows_drag_active.replace(active) != active {
            self.hover.replace(None);
            self.sync_visible_nodes();
        }
    }

    /// Survol d'un noeud pendant un glisser : un dossier replie se deplie apres un instant, sinon ses sous-categories resteraient hors d'atteinte.
    pub fn drop_hover(&self, node: Option<&Node>, now: DateTime) {
        let hovered = self.hover.borrow().clone();
        match (hovered, node) {
            (Some((was, since)), Some(node)) if was == *node => {
                let is_folded = node.is_expandable.get() && !node.is_expanded.get();
                if is_folded && now.ticks() - since.ticks() >= DROP_HOVER_DELAY.ticks() {
                    self.set_expanded(node, true);
                }
            }
            _ => {
                self.hover.replace(node.map(|node| (node.clone(), now)));
            }
        }
    }
}

/// Le noeud fait-il partie de l'arbre affiche, hors repli et hors categories vides ? (enveloppe « Catégories », doublons, groupes vides : non)
fn is_tree_node(node: &Node) -> bool {
    let is_envelope = node.level() == 0 && node.key() == CATEGORIES_ROOT_KEY;
    // Un groupe dont tous les enfants font doublon disparait avec eux.
    let is_hollow = node.is_group() && node.key() != "all" && node.has_children() && !node.has_child(|child| !child.is_duplicate());
    !is_envelope && !node.is_duplicate() && !is_hollow
}

/// Categorie « Nouveautés » de la station (code ou nom commencant par NOUVEAUT, sans accents) ; la plus haute dans l'arbre.
pub fn find_new_category(categories: &[CategoryDto]) -> Option<i32> {
    let is_new = |text: &str| category_order::fold(text).starts_with("NOUVEAUT");
    let mut matching = categories
        .iter()
        .filter(|category| is_new(&category.code) || is_new(&category.name));
    let first = matching.next()?;
    let at_root = std::iter::once(first).chain(matching).find(|category| category.parent_id.is_none());
    Some(at_root.unwrap_or(first).id)
}
