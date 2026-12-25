//! Navigateur de mediatheque : arbre et filtres rapides a gauche, resultats a droite, recherche au clavier temporisee, chargement complet automatique jusqu'a
//! une limite (compteur et duree exacts, tri local sur toutes les colonnes), selection multiple, pre-ecoute avec indicateur sur la ligne, insertion vers la cible
//! courante, rangement, suppression, ajout de fichiers.

mod actions;
mod categories;
mod folders;
mod moves;
mod nodes;
mod results;
mod rows;
mod secondary;
mod tree;

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    fmt,
    rc::{Rc, Weak},
    sync::Arc,
};

use chrono::NaiveDateTime;
use indexmap::IndexSet;
use radio_audio::TimeSpan;
use radio_client_core::{Error, Result, media_store::MediaStore};
use radio_contracts::{CategoryDto, DateTime, ItemKind, MediaMoveUndoDto};
use radio_ui::{
    bindable,
    model::{Command, Observable, ObservableList, Trigger},
};
use tokio::sync::oneshot;

pub use categories::{CATEGORY_DELETE_TOO_OLD_HINT, server_reason};
pub use folders::{FOLDER_MOVE_TOO_OLD, FOLDERS_ROOT_KEY, folder_destination, parent_folder_id};
pub use moves::{DROP_HOVER_DELAY, MOVE_NOTICE_LIFETIME, MediaMoveTarget, ROTATION_SENTENCE, TREE_FILTER_MINIMUM, target_of};
pub use nodes::{MediaNodeViewModel, flatten};
pub use rows::{MediaRowViewModel, RowPlace, item_of, matches_local, sort_rows};
pub(crate) use secondary::is_in;
pub use secondary::{ALSO_SENTENCE, SECONDARY_TOO_OLD};
pub use tree::find_new_category;

use super::{KindChip, ListenVolumeViewModel, MediaImportQueue, MediaInsertTarget};
use crate::{
    abstractions::{ClipboardService, LocalEvent, background, start},
    numbers::french_integer,
    services::{ConfirmRequest, DialogService, MediaBrowserPreferences, PflPlayer, UiClock, wording},
    shortcuts::shortcut_catalog::display,
};
use secondary::MembershipUndo;

pub const PAGE_SIZE: i32 = 200;
/// Taille des pages de complement une fois la premiere affichee (le serveur borne a 1 000).
pub const BULK_PAGE_SIZE: i32 = 1000;
/// Temporisation de la recherche au clavier.
pub const SEARCH_DELAY: TimeSpan = TimeSpan::from_millis(200);
/// Au-dela de ce nombre de lignes ajoutees, retirees ou changees, une relecture remplace la liste d'un bloc plutot que ligne a ligne.
pub const SILENT_MERGE_LIMIT: usize = 200;
/// Cle de l'enveloppe des categories envoyee par le serveur : jamais affichee, ses enfants passent au premier niveau.
pub const CATEGORIES_ROOT_KEY: &str = "categories";
const SERVER_SORT_KEYS: [&str; 8] = ["artist", "title", "year", "added", "lastplayed", "duration", "album", "kind"];

/// Filtre rapide du volet gauche. Les filtres « serveur » changent la requete ; les filtres « locaux » s'appliquent aux lignes deja chargees.
#[derive(Debug)]
pub struct QuickFilter {
    pub key: &'static str,
    pub label: &'static str,
    pub hint: &'static str,
    pub is_local: bool,
    pub is_selected: Observable<bool>,
    pub count: Observable<Option<i32>>,
    /// Faux quand le filtre n'a pas de sens sur cette station (aucune categorie « Nouveautés ») : la pastille disparait.
    pub is_available: Observable<bool>,
}

bindable!(QuickFilter {
    key,
    label,
    hint,
    is_local,
    is_selected,
    count,
    is_available,
    fn count_text
});

impl QuickFilter {
    fn new(key: &'static str, label: &'static str, hint: &'static str, is_local: bool) -> Rc<Self> {
        Rc::new(Self {
            key,
            label,
            hint,
            is_local,
            is_selected: Observable::default(),
            count: Observable::default(),
            is_available: Observable::new(true),
        })
    }

    pub fn count_text(&self) -> String {
        self.count.get().map(|count| french_integer(count.into())).unwrap_or_default()
    }
}

/// Selection gardee quand l'ecran est quitte : categorie, ligne courante et lignes choisies (dans l'ordre affiche).
#[derive(Debug, Clone)]
pub struct MediaSelection {
    pub node: Option<Rc<MediaNodeViewModel>>,
    pub item: Option<Rc<MediaRowViewModel>>,
    pub rows: Vec<Rc<MediaRowViewModel>>,
}

