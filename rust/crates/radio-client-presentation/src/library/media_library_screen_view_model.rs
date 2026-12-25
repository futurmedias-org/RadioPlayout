mod keys;
mod prompts;
mod sheet;

use std::{
    cell::{Cell, RefCell},
    fmt,
    path::PathBuf,
    rc::{Rc, Weak},
};

use radio_contracts::{DateTime, perm};
use radio_ui::{
    bindable, bindable_enum,
    model::{Command, Observable, ObservableList, ToValue},
    value::Value,
};

pub use sheet::closing_checks_detail;

use super::{MoveGesture, MoveTargetPickerViewModel};
use crate::{
    abstractions::{FilePickerService, Keep, LocalEvent, start},
    programming::ProgrammingScreenViewModel,
    services::{DialogService, MediaBrowserSettings, MediaColumnLayout, Tick, category_rules, station_sync},
    session::StationSession,
    shell::{PaletteCommand, Screen, ScreenSite, ScreenViewModel, ShellViewModel},
    shortcuts::{
        KeyChord,
        shortcut_catalog::{display, is_macos},
    },
    view_models::{
        ItemStatus, KindValue, MainViewModel, MediaBrowserOptions, MediaBrowserViewModel, MediaDetailSection, MediaDetailViewModel,
        MediaImportQueue, MediaMoveTarget, MediaNodeViewModel, MediaRowViewModel, MediaSelection, PlaylistInsertTarget,
        PlaylistItemViewModel, media_browser_view_model::target_of,
    },
};

bindable_enum! {
    /// Volet de droite : le resume de la ligne choisie, ou la playlist a venir (cible du glisser-deposer).
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub enum LibrarySidePane {
        #[default]
        Detail,
        Playlist,
    }
}

type Row = Rc<MediaRowViewModel>;

const FOLDER_DROP_HINT: &str = "Sur un autre dossier : il y entre, avec ses sous-dossiers et ses éléments. Sur « Dossiers » : à la racine.";

/// Ecran Médiathèque. Compose le navigateur et ajoute ce que l'ecran unique demande : la fiche complete dans un volet, le volet « À venir » de la playlist
/// d'antenne pour deposer a une position precise, l'ajout de fichiers par le selecteur du systeme, et le clavier de la mediatheque. Les preferences (tri,
/// dossiers deplies, colonnes) sont celles du poste.
pub struct MediaLibraryScreenViewModel {
    base: ScreenViewModel,
    this: Weak<Self>,
    session: Rc<StationSession>,
    dialogs: Rc<dyn DialogService>,
    files: Option<Rc<dyn FilePickerService>>,
    shell: Weak<ShellViewModel>,
    keep: Keep,
    /// La premiere visite a lu l'arbre et la premiere page.
    is_started: Cell<bool>,
    last_second: Cell<i64>,
    kept: RefCell<Option<MediaSelection>>,
    /// Change ailleurs pendant que l'ecran etait ferme : relu a la prochaine ouverture.
    is_library_stale: Cell<bool>,
    is_sheet_stale: Cell<bool>,

    pub browser: Rc<MediaBrowserViewModel>,
    pub settings: Rc<MediaBrowserSettings>,
    pub air: Rc<MainViewModel>,
    pub side_pane: Observable<LibrarySidePane>,
    /// Un glisser de lignes est en cours : le volet montre la playlist a venir quel que soit l'onglet choisi.
    pub is_dragging_rows: Observable<bool>,
    /// Un dossier de l'arbre est en train d'etre glisse.
    pub is_dragging_folder: Observable<bool>,
    /// Des fichiers du systeme survolent l'ecran : l'invitation a deposer s'affiche avec la categorie cible.
    pub is_dragging_files: Observable<bool>,
    /// Ecrit au bas de l'arbre pendant un glisser : ce que le depot ferait ici, ou pourquoi il n'est pas possible.
    pub drop_hint: Observable<String>,
    /// La ligne a l'antenne puis les lignes en attente : ou deposer (avant une ligne, ou a la fin).
    pub upcoming: ObservableList<Rc<PlaylistItemViewModel>>,
    /// La fiche complete, dans le volet.
    pub sheet: Observable<Option<Rc<MediaDetailViewModel>>>,
    pub move_picker: Observable<Option<Rc<MoveTargetPickerViewModel>>>,

    pub is_folder_prompt_open: Observable<bool>,
    pub folder_name: Observable<String>,
    /// Le dossier choisi dans l'arbre a l'ouverture de la fenetre ; `None` : a la racine.
    folder_parent: Observable<Option<MediaMoveTarget>>,