/// Ce que le navigateur recoit de l'ecran qui le montre.
pub struct MediaBrowserOptions {
    pub store: Arc<dyn MediaStore>,
    pub clock: Rc<dyn UiClock>,
    pub target: Option<Rc<dyn MediaInsertTarget>>,
    pub pfl: Option<Rc<dyn PflPlayer>>,
    pub can_edit: bool,
    /// Le compte a le droit de classer la mediatheque de cette station (mediatheque.classer).
    pub can_classify: bool,
    /// `None` : sans confirmation.
    pub dialogs: Option<Rc<dyn DialogService>>,
    /// `None` : « Copier le chemin » indisponible.
    pub clipboard: Option<Rc<dyn ClipboardService>>,
    /// Volume de la pre-ecoute, sur le curseur de l'ecran.
    pub pfl_volume: Option<Rc<ListenVolumeViewModel>>,
    pub utc_now: Rc<dyn Fn() -> DateTime>,
}

impl MediaBrowserOptions {
    /// Consultation seule ; le reste se pose champ par champ.
    pub fn new(store: Arc<dyn MediaStore>, clock: Rc<dyn UiClock>) -> Self {
        Self {
            store,
            clock,
            target: None,
            pfl: None,
            can_edit: false,
            can_classify: false,
            dialogs: None,
            clipboard: None,
            pfl_volume: None,
            utc_now: Rc::new(DateTime::utc_now),
        }
    }
}

impl fmt::Debug for MediaBrowserOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MediaBrowserOptions")
    }
}

type Categories = HashMap<i32, CategoryDto>;

pub struct MediaBrowserViewModel {
    this: Weak<Self>,
    store: Arc<dyn MediaStore>,
    pfl: Option<Rc<dyn PflPlayer>>,
    target: Option<Rc<dyn MediaInsertTarget>>,
    dialogs: Option<Rc<dyn DialogService>>,
    clipboard: Option<Rc<dyn ClipboardService>>,
    utc_now: Rc<dyn Fn() -> DateTime>,
    can_edit: bool,
    can_classify: bool,
    /// Volume de la pre-ecoute, sur le curseur de l'ecran.
    pub pfl_volume: Option<Rc<ListenVolumeViewModel>>,

    /// Toutes les lignes chargees, avant les filtres locaux.
    all: ObservableList<Rc<MediaRowViewModel>>,
    /// Selection multiple, dans l'ordre affiche ; la ligne courante seule sinon.
    selected_rows: ObservableList<Rc<MediaRowViewModel>>,
    categories: Observable<Rc<Categories>>,
    new_category_id: Observable<Option<i32>>,
    /// Temps restant avant la recherche au clavier ; `None` : rien n'attend.
    search_remaining: Cell<Option<TimeSpan>>,
    /// Une propriete est posee sans declencher ses effets.
    silent: Cell<bool>,
    query_version: Cell<u64>,
    pfl_row: RefCell<Option<Rc<MediaRowViewModel>>>,
    /// Cles des dossiers deplies, dans l'ordre ou ils l'ont ete : gardees quand l'arbre est relu, et memorisees dans les preferences du poste.
    expanded: RefCell<IndexSet<String>>,
    /// Mise a jour de `visible_nodes` en cours (la liste peut effacer sa selection en retirant un noeud).
    syncing_tree: Cell<bool>,
    reloading: Cell<bool>,
    reload_again: Cell<bool>,
    /// Ceux qui attendent la fin de la relecture en cours.
    reload_waiters: RefCell<Vec<oneshot::Sender<()>>>,
    first_tree_match: RefCell<Option<Rc<MediaNodeViewModel>>>,
    rows_drag_active: Cell<bool>,
    hover: RefCell<Option<(Rc<MediaNodeViewModel>, DateTime)>>,
    move_notice_remaining: Cell<TimeSpan>,
    last_move: RefCell<Option<(MediaMoveUndoDto, Vec<i64>)>>,
    last_membership: RefCell<Option<MembershipUndo>>,
    undo_changed: Trigger,

    /// File d'envoi des fichiers du poste (bande IMPORTS sous les resultats).
    pub imports: Rc<MediaImportQueue>,
    /// Au-dela de ce nombre de resultats, le navigateur s'arrete apres la premiere page et propose « Charger la suite ».
    pub auto_load_limit: Cell<i32>,
    /// Tout l'arbre, y compris ce qui ne s'affiche pas (selection par cle, compteurs).
    pub nodes: ObservableList<Rc<MediaNodeViewModel>>,
    /// L'arbre tel qu'il s'affiche : sans ce qui fait doublon ailleurs (types, etats deja en filtres rapides), sans l'enveloppe « Catégories », selon les
    /// dossiers deplies. Le noeud courant reste toujours visible.
    pub visible_nodes: ObservableList<Rc<MediaNodeViewModel>>,
    pub items: ObservableList<Rc<MediaRowViewModel>>,
    pub quick_filters: Vec<Rc<QuickFilter>>,
    /// Une ligne de types : Tout, Musique, Jingles, Pubs, Infos, Voice tracks, Tapis, Flux, Commandes.
    pub kind_chips: Vec<Rc<KindChip>>,
    pub selected_node: Observable<Option<Rc<MediaNodeViewModel>>>,
    pub selected_item: Observable<Option<Rc<MediaRowViewModel>>>,
    /// Volet de details sous les resultats.
    pub is_detail_visible: Observable<bool>,
    /// Filtre rapide par type ; `None` = tous. Se combine avec le noeud de l'arbre (le noeud type gagne).
    kind_filter: Observable<Option<ItemKind>>,
    /// Filtre rapide actif (cle) ; `None` = aucun.
    pub active_quick_filter: Observable<Option<&'static str>>,
    pub search_text: Observable<String>,
    pub total: Observable<i32>,
    pub sort_key: Observable<String>,
    pub sort_descending: Observable<bool>,
    pub status: Observable<String>,
    pub has_error: Observable<bool>,
    pub is_busy: Observable<bool>,
    /// La derniere lecture (arbre, page de resultats) a echoue : la liste le dit en grand. Un geste refuse ne leve que `has_error` : sa phrase s'ecrit dans la
    /// barre d'etat, la liste reste lisible.
    pub load_failed: Observable<bool>,
    /// Le compteur, la duree et le tri restent vides tant qu'aucune page n'est arrivee.
    pub(super) is_summarized: Observable<bool>,
    pub pfl_title: Observable<Option<String>>,
    /// Montrer aussi les categories sans element diffusable, attenuees, pour y deposer des fichiers.
    pub show_empty_categories: Observable<bool>,
    /// Filtre de l'arbre : les categories et dossiers dont le chemin contient tous les mots, avec leurs parents ; vide = l'arbre normal.
    pub tree_filter: Observable<String>,
    /// « 3 dossiers », ou « Aucun dossier pour « x » ».
    pub tree_filter_summary: Observable<String>,
    /// La liste est assez longue pour qu'un filtre serve (ou un filtre est en cours).
    pub show_tree_filter: Observable<bool>,
    /// La phrase qui suit un deplacement (largeur de la liste, avec « Annuler »).
    pub move_notice: Observable<String>,

    /// Ouvrir la fiche de cet identifiant.
    pub detail_requested: LocalEvent<i64>,
    pub cue_editor_requested: LocalEvent<i64>,
    /// Tri, volet ou arbre modifies : l'ecran memorise les preferences du poste.
    pub preferences_changed: LocalEvent<()>,
    /// Une ligne vient d'etre ajoutee et selectionnee : la vue la fait defiler dans la fenetre.
    pub reveal_requested: LocalEvent<Rc<MediaRowViewModel>>,
    /// Un noeud cache vient d'etre choisi par programme : ses dossiers se sont deplies, la vue le fait defiler dans l'arbre.
    pub node_reveal_requested: LocalEvent<Rc<MediaNodeViewModel>>,
    /// « Déplacer vers… » : l'ecran ouvre le choix de la destination.
    pub move_to_requested: LocalEvent<()>,
    /// « Ajouter aussi à… » : l'ecran ouvre le choix de la categorie.
    pub also_add_to_requested: LocalEvent<()>,

    pub set_kind_command: Command,
    pub clear_filters_command: Command,
    pub toggle_quick_filter_command: Command,
    pub toggle_detail_command: Command,
    pub toggle_expand_command: Command,
    pub load_more_command: Command,
    pub refresh_command: Command,
    pub sort_command: Command,
    pub clear_search_command: Command,
    pub insert_next_command: Command,
    pub insert_end_command: Command,
    pub pfl_command: Command,
    pub pfl_row_command: Command,
    pub open_detail_command: Command,
    pub open_row_detail_command: Command,
    pub open_cue_editor_command: Command,
    pub copy_path_command: Command,
    pub delete_command: Command,
    pub restore_command: Command,
    pub delete_category_command: Command,
    pub clear_tree_filter_command: Command,
    pub move_to_command: Command,
    pub take_out_of_folder_command: Command,
    pub delete_folder_command: Command,
    pub dismiss_move_notice_command: Command,
    pub undo_last_command: Command,
    pub also_add_to_command: Command,
    pub remove_from_category_command: Command,
}