    pub is_category_prompt_open: Observable<bool>,
    pub category_code: Observable<String>,
    pub category_name: Observable<String>,
    pub category_kind: Observable<KindValue>,
    pub category_color: Observable<String>,
    /// Le refus du serveur, tel qu'il l'ecrit ; la saisie reste ouverte pour corriger.
    pub category_prompt_error: Observable<String>,
    pub is_creating_category: Observable<bool>,
    pub category_kinds: Vec<KindValue>,
    pub category_swatches: Vec<String>,

    /// Le focus clavier est dans l'arbre des categories (pose par la vue) : Entrée y passe aux resultats au lieu d'inserer.
    pub focus_in_tree: Cell<bool>,
    /// Le focus clavier est dans le filtre de l'arbre (pose par la vue) : ses touches ne sont pas celles de la recherche.
    pub focus_in_tree_filter: Cell<bool>,

    /// Ouvrir l'editeur de cue sur ce media, avec le magasin indexe par media.
    pub cue_editor_requested: LocalEvent<i64>,
    pub focus_search_requested: LocalEvent<()>,
    pub focus_results_requested: LocalEvent<()>,
    pub focus_tree_requested: LocalEvent<()>,
    pub focus_move_picker_requested: LocalEvent<()>,
    pub focus_folder_name_requested: LocalEvent<()>,
    pub focus_category_code_requested: LocalEvent<()>,

    pub show_detail_command: Command,
    pub show_playlist_command: Command,
    pub move_folder_to_command: Command,
    pub new_folder_command: Command,
    pub create_folder_command: Command,
    pub cancel_folder_prompt_command: Command,
    pub new_category_command: Command,
    pub create_category_command: Command,
    pub cancel_category_prompt_command: Command,
    pub pick_category_color_command: Command,
    pub add_files_command: Command,
    pub add_folder_command: Command,
    pub close_sheet_command: Command,
    pub open_selected_sheet_command: Command,
    pub select_sheet_section_command: Command,
}

bindable!(MediaLibraryScreenViewModel: ScreenViewModel, IScreenKeyHandler {
    browser,
    air,
    fn can_edit,
    fn has_selection,
    fn selected,
    fn selected_state_text,
    fn has_selected_state,
    fn selected_state_tone,
    fn empty_detail_text,
    fn has_search,
    fn show_loading,
    fn show_empty,
    fn is_emptied_by_filter,
    fn empty_title,
    fn empty_message,
    fn has_imports,
    side_pane,
    is_dragging_rows,
    is_dragging_folder,
    is_dragging_files,
    fn shows_drop_hint,
    fn is_detail_pane,
    fn is_playlist_pane,
    fn show_playlist_pane,
    fn show_detail_pane,
    fn file_drop_text,
    drop_hint,
    upcoming,
    fn upcoming_summary,
    sheet,
    fn is_sheet_open,
    move_picker,
    fn is_move_picker_open,
    is_folder_prompt_open,
    folder_name,
    fn folder_prompt_title,
    is_category_prompt_open,
    category_code,
    category_name,
    category_kind,
    category_color,
    category_prompt_error,
    fn has_category_prompt_error,
    is_creating_category,
    category_kinds,
    category_swatches,
    fn category_color_preview,
    fn has_category_color_preview,
    fn can_manage_categories,
    fn can_pick_files,
    show_detail_command,
    show_playlist_command,
    move_folder_to_command,
    new_folder_command,
    create_folder_command,
    cancel_folder_prompt_command,
    new_category_command,
    create_category_command,
    cancel_category_prompt_command,
    pick_category_color_command,
    add_files_command,
    add_folder_command,
    close_sheet_command,
    open_selected_sheet_command,
    select_sheet_section_command,
    ..base
});

impl fmt::Debug for MediaLibraryScreenViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MediaLibraryScreenViewModel({:?})", self.browser)
    }
}

fn press(command: &Command) {
    command.execute(&Value::Null);
}