bindable!(MediaBrowserViewModel {
    imports,
    pfl_volume,
    nodes,
    visible_nodes,
    items,
    quick_filters,
    kind_chips,
    selected_node,
    selected_item,
    is_detail_visible,
    fn has_selection,
    fn show_detail,
    fn active_filter_label,
    fn is_disabled_view,
    search_text,
    total,
    fn count_text,
    fn has_more,
    fn is_complete,
    sort_key,
    sort_descending,
    fn sort_label,
    status,
    has_error,
    is_busy,
    load_failed,
    pfl_title,
    fn is_pfl_playing,
    fn pfl_label,
    fn summary_text,
    fn total_duration_text,
    fn selection_count,
    fn has_multi_selection,
    fn selection_text,
    fn can_edit,
    fn can_upload,
    fn upload_disabled_reason,
    fn add_files_tooltip,
    fn add_folder_tooltip,
    fn delete_disabled_reason,
    fn delete_label,
    fn delete_tooltip,
    fn restore_tooltip,
    fn target_label,
    fn has_target,
    fn insert_next_label,
    fn has_end_target,
    fn insert_next_menu_label,
    fn insert_end_menu_label,
    fn context_text,
    show_empty_categories,
    fn can_manage_categories,
    fn manage_categories_disabled_reason,
    fn shows_category_delete,
    fn delete_category_label,
    fn delete_category_reason,
    fn has_delete_category_reason,
    fn delete_category_hint,
    tree_filter,
    tree_filter_summary,
    show_tree_filter,
    fn is_tree_filtered,
    fn can_move,
    fn move_disabled_reason,
    fn shows_folder,
    fn take_out_of_folder_label,
    fn delete_folder_label,
    move_notice,
    fn has_move_notice,
    fn undo_label,
    fn can_move_folders,
    fn shows_folder_move,
    fn has_folder_move_reason,
    fn folder_move_reason,
    fn move_folder_label,
    fn can_also_add,
    fn shows_secondary_gestures,
    fn also_add_disabled_reason,
    fn remove_from_category_label,
    fn shows_remove_from_category,
    set_kind_command,
    clear_filters_command,
    toggle_quick_filter_command,
    toggle_detail_command,
    toggle_expand_command,
    load_more_command,
    refresh_command,
    sort_command,
    clear_search_command,
    insert_next_command,
    insert_end_command,
    pfl_command,
    pfl_row_command,
    open_detail_command,
    open_row_detail_command,
    open_cue_editor_command,
    copy_path_command,
    delete_command,
    restore_command,
    delete_category_command,
    clear_tree_filter_command,
    move_to_command,
    take_out_of_folder_command,
    delete_folder_command,
    dismiss_move_notice_command,
    undo_last_command,
    also_add_to_command,
    remove_from_category_command
});

impl fmt::Debug for MediaBrowserViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MediaBrowserViewModel({})", self.summary_text())
    }
}

fn quick_filters() -> Vec<Rc<QuickFilter>> {
    vec![
        QuickFilter::new("new", "Nouveautés", "Catégorie Nouveautés de la station", false),
        QuickFilter::new("recent", "Récemment ajoutés", "Ajoutés depuis 7 jours", false),
        QuickFilter::new(
            "missing",
            "Fichier manquant",
            "Fichiers absents du disque : à réparer, ne se programment pas",
            false,
        ),
        QuickFilter::new(
            "unanalyzed",
            "Non analysé",
            "Sonie non mesurée : pas de gain de lecture, forme d'onde à générer",
            true,
        ),
        QuickFilter::new("neverplayed", "Jamais diffusé", "Aucun passage à l'antenne", true),
        // Plus de corbeille : ce filtre montre les fiches hors diffusion qui restent, seulement s'il en reste.
        QuickFilter::new(
            "trash",
            "Hors diffusion",
            "Fiches hors diffusion : anciennes mises à la corbeille, ou mises de côté par la migration ; jamais tirées ni diffusées · Remettre en diffusion, ou Supprimer…",
            false,
        ),
    ]
}

/// Les identifiants et virgules sonores se trouvent par leur categorie dans l'arbre.
fn kind_chips() -> Vec<Rc<KindChip>> {
    let all = KindChip::new("Tout", None);
    all.is_selected.set(true);
    let kinds = [
        ItemKind::Music,
        ItemKind::Jingle,
        ItemKind::Ad,
        ItemKind::News,
        ItemKind::Voicetrack,
        ItemKind::Bed,
        ItemKind::Stream,
        ItemKind::Command,
    ];
    let chips = kinds.into_iter().map(|kind| KindChip::new(wording::kind_plural(kind), Some(kind)));
    std::iter::once(all).chain(chips).collect()
}

/// « 612 h 04 min », « 45 min 12 s », « 8 s ».
fn total_words(total: TimeSpan) -> String {
    super::time_text::words(total.max(TimeSpan::ZERO))
}