impl MediaLibraryScreenViewModel {
    /// `settings` : les preferences du poste, deja lues ([`MediaBrowserSettings::load`] hors du fil de l'interface).
    pub fn new(site: &ScreenSite, settings: Rc<MediaBrowserSettings>) -> Rc<Self> {
        let session = site.session.clone();
        let air = session.main.clone();
        let browser = MediaBrowserViewModel::new(MediaBrowserOptions {
            target: Some(Rc::new(PlaylistInsertTarget::new(air.clone(), session.media.clone()))),
            pfl: session.media_pfl(),
            can_edit: session.can_edit_media(),
            can_classify: session.can(perm::MEDIATHEQUE_CLASSER),
            dialogs: Some(site.dialogs.clone()),
            clipboard: site.clipboard.clone(),
            pfl_volume: session.listening().map(|volumes| volumes.pfl.clone()),
            ..MediaBrowserOptions::new(session.media.clone(), site.clock.clone())
        });
        let screen = Rc::new_cyclic(|this: &Weak<Self>| Self {
            base: ScreenViewModel::new("mediatheque", "Médiathèque", "Icon.library-big"),
            this: this.clone(),
            session,
            dialogs: site.dialogs.clone(),
            files: site.files.clone(),
            shell: site.shell.clone(),
            keep: Keep::default(),
            is_started: Cell::default(),
            last_second: Cell::new(-1),
            kept: RefCell::default(),
            is_library_stale: Cell::default(),
            is_sheet_stale: Cell::default(),
            browser,
            settings,
            air,
            side_pane: Observable::default(),
            is_dragging_rows: Observable::default(),
            is_dragging_folder: Observable::default(),
            is_dragging_files: Observable::default(),
            drop_hint: Observable::default(),
            upcoming: ObservableList::new(),
            sheet: Observable::default(),
            move_picker: Observable::default(),
            is_folder_prompt_open: Observable::default(),
            folder_name: Observable::default(),
            folder_parent: Observable::default(),
            is_category_prompt_open: Observable::default(),
            category_code: Observable::default(),
            category_name: Observable::default(),
            category_kind: Observable::new(prompts::DEFAULT_KIND),
            category_color: Observable::default(),
            category_prompt_error: Observable::default(),
            is_creating_category: Observable::default(),
            category_kinds: category_rules::KINDS.iter().copied().map(KindValue).collect(),
            category_swatches: category_rules::SWATCHES.iter().map(|color| (*color).to_owned()).collect(),
            focus_in_tree: Cell::default(),
            focus_in_tree_filter: Cell::default(),
            cue_editor_requested: LocalEvent::new(),
            focus_search_requested: LocalEvent::new(),
            focus_results_requested: LocalEvent::new(),
            focus_tree_requested: LocalEvent::new(),
            focus_move_picker_requested: LocalEvent::new(),
            focus_folder_name_requested: LocalEvent::new(),
            focus_category_code_requested: LocalEvent::new(),
            show_detail_command: Command::new(this, |screen: &Self| {
                screen.side_pane.set(LibrarySidePane::Detail);
            }),
            show_playlist_command: Command::new(this, |screen: &Self| {
                screen.side_pane.set(LibrarySidePane::Playlist);
            }),
            move_folder_to_command: Command::new(this, |screen: &Self| {
                if let Some(folder) = screen.browser.current_folder_node() {
                    screen.open_move_picker(MoveGesture::Folder(folder));
                }
            })
            .when(this, |screen| {
                screen.browser.can_move_folders() && screen.browser.current_folder_node().is_some()
            }),
            new_folder_command: Command::new(this, Self::new_folder).when(this, |screen| screen.browser.can_move()),
            create_folder_command: Command::future(this, |screen: Rc<Self>| async move { screen.create_folder().await })
                .when(this, |screen| screen.folder_name.with(|name| !name.trim().is_empty())),
            cancel_folder_prompt_command: Command::new(this, |screen: &Self| {
                screen.is_folder_prompt_open.set(false);
            }),
            new_category_command: Command::new(this, Self::new_category).when(this, Self::can_manage_categories),
            create_category_command: Command::future(this, |screen: Rc<Self>| async move { screen.create_category().await })
                .when(this, |screen| {
                    screen.category_code.with(|code| !code.trim().is_empty()) && !screen.is_creating_category.get()
                }),
            cancel_category_prompt_command: Command::new(this, |screen: &Self| {
                screen.is_category_prompt_open.set(false);
            }),
            pick_category_color_command: Command::with(this, Self::pick_category_color),
            add_files_command: Command::future(this, |screen: Rc<Self>| async move { screen.add_files().await })
                .when(this, Self::can_pick_files),
            add_folder_command: Command::future(this, |screen: Rc<Self>| async move { screen.add_folder().await })
                .when(this, Self::can_pick_files),
            close_sheet_command: Command::future(this, |screen: Rc<Self>| async move {
                screen.close_sheet().await;
            }),
            open_selected_sheet_command: Command::future(this, |screen: Rc<Self>| async move {
                if let Some(row) = screen.browser.selected_item.get() {
                    screen.open_sheet(row.id()).await;
                }
            }),
            select_sheet_section_command: Command::with(this, |screen: &Self, section: MediaDetailSection| {
                if let Some(sheet) = screen.sheet.get() {
                    sheet.selected_section.set(section);
                }
            }),
        });
        screen.listen(site);
        screen.refresh_upcoming();
        screen
    }

    fn listen(&self, site: &ScreenSite) {
        let (this, browser) = (&self.this, &self.browser);
        browser.preferences_changed.on(this, |screen, ()| screen.save_preferences());
        browser.detail_requested.on(this, |screen, id| {
            let id = *id;
            screen.run(move |screen| async move { screen.open_sheet(id).await });
        });
        browser
            .cue_editor_requested
            .on(this, |screen, id| screen.cue_editor_requested.raise(id));
        browser
            .move_to_requested
            .on(this, |screen, ()| screen.open_rows_picker(MoveGesture::Move));
        browser
            .also_add_to_requested
            .on(this, |screen, ()| screen.open_rows_picker(MoveGesture::AlsoAdd));
        self.session.sync.changed().on(this, |screen, domains| {
            if station_sync::touches(domains, station_sync::LIBRARY) {
                screen.on_library_changed_elsewhere();
            }
        });
        site.clock.tick().on(this, Self::on_tick);
        let screen = this.clone();
        self.keep.add(self.air.playlist.subscribe(move |_| {
            if let Some(screen) = screen.upgrade() {
                screen.refresh_upcoming();
            }
        }));
        self.is_dragging_rows.changed(this, |screen, is_dragging| {
            screen.browser.set_rows_drag_active(*is_dragging);
            screen
                .drop_hint
                .set(if *is_dragging { screen.default_drop_hint() } else { String::new() });
        });
        self.is_dragging_folder.changed(this, |screen, is_dragging| {
            screen.drop_hint.set(if *is_dragging { FOLDER_DROP_HINT } else { "" });
        });
        self.forget_category_error();
    }