impl MediaBrowserViewModel {
    pub fn new(options: MediaBrowserOptions) -> Rc<Self> {
        let clock = options.clock;
        let imports = MediaImportQueue::new(options.store.clone());
        let browser = Rc::new_cyclic(|this: &Weak<Self>| Self {
            this: this.clone(),
            store: options.store,
            pfl: options.pfl,
            target: options.target,
            dialogs: options.dialogs,
            clipboard: options.clipboard,
            utc_now: options.utc_now,
            can_edit: options.can_edit,
            can_classify: options.can_classify,
            pfl_volume: options.pfl_volume,
            all: ObservableList::new(),
            selected_rows: ObservableList::new(),
            categories: Observable::default(),
            new_category_id: Observable::default(),
            search_remaining: Cell::default(),
            silent: Cell::default(),
            query_version: Cell::default(),
            pfl_row: RefCell::default(),
            expanded: RefCell::default(),
            syncing_tree: Cell::default(),
            reloading: Cell::default(),
            reload_again: Cell::default(),
            reload_waiters: RefCell::default(),
            first_tree_match: RefCell::default(),
            rows_drag_active: Cell::default(),
            hover: RefCell::default(),
            move_notice_remaining: Cell::default(),
            last_move: RefCell::default(),
            last_membership: RefCell::default(),
            undo_changed: Trigger::default(),
            imports,
            auto_load_limit: Cell::new(10_000),
            nodes: ObservableList::new(),
            visible_nodes: ObservableList::new(),
            items: ObservableList::new(),
            quick_filters: quick_filters(),
            kind_chips: kind_chips(),
            selected_node: Observable::default(),
            selected_item: Observable::default(),
            is_detail_visible: Observable::new(true),
            kind_filter: Observable::default(),
            active_quick_filter: Observable::default(),
            search_text: Observable::default(),
            total: Observable::default(),
            sort_key: Observable::new("artist".to_owned()),
            sort_descending: Observable::default(),
            status: Observable::default(),
            has_error: Observable::default(),
            is_busy: Observable::default(),
            load_failed: Observable::default(),
            is_summarized: Observable::default(),
            pfl_title: Observable::default(),
            show_empty_categories: Observable::new(true),
            tree_filter: Observable::default(),
            tree_filter_summary: Observable::default(),
            show_tree_filter: Observable::default(),
            move_notice: Observable::default(),
            detail_requested: LocalEvent::new(),
            cue_editor_requested: LocalEvent::new(),
            preferences_changed: LocalEvent::new(),
            reveal_requested: LocalEvent::new(),
            node_reveal_requested: LocalEvent::new(),
            move_to_requested: LocalEvent::new(),
            also_add_to_requested: LocalEvent::new(),
            set_kind_command: Command::with(this, |browser: &Self, chip: Rc<KindChip>| browser.set_kind(&chip)),
            clear_filters_command: Command::new(this, Self::clear_filters),
            toggle_quick_filter_command: Command::with(this, |browser: &Self, filter: Rc<QuickFilter>| {
                browser.toggle_quick_filter(&filter)
            }),
            toggle_detail_command: Command::new(this, |browser: &Self| {
                browser.is_detail_visible.set(!browser.is_detail_visible.get());
            }),
            toggle_expand_command: Command::with(this, |browser: &Self, node: Option<Rc<MediaNodeViewModel>>| {
                if let Some(node) = node {
                    browser.set_expanded(&node, !node.is_expanded.get());
                }
            }),
            load_more_command: Command::future(this, |browser: Rc<Self>| async move { browser.load_more().await })
                .when(this, |browser| browser.has_more() && !browser.is_busy.get()),
            refresh_command: Command::future(this, |browser: Rc<Self>| async move {
                browser.initialize().await;
                browser.search().await;
            }),
            sort_command: Command::future_with(this, |browser: Rc<Self>, key: String| async move { browser.sort(&key).await }),
            clear_search_command: Command::new(this, Self::clear_search),
            insert_next_command: Command::future(this, |browser: Rc<Self>| async move { browser.insert(false).await })
                .when(this, Self::can_insert),
            insert_end_command: Command::future(this, |browser: Rc<Self>| async move { browser.insert(true).await })
                .when(this, |browser| browser.can_insert() && browser.has_end_target()),
            pfl_command: Command::future(this, |browser: Rc<Self>| async move { browser.toggle_pfl().await }).when(this, |browser| {
                browser.can_audition() && (browser.has_selection() || browser.is_pfl_playing())
            }),
            pfl_row_command: Command::future_with(this, |browser: Rc<Self>, row: Rc<MediaRowViewModel>| async move {
                browser.audition_row(row).await
            })
            .when(this, Self::can_audition),
            open_detail_command: Command::new(this, |browser: &Self| {
                if let Some(item) = browser.selected_item.get() {
                    browser.detail_requested.raise(&item.id());
                }
            })
            .when(this, Self::has_selection),
            open_row_detail_command: Command::with(this, |browser: &Self, row: Rc<MediaRowViewModel>| {
                browser.detail_requested.raise(&row.id())
            }),
            open_cue_editor_command: Command::new(this, |browser: &Self| {
                if let Some(item) = browser.selected_item.get() {
                    browser.cue_editor_requested.raise(&item.id());
                }
            })
            .when(this, |browser| browser.selected_item.get().is_some_and(|item| !item.is_missing())),
            copy_path_command: Command::new(this, Self::copy_path)
                .when(this, |browser| browser.has_selection() && browser.clipboard.is_some()),
            delete_command: Command::future(this, |browser: Rc<Self>| async move { browser.delete().await }).when(this, Self::can_delete),
            restore_command: Command::future(this, |browser: Rc<Self>| async move { browser.restore().await }).when(this, |browser| {
                browser.store.can_delete_media() && browser.is_disabled_view() && browser.has_target_rows()
            }),
            delete_category_command: Command::future(this, |browser: Rc<Self>| async move { browser.delete_category().await })
                .when(this, Self::can_delete_category),
            clear_tree_filter_command: Command::new(this, |browser: &Self| {
                browser.tree_filter.set("");
            }),
            move_to_command: Command::new(this, |browser: &Self| browser.move_to_requested.raise(&())).when(this, Self::can_move_rows),
            take_out_of_folder_command: Command::future(this, |browser: Rc<Self>| async move { browser.take_out_of_folder().await })
                .when(this, |browser| browser.can_move_rows() && browser.shows_folder()),
            delete_folder_command: Command::future(this, |browser: Rc<Self>| async move { browser.delete_folder().await })
                .when(this, |browser| browser.can_move() && browser.shows_folder()),
            dismiss_move_notice_command: Command::new(this, |browser: &Self| {
                browser.move_notice.set("");
            }),
            undo_last_command: Command::future(this, |browser: Rc<Self>| async move { browser.undo_last().await })
                .when(this, Self::can_undo_last),
            also_add_to_command: Command::new(this, |browser: &Self| browser.also_add_to_requested.raise(&())).when(this, |browser| {
                browser.can_also_add() && !browser.is_disabled_view() && browser.has_target_rows()
            }),
            remove_from_category_command: Command::future(this, |browser: Rc<Self>| async move { browser.remove_from_category().await })
                .when(this, Self::can_remove_from_category),
        });
        browser.listen(&*clock);
        browser
    }