    /// Lance une tache que personne n'attend.
    fn run<F: Future<Output = ()> + 'static>(&self, task: impl FnOnce(Rc<Self>) -> F) {
        if let Some(screen) = self.this.upgrade() {
            start(task(screen));
        }
    }

    pub fn can_edit(&self) -> bool {
        self.session.can_edit_media()
    }

    // ------------------------------------------------------------------ chargement

    /// Premiere visite : preferences du poste, arbre et premiere page.
    pub fn ensure_loaded(&self) {
        if !self.is_started.replace(true) {
            self.browser.apply_settings(self.settings.get());
            self.run(|screen| async move { screen.browser.initialize().await });
        }
    }

    /// Ecran affiche : l'arbre, les categories et la recherche en cours se relisent en silence, et la fiche ouverte aussi. Ferme : a la prochaine ouverture ;
    /// jamais ouvert : la premiere visite lira tout.
    fn on_library_changed_elsewhere(&self) {
        let is_active = self.base.is_active.get();
        if self.is_sheet_open() {
            if is_active {
                self.reload_sheet_silently();
            } else {
                self.is_sheet_stale.set(true);
            }
        }
        if self.is_started.get() {
            if is_active {
                self.run(|screen| async move { screen.browser.reload_silently().await });
            } else {
                self.is_library_stale.set(true);
            }
        }
    }

    fn reload_sheet_silently(&self) {
        if let Some(sheet) = self.sheet.get() {
            start(async move { sheet.on_external_change().await });
        }
    }

    fn save_preferences(&self) {
        self.settings.update(|settings| self.browser.write_settings(settings));
        self.settings.save();
    }

    /// Disposition des colonnes posee par la vue (ordre et largeurs), memorisee avec le reste.
    pub fn save_columns(&self, mut columns: Vec<MediaColumnLayout>) {
        columns.retain(|column| !column.key.is_empty());
        self.settings.update(|settings| settings.columns = Some(columns));
        self.save_preferences();
    }

    // ------------------------------------------------------------------ resume de la ligne choisie

    pub fn has_selection(&self) -> bool {
        self.browser.has_selection()
    }

    pub fn selected(&self) -> Option<Row> {
        self.browser.selected_item.get()
    }

    /// Etat ecrit de la ligne choisie, jamais la couleur seule.
    pub fn selected_state_text(&self) -> &'static str {
        match self.selected() {
            None => "",
            Some(row) if row.is_disabled() => "HORS DIFFUSION",
            Some(row) if row.is_missing() => "FICHIER MANQUANT",
            Some(row) if row.is_expired => "PÉRIMÉ",
            Some(row) if row.is_upcoming => "À VENIR",
            Some(row) if !row.is_analyzed() => "NON ANALYSÉ",
            Some(_) => "",
        }
    }

    pub fn has_selected_state(&self) -> bool {
        !self.selected_state_text().is_empty()
    }

    pub fn selected_state_tone(&self) -> &'static str {
        match self.selected() {
            Some(row) if row.is_disabled() => "neutral",
            Some(row) if row.is_missing() => "error",
            Some(row) if row.is_upcoming => "info",
            _ => "warning",
        }
    }

    pub fn empty_detail_text(&self) -> String {
        format!(
            "Choisissez une ligne pour voir sa fiche résumée. Double-clic ou {} : fiche complète ; {} : pré-écoute ; {} : en suivant ; {} : en fin.",
            display("F2"),
            display("Ctrl+P"),
            display("Return"),
            display("Shift+Return")
        )
    }

    // ------------------------------------------------------------------ etats de la liste

    pub fn has_search(&self) -> bool {
        self.browser.search_text.with(|text| !text.is_empty())
    }

    fn is_list_empty(&self) -> bool {
        self.browser.items.is_empty() && !self.browser.load_failed.get()
    }

    /// Premier chargement : squelette a la place de la liste.
    pub fn show_loading(&self) -> bool {
        self.browser.is_busy.get() && self.is_list_empty()
    }

    /// Rien a montrer, et ce n'est ni un chargement ni une panne de lecture ; un geste refuse n'empeche pas de dire que la liste est vide.
    pub fn show_empty(&self) -> bool {
        !self.browser.is_busy.get() && self.is_list_empty()
    }

    /// Le noeud courant a des elements, mais la pastille de type ou le filtre rapide les ecarte tous : la liste le dit au lieu de pretendre le dossier vide.
    pub fn is_emptied_by_filter(&self) -> bool {
        !self.browser.is_disabled_view()
            && !self.has_search()
            && !self.browser.active_filter_label().is_empty()
            && self.browser.selected_node.get().is_some_and(|node| node.count.get() > 0)
    }

    pub fn empty_title(&self) -> String {
        if self.browser.is_disabled_view() {
            "Plus aucune fiche hors diffusion".to_owned()
        } else if self.has_search() {
            self.browser.search_text.with(|text| format!("Rien pour « {} »", text.trim()))
        } else if self.is_emptied_by_filter() {
            "Rien avec ce filtre".to_owned()
        } else {
            "Aucun élément ici".to_owned()
        }
    }

    pub fn empty_message(&self) -> String {
        if self.browser.is_disabled_view() {
            return "Les fiches hors diffusion (anciennes mises à la corbeille, migration) apparaissent ici. Supprimer, c'est désormais définitif : il n'y a plus de corbeille.".to_owned();
        }
        if self.has_search() {
            return format!(
                "Vérifiez l'orthographe, retirez un filtre ou cherchez dans « Tout » ({} efface la recherche).",
                display("Escape")
            );
        }
        match self.browser.selected_node.get().filter(|_| self.is_emptied_by_filter()) {
            Some(node) => format!(
                "« {} » compte {} élément{}, mais aucun avec le filtre « {} ».",
                node.display_label(),
                node.count_text(),
                if node.count.get() > 1 { "s" } else { "" },
                self.browser.active_filter_label()
            ),
            None => {
                "Cette catégorie ne contient rien de diffusable. Glissez des fichiers depuis l'Explorateur pour les y ajouter.".to_owned()
            }
        }
    }

    pub fn has_imports(&self) -> bool {
        self.browser.imports.is_visible()
    }

    // ------------------------------------------------------------------ volet de droite

    pub fn is_detail_pane(&self) -> bool {
        self.side_pane.get() == LibrarySidePane::Detail
    }

    pub fn is_playlist_pane(&self) -> bool {
        self.side_pane.get() == LibrarySidePane::Playlist
    }

    pub fn show_playlist_pane(&self) -> bool {
        self.is_dragging_rows.get() || self.is_playlist_pane()
    }

    pub fn show_detail_pane(&self) -> bool {
        !self.show_playlist_pane()
    }

    /// Ou partiront des fichiers deposes ici.
    pub fn file_drop_text(&self) -> String {
        if !self.browser.can_upload() {
            return self.browser.upload_disabled_reason().to_owned();
        }
        match self.browser.target_category_name() {
            Some(name) => format!("Déposer pour ajouter dans « {name} »"),
            None => "Déposer : la catégorie se choisit ensuite dans la bande AJOUTS".to_owned(),
        }
    }

    pub fn upcoming_summary(&self) -> String {
        let mut text = match self.air.queued_count.get() {
            0 => "rien à venir".to_owned(),
            count => format!("{count} à venir"),
        };
        self.air.playlist_end_text.with(|end| {
            if !end.is_empty() {
                text.push_str(&format!(" · fin {end}"));
            }
        });
        text
    }

    fn on_tick(&self, tick: &Tick) {
        let second = tick.now.and_utc().timestamp();
        if self.last_second.replace(second) != second && self.base.is_active.get() && self.show_playlist_pane() {
            self.refresh_upcoming();
        }
    }

    /// Recopie les lignes visibles du volet (a l'antenne et en attente) ; garde l'ordre de la playlist.
    pub fn refresh_upcoming(&self) {
        let mut rows = self.air.playlist.to_vec();
        rows.retain(|item| item.status.get() != ItemStatus::Played);
        if rows != self.upcoming.to_vec() {
            self.upcoming.replace_all(rows);
        }
    }

    /// Index de depot dans la playlist : avant `before`, ou a la fin ; `None` si la position est refusee (deja jouee).
    pub fn drop_index_before(&self, before: Option<&Rc<PlaylistItemViewModel>>) -> Option<i32> {
        let index = match before {
            Some(before) => self.air.playlist.index_of(before)?,
            None => self.air.playlist.len(),
        };
        Some(self.air.drop_index_for_media(index as i32)).filter(|index| *index >= 0)
    }

    /// Depot des lignes de la mediatheque dans la playlist, dans l'ordre affiche ; les fichiers manquants et les fiches hors diffusion ne se programment pas. Rend
    /// le nombre de lignes inserees.
    pub async fn drop_at(&self, rows: &[Row], before: Option<&Rc<PlaylistItemViewModel>>) -> usize {
        let playable = rows.iter().filter(|row| !row.is_missing() && !row.is_disabled());
        let playable: Vec<i64> = playable.map(|row| row.id()).collect();
        let Some(index) = self.drop_index_before(before) else {
            self.air
                .last_info
                .set("Dépôt impossible : on ne programme pas avant ce qui est déjà à l'antenne");
            return 0;
        };
        if playable.is_empty() {
            self.air.last_info.set(if rows.is_empty() {
                ""
            } else {
                "Dépôt impossible : fichier manquant ou fiche hors diffusion"
            });
            return 0;
        }
        let inserted = self.air.drop_media_range(&playable, index).await;
        self.refresh_upcoming();
        inserted
    }

    /// Depot sur « En suivant » / « En fin » : la selection part comme avec Entrée / Maj+Entrée.
    pub fn drop_on_zone(&self, rows: &[Row], at_end: bool) {
        if !rows.is_empty() && rows != self.browser.selected_rows() {
            self.browser.set_selected_rows(rows);
        }
        press(if at_end {
            &self.browser.insert_end_command
        } else {
            &self.browser.insert_next_command
        });
    }

    /// Lignes deplacables : le glisser part de la selection ; une ligne hors selection part seule.
    pub fn drag_rows(&self, pressed: &Row) -> Vec<Row> {
        let selected = self.browser.selected_rows();
        if selected.len() > 1 && selected.contains(pressed) {
            selected
        } else {
            vec![pressed.clone()]
        }
    }

    // ------------------------------------------------------------------ ranger : deposer sur l'arbre, « Déplacer vers… », dossiers

    /// La phrase du bas de l'arbre remplace les cases pendant un glisser de lignes ou de dossier.
    pub fn shows_drop_hint(&self) -> bool {
        self.is_dragging_rows.get() || self.is_dragging_folder.get()
    }

    /// La touche qui fait « ajouter aussi » pendant un glisser, nommee comme sur le clavier du poste.
    pub fn also_modifier_text() -> &'static str {
        if is_macos() { "Option" } else { "Ctrl" }
    }

    pub fn default_drop_hint(&self) -> String {
        if !self.browser.can_move() {
            return format!(
                "{} ; le dépôt dans la playlist reste possible, et sur un cart en passant par Cartoucheur sur le rail.",
                self.browser.move_disabled_reason()
            );
        }
        let also = if self.browser.can_also_add() {
            format!(" ({} enfoncé : elle s'ajoute)", Self::also_modifier_text())
        } else {
            String::new()
        };
        format!(
            "Sur une catégorie : elle remplace la précédente{also}. Sur un dossier : il s'ajoute. Le fichier ne bouge pas. Pour un cart : passez par Cartoucheur sur le rail."
        )
    }

    /// Survol de l'arbre pendant un glisser : vrai si le depot est possible ; un dossier replie se deplie apres un instant. `also` : touche de modification
    /// enfoncee, la categorie s'ajoute a celles du titre au lieu de remplacer.
    pub fn preview_drop_on_node(&self, rows: &[Row], node: Option<&Rc<MediaNodeViewModel>>, now: DateTime, also: bool) -> bool {
        self.browser.drop_hover(node, now);
        let Some(target) = node.and_then(|node| target_of(node)) else {
            self.drop_hint.set(self.default_drop_hint());
            return false;
        };
        let is_also = also && !target.is_folder;
        let refusal = if is_also {
            self.browser.also_add_refusal(rows, Some(&target))
        } else {
            self.browser.move_refusal(rows, Some(&target))
        };
        let is_possible = refusal.is_none();
        self.drop_hint.set(match refusal {
            Some(refusal) => refusal,
            None if is_also => self.browser.also_add_preview(rows, &target),
            None => self.browser.move_preview(rows, &target),
        });
        is_possible
    }

    /// Lignes deposees sur un noeud de l'arbre. Sans categories secondaires (serveur ancien, droit), « ajouter aussi » ecrit son refus, jamais un deplacement a la
    /// place.
    pub async fn drop_on_node(&self, rows: &[Row], node: &MediaNodeViewModel, also: bool) -> bool {
        match target_of(node) {
            None => false,
            Some(target) if also && !target.is_folder => self.browser.also_add_rows(rows, &target).await,
            Some(target) => self.browser.move_rows(rows, &target).await,
        }
    }

    fn folder_node(&self, folder_id: i32) -> Option<Rc<MediaNodeViewModel>> {
        self.browser
            .nodes
            .with(|nodes| nodes.iter().find(|node| node.dto().folder_id == Some(folder_id)).cloned())
    }

    /// Survol de l'arbre en glissant un dossier : vrai si le depot est possible ; la phrase dit ce qu'il ferait, ou pourquoi non.
    pub fn preview_folder_drop(&self, folder_id: i32, node: Option<&Rc<MediaNodeViewModel>>) -> bool {
        let Some(folder) = self.folder_node(folder_id) else {
            self.drop_hint.set("");
            return false;
        };
        let refusal = self.browser.folder_move_refusal(&folder, node);
        let is_possible = refusal.is_none();
        let preview = || node.map(|node| self.browser.folder_move_preview(&folder, node)).unwrap_or_default();
        self.drop_hint.set(refusal.unwrap_or_else(preview));
        is_possible
    }

    /// Dossier depose sur un noeud de l'arbre : un dossier (il y entre) ou « Dossiers » (a la racine).
    pub async fn drop_folder_on_node(&self, folder_id: i32, node: &Rc<MediaNodeViewModel>) -> bool {
        match self.folder_node(folder_id) {
            Some(folder) => self.browser.move_folder(&folder, node).await,
            None => false,
        }
    }

    pub fn is_move_picker_open(&self) -> bool {
        self.move_picker.with(Option::is_some)
    }

    fn open_rows_picker(&self, gesture: impl Fn(Vec<Row>) -> MoveGesture) {
        let rows = self.browser.target_rows();
        if !rows.is_empty() {
            self.open_move_picker(gesture(rows));
        }
    }

    fn open_move_picker(&self, gesture: MoveGesture) {
        let this = self.this.clone();
        let close = move || {
            if let Some(screen) = this.upgrade() {
                screen.move_picker.set(None);
            }
        };
        self.move_picker
            .set(Some(MoveTargetPickerViewModel::new(self.browser.clone(), gesture, close)));
        self.focus_move_picker_requested.raise(&());
    }

    // ------------------------------------------------------------------ ajout de fichiers

    pub fn can_pick_files(&self) -> bool {
        self.browser.can_upload() && self.files.is_some()
    }

    async fn add_files(&self) {
        let Some(files) = &self.files else { return };
        let patterns = MediaImportQueue::AUDIO_EXTENSIONS.map(|extension| format!("*{extension}"));
        let patterns = patterns.each_ref().map(String::as_str);
        let picked = files.pick_files("Ajouter des fichiers à la médiathèque", &patterns).await;
        if let Some(picked) = picked.filter(|picked| !picked.is_empty()) {
            self.browser.enqueue_files(picked, None).await;
        }
    }

    async fn add_folder(&self) {
        let Some(files) = &self.files else { return };
        let picked = files
            .pick_folder("Ajouter un dossier à la médiathèque (sous-dossiers compris)", None)
            .await;
        if let Some(folder) = picked.filter(|folder| !folder.as_os_str().is_empty()) {
            self.browser.enqueue_files(vec![folder], None).await;
        }
    }

    /// Fichiers ou dossiers deposes depuis le systeme, sur la liste (categorie courante) ou sur un noeud de l'arbre. Rend le nombre de fichiers retenus.
    pub async fn drop_files(&self, paths: Vec<PathBuf>, node: Option<&MediaNodeViewModel>) -> usize {
        self.is_dragging_files.set(false);
        self.browser.enqueue_files(paths, node).await
    }
}