    fn listen(&self, clock: &dyn UiClock) {
        let this = &self.this;
        self.kind_filter.changed(this, |browser, _| browser.start_search());
        self.is_detail_visible.changed(this, |browser, _| browser.remember_preferences());
        self.selected_node
            .changed(this, |browser, node| browser.on_selected_node(node.as_ref()));
        self.selected_item
            .changed(this, |browser, row| browser.on_selected_item(row.as_ref()));
        self.search_text.changed(this, |browser, _| {
            if !browser.silent.get() {
                browser.search_remaining.set(Some(SEARCH_DELAY));
            }
        });
        self.show_empty_categories.changed(this, |browser, _| {
            browser.sync_visible_nodes();
            browser.remember_preferences();
        });
        self.tree_filter.changed(this, |browser, _| browser.on_tree_filter());
        self.imports
            .completed
            .on(this, |browser, (item, result)| browser.on_import_completed(item, result));
        self.imports.idle.on(this, |browser, ()| {
            browser.run_detached(|browser| async move {
                browser.refresh_tree().await;
            });
        });
        clock.tick().on(this, |browser, tick| browser.on_tick(tick.delta, tick.now));
    }

    /// Lance une tache que personne n'attend.
    fn run_detached<F: Future<Output = ()> + 'static>(&self, task: impl FnOnce(Rc<Self>) -> F) {
        if let Some(this) = self.this.upgrade() {
            start(task(this));
        }
    }

    /// Appel au magasin, hors du fil de l'interface.
    async fn ask<T, F>(&self, call: impl FnOnce(Arc<dyn MediaStore>) -> F) -> Result<T>
    where
        T: Send + 'static,
        F: Future<Output = Result<T>> + Send + 'static,
    {
        background(call(self.store.clone())).await
    }

    /// Vrai aussi sans dialogue pour poser la question.
    async fn confirm(&self, request: ConfirmRequest) -> bool {
        match &self.dialogs {
            Some(dialogs) => dialogs.confirm(request).await,
            None => true,
        }
    }

    fn silently<T>(&self, change: impl FnOnce() -> T) -> T {
        self.silent.set(true);
        let result = change();
        self.silent.set(false);
        result
    }

    fn remember_preferences(&self) {
        if !self.silent.get() {
            self.preferences_changed.raise(&());
        }
    }

    fn set_status(&self, text: impl Into<String>, is_error: bool) {
        self.status.set(text);
        self.has_error.set(is_error);
    }

    fn category(&self, id: i32) -> Option<CategoryDto> {
        self.categories.with(|categories| categories.get(&id).cloned())
    }

    fn on_tick(&self, delta: TimeSpan, _now: NaiveDateTime) {
        self.tick_move_notice(delta);
        if let Some(remaining) = self.search_remaining.get() {
            let remaining = remaining - delta;
            self.search_remaining.set(Some(remaining));
            if remaining <= TimeSpan::ZERO {
                self.start_search();
            }
        }
        if self.is_pfl_playing() && self.pfl.as_ref().is_some_and(|pfl| !pfl.is_playing()) {
            self.clear_pfl_indicator();
        }
    }

    // ------------------------------------------------------------------ ce que le poste et le compte permettent

    pub fn can_edit(&self) -> bool {
        self.can_edit
    }

    /// Le magasin recoit des fichiers du poste (serveur relie avec le droit d'ajouter, ou demonstration).
    pub fn can_upload(&self) -> bool {
        self.store.can_upload()
    }

    /// Pourquoi l'ajout est grise ; vide quand tout est possible.
    pub fn upload_disabled_reason(&self) -> &'static str {
        if self.can_upload() {
            ""
        } else if self.can_edit {
            "Indisponible : ce poste n'est pas relié à un serveur qui reçoit des fichiers (démonstration)"
        } else {
            "Votre compte n'a pas le droit d'ajouter des sons sur cette station"
        }
    }

    pub fn add_files_tooltip(&self) -> String {
        if self.can_upload() {
            format!(
                "Ajouter des fichiers audio dans la catégorie sélectionnée ({}) · le glisser-déposer depuis l'Explorateur marche aussi",
                display("Ctrl+Shift+A")
            )
        } else {
            self.upload_disabled_reason().to_owned()
        }
    }

    pub fn add_folder_tooltip(&self) -> &'static str {
        if self.can_upload() {
            "Ajouter tous les fichiers audio d'un dossier, sous-dossiers compris, dans la catégorie sélectionnée"
        } else {
            self.upload_disabled_reason()
        }
    }

    /// Pourquoi supprimer est grise : un droit a part d'ajouter.
    pub fn delete_disabled_reason(&self) -> &'static str {
        if self.store.can_delete_media() {
            ""
        } else if self.can_edit {
            "Indisponible : ce poste n'est pas relié à un serveur qui supprime des sons (démonstration)"
        } else {
            "Votre compte n'a pas le droit de supprimer des sons sur cette station"
        }
    }

    /// « Supprimer… » (definitif, fiche et fichier), ou « Mettre hors diffusion… » face a un serveur plus ancien, qui n'a que l'ancienne corbeille.
    pub fn delete_label(&self) -> &'static str {
        if self.store.deletes_for_good() {
            "Supprimer…"
        } else {
            "Mettre hors diffusion…"
        }
    }

    pub fn delete_tooltip(&self) -> String {
        let key = display("Delete");
        if !self.store.can_delete_media() {
            self.delete_disabled_reason().to_owned()
        } else if !self.store.deletes_for_good() {
            format!(
                "Ce serveur ne supprime pas encore : la sélection passe hors diffusion, fichier gardé ({key}, confirmation) · mettez le serveur à jour pour supprimer"
            )
        } else if self.is_disabled_view() {
            format!("Supprimer définitivement la sélection : fiche et fichier ({key}, confirmation, irréversible)")
        } else {
            format!("Supprimer la sélection de la médiathèque : fiche et fichier, définitivement ({key}, confirmation, irréversible)")
        }
    }

    pub fn restore_tooltip(&self) -> &'static str {
        if self.store.can_delete_media() {
            "Remettre la sélection en diffusion : les fiches redeviennent diffusables"
        } else {
            self.delete_disabled_reason()
        }
    }

    // ------------------------------------------------------------------ cible des insertions

    pub fn target_label(&self) -> String {
        self.target.as_ref().map(|target| target.label()).unwrap_or_default()
    }

    pub fn has_target(&self) -> bool {
        self.target.is_some()
    }

    pub fn insert_next_label(&self) -> String {
        self.target.as_ref().map(|target| target.next_label()).unwrap_or_default()
    }

    pub fn has_end_target(&self) -> bool {
        self.target.as_ref().is_some_and(|target| target.supports_end())
    }

    /// « Insérer en suivant (playlist) », « Insérer en suivant (heure 16:00) ».
    pub fn insert_next_menu_label(&self) -> String {
        match &self.target {
            None => String::new(),
            Some(target) if target.supports_end() => format!("Insérer en suivant ({})", target.label()),
            Some(target) => target.next_label(),
        }
    }

    pub fn insert_end_menu_label(&self) -> String {
        if self.has_end_target() {
            format!("Insérer en fin ({})", self.target_label())
        } else {
            String::new()
        }
    }

    /// Ou partent les elements choisis : « Insertion vers : playlist », « Placement sur : cart F3 », ou « Consultation » sans cible.
    pub fn context_text(&self) -> String {
        if !self.has_target() {
            "Consultation : aucune insertion depuis cette fenêtre".to_owned()
        } else if self.has_end_target() {
            format!("Insertion vers : {}", self.target_label())
        } else {
            format!("Placement sur : {}", self.target_label())
        }
    }

    // ------------------------------------------------------------------ filtres au-dessus de la liste

    fn set_kind(&self, chip: &Rc<KindChip>) {
        for other in &self.kind_chips {
            other.is_selected.set(other == chip);
        }
        self.kind_filter.set(chip.kind);
    }

    pub fn kind_filter(&self) -> Option<ItemKind> {
        self.kind_filter.get()
    }

    pub fn quick_filter(&self, key: &str) -> Option<&Rc<QuickFilter>> {
        self.quick_filters.iter().find(|filter| filter.key == key)
    }

    /// Filtres choisis, ecrits pour l'operateur : « Musique », « Musique, Jamais diffusé » ; vide sans filtre.
    pub fn active_filter_label(&self) -> String {
        let kinds = self.kind_chips.iter().filter(|chip| chip.kind.is_some() && chip.is_selected.get());
        let kinds = kinds.map(|chip| chip.label.as_str());
        let quick = self
            .quick_filters
            .iter()
            .filter(|filter| filter.is_selected.get())
            .map(|filter| filter.label);
        kinds.chain(quick).collect::<Vec<_>>().join(", ")
    }

    /// Retire la pastille de type et le filtre rapide : la liste montre a nouveau tout le noeud courant.
    fn clear_filters(&self) {
        for filter in &self.quick_filters {
            filter.is_selected.set(false);
        }
        self.active_quick_filter.set(None);
        self.bump_disabled_count(0);
        for chip in &self.kind_chips {
            chip.is_selected.set(chip.kind.is_none());
        }
        // Le changement de pastille relance la recherche.
        if !self.kind_filter.set(None) {
            self.start_search();
        }
    }

    /// Un clic sur le filtre actif le retire ; un autre filtre le remplace (un seul a la fois).
    fn toggle_quick_filter(&self, filter: &Rc<QuickFilter>) {
        let signature = || {
            let query = self.build_query(0, PAGE_SIZE);
            (query.text, query.kind, query.category_id, query.folder_id, query.filter)
        };
        let before = signature();
        let is_on = !filter.is_selected.get();
        for other in &self.quick_filters {
            other.is_selected.set(is_on && other == filter);
        }
        self.active_quick_filter.set(is_on.then_some(filter.key));
        // Quittee a zero, la pastille « Hors diffusion » disparait.
        self.bump_disabled_count(0);
        if signature() == before {
            self.project();
        } else {
            self.start_search();
        }
    }

    /// La liste montre les fiches hors diffusion : lignes grisees, « Remettre en diffusion » en plus de « Supprimer… », pas d'insertion ni de rangement.
    pub fn is_disabled_view(&self) -> bool {
        let node_filter = self
            .selected_node
            .with(|node| node.as_ref().and_then(|node| node.dto().filter.clone()));
        self.active_quick_filter.get() == Some("trash") || matches!(node_filter.as_deref(), Some("trash" | "disabled"))
    }

    // ------------------------------------------------------------------ preferences du poste

    /// Applique les preferences memorisees (tri, volet, dossiers deplies, categories vides) ; re-trie si des lignes sont deja la.
    pub fn apply_settings(&self, mut settings: MediaBrowserPreferences) {
        settings.normalize();
        self.silently(|| {
            self.sort_key.set(settings.sort_key.clone());
            self.sort_descending.set(settings.sort_descending);
            self.is_detail_visible.set(settings.detail_visible);
            self.expanded.replace(settings.expanded_nodes().iter().cloned().collect());
            self.nodes.with(|nodes| nodes.iter().for_each(|node| self.restore_expansion(node)));
            if let Some(selected) = self.selected_node.get() {
                self.expand_ancestors(&selected);
            }
            self.show_empty_categories.set(!settings.hide_empty_categories);
            self.sync_visible_nodes();
        });
        if !self.all.is_empty() {
            if self.is_complete() || !is_server_sort_key(&self.sort_key.get()) {
                self.project();
            } else {
                self.start_search();
            }
        }
    }

    pub fn write_settings(&self, settings: &mut MediaBrowserPreferences) {
        settings.sort_key = self.sort_key.get();
        settings.sort_descending = self.sort_descending.get();
        settings.detail_visible = self.is_detail_visible.get();
        settings.expanded_nodes = Some(self.expanded.borrow().iter().cloned().collect());
        settings.hide_empty_categories = !self.show_empty_categories.get();
    }
}

pub fn is_server_sort_key(key: &str) -> bool {
    SERVER_SORT_KEYS.iter().any(|known| known.eq_ignore_ascii_case(key))
}

/// Pas de reponse du serveur (delai, coupure, mandataire) : l'ecriture a peut-etre abouti.
pub(crate) fn is_no_answer(error: &Error) -> bool {
    let from_proxy = |api: &radio_client_core::ApiError| match api.status {
        502 | 504 => true,
        503 => api.error.is_none(),
        _ => false,
    };
    error.is_transport() || error.api().is_some_and(from_proxy)
}