impl Screen for MediaLibraryScreenViewModel {
    fn base(&self) -> &ScreenViewModel {
        &self.base
    }

    fn antenna_keys_active(&self) -> bool {
        false
    }

    /// La fiche demandee depuis le volet Médiathèque du LOG (double-clic, F2) s'ouvre ici.
    fn attached(&self, shell: &Rc<ShellViewModel>) {
        if let Some(programming) = shell.screen::<ProgrammingScreenViewModel>("programmation") {
            programming.media_sheet_requested.on(&self.this, |screen, id| {
                let id = *id;
                screen.run(|screen| async move { screen.open_sheet(id).await });
            });
        }
    }

    fn on_activated(&self) {
        // Retour sur l'ecran : la ligne et la categorie choisies sont la ou on les a laissees.
        let kept = self.kept.take();
        if let Some(kept) = kept {
            self.browser.restore_selection(&kept);
        }
        self.ensure_loaded();
        if self.is_library_stale.take() {
            self.run(|screen| async move { screen.browser.reload_silently().await });
        }
        if self.is_sheet_stale.take() {
            self.reload_sheet_silently();
        }
    }

    fn on_deactivated(&self) {
        self.kept.replace(Some(self.browser.keep_selection()));
        // La pre-ecoute de la mediatheque ne continue pas derriere un autre ecran.
        if self.browser.is_pfl_playing() {
            press(&self.browser.pfl_command);
        }
    }

    fn handle_key(&self, chord: &KeyChord, in_text_input: bool) -> bool {
        self.on_key(chord, in_text_input)
    }

    fn palette(&self) -> Vec<PaletteCommand> {
        const SECTION: &str = "Médiathèque";
        // Le geste part de l'ecran affiche.
        let here = |command: &Command| {
            let command = command.clone();
            Command::new(&self.this, move |screen: &Self| {
                screen.navigate_here();
                press(&command);
            })
        };
        let entry =
            |title: &str, icon, command: &Command| PaletteCommand::new(format!("Médiathèque : {title}"), SECTION, icon, here(command));
        let mut entries = vec![
            entry("ajouter des fichiers…", "Icon.file-plus", &self.add_files_command)
                .gesture(display("Ctrl+Shift+A"))
                .keywords("importer upload envoyer"),
            entry("ajouter un dossier…", "Icon.folder-plus", &self.add_folder_command).keywords("importer upload envoyer"),
            entry("actualiser", "Icon.refresh-cw", &self.browser.refresh_command)
                .gesture("F5")
                .keywords("recharger"),
            entry("déplacer vers…", "Icon.folder", &self.browser.move_to_command)
                .gesture("F6")
                .keywords("ranger catégorie dossier classer"),
            entry("nouveau dossier…", "Icon.folder-plus", &self.new_folder_command).keywords("créer dossier virtuel"),
        ];
        if self.can_manage_categories() {
            entries.push(entry("nouvelle catégorie…", "Icon.plus", &self.new_category_command).keywords("créer catégorie classer"));
        }
        entries.push(entry("voir la playlist à venir (dépôt)", "Icon.list-music", &self.show_playlist_command).keywords("glisser deposer"));
        for filter in &self.browser.quick_filters {
            let icon = if filter.key == "trash" { "Icon.trash-2" } else { "Icon.filter" };
            let shown = Rc::downgrade(filter);
            let show = Command::new(&self.this, move |screen: &Self| {
                screen.navigate_here();
                if let Some(filter) = shown.upgrade().filter(|filter| !filter.is_selected.get()) {
                    screen.browser.toggle_quick_filter_command.execute(&filter.to_value());
                }
            });
            entries
                .push(PaletteCommand::new(format!("Médiathèque : filtre « {} »", filter.label), SECTION, icon, show).keywords(filter.hint));
        }
        entries
    }
}

impl MediaLibraryScreenViewModel {
    fn navigate_here(&self) {
        if let Some(shell) = self.shell.upgrade() {
            shell.navigate(self.base.key);
        }
    }
}
