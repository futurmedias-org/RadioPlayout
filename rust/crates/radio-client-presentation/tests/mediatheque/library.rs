//! L'ecran Médiathèque de la demonstration, ouvert dans la coquille, et les gestes des tests.

use std::{rc::Rc, sync::Arc};

use radio_client_core::media_store::MediaStore;
use radio_client_presentation::{
    library::MediaLibraryScreenViewModel,
    services::{MediaBrowserSettings, demo_media_store::DemoMediaStore},
    shell::{DialogRequestViewModel, ScreenModules},
    shortcuts::shortcut_catalog,
    view_models::{MediaBrowserViewModel, MediaDetailViewModel, MediaNodeViewModel, MediaRowViewModel},
};
use radio_contracts::{MediaCategoryMembershipRequest, MediaDetailDto, UserRole};
use radio_ui::{model::Command, value::Value};

use crate::{
    harness::{DemoPost, PostOptions, settle, wait, wait_until},
    support::find,
};

pub const KEY: &str = "mediatheque";

pub type Row = Rc<MediaRowViewModel>;
pub type Node = Rc<MediaNodeViewModel>;

/// La mediatheque a la place de l'ecran « bientot », reglages neufs.
pub fn screens() -> ScreenModules {
    ScreenModules::default().with(KEY, |site| {
        let settings = MediaBrowserSettings::load(site.data_dir.join("media-browser.json"));
        MediaLibraryScreenViewModel::new(site, Rc::new(settings))
    })
}

pub struct Library {
    pub post: DemoPost,
    pub lib: Rc<MediaLibraryScreenViewModel>,
    pub browser: Rc<MediaBrowserViewModel>,
    pub store: Arc<DemoMediaStore>,
}

/// Le magasin de la session de demonstration.
fn demo_store(post: &DemoPost) -> Arc<DemoMediaStore> {
    assert!(post.session.is_demo);
    let store = Arc::into_raw(post.session.media.clone());
    // SAFETY: `demo_station_factory::create` range toujours un `DemoMediaStore` dans la session de demonstration.
    unsafe { Arc::from_raw(store.cast()) }
}

impl Library {
    pub fn new() -> Self {
        Self::open(PostOptions::default(), |_| {})
    }

    pub fn of_role(role: UserRole) -> Self {
        let options = PostOptions {
            role: Some(role),
            ..PostOptions::default()
        };
        Self::open(options, |_| {})
    }

    /// Le magasin est retouche avant que l'ecran ne le lise.
    pub fn with_store(prepare: impl FnOnce(&DemoMediaStore)) -> Self {
        Self::open(PostOptions::default(), prepare)
    }

    pub fn open(options: PostOptions, prepare: impl FnOnce(&DemoMediaStore)) -> Self {
        let post = DemoPost::open(PostOptions {
            screens: screens(),
            ..options
        });
        let store = demo_store(&post);
        prepare(&store);
        let lib: Rc<MediaLibraryScreenViewModel> = post.shell.screen(KEY).unwrap();
        let library = Self {
            browser: lib.browser.clone(),
            lib,
            store,
            post,
        };
        library.post.shell.navigate(KEY);
        wait_until("la premiere lecture", || !library.browser.nodes.is_empty());
        library.rest();
        library
    }

    /// Le navigateur a tout lu, et l'horloge a tourne.
    #[track_caller]
    pub fn rest(&self) {
        self.post.tick(6);
        wait_until("la fin de la lecture", || !self.browser.is_busy.get());
        settle();
        self.post.tick(1);
    }

    /// Le noeud d'une categorie, ou d'une vue de l'arbre, par son nom affiche.
    #[track_caller]
    pub fn node(&self, label: &str) -> Node {
        let named = |node: &Node| node.display_label() == label;
        let category = self
            .browser
            .nodes
            .to_vec()
            .into_iter()
            .find(|node| node.is_category() && named(node));
        category.unwrap_or_else(|| find(&self.browser.nodes, named))
    }

    #[track_caller]
    pub fn folder(&self, label: &str) -> Node {
        find(&self.browser.nodes, |node| node.is_folder() && node.display_label() == label)
    }

    pub fn has_node(&self, label: &str) -> bool {
        self.browser.nodes.to_vec().iter().any(|node| node.display_label() == label)
    }

    /// Noms affiches dans l'arbre, dans l'ordre.
    pub fn shown(&self) -> Vec<String> {
        let nodes = self.browser.visible_nodes.to_vec();
        nodes.iter().map(|node| node.display_label().to_owned()).collect()
    }

    pub fn is_shown(&self, label: &str) -> bool {
        self.shown().iter().any(|shown| shown == label)
    }

    #[track_caller]
    pub fn select(&self, node: &Node) {
        self.browser.selected_node.set(node.clone());
        self.rest();
    }

    #[track_caller]
    pub fn select_named(&self, label: &str) {
        self.select(&self.node(label));
    }

    /// La premiere ligne de cet artiste.
    #[track_caller]
    pub fn row_of(&self, artist: &str) -> Row {
        find(&self.browser.items, |row| row.artist() == artist)
    }

    pub fn has_row(&self, id: i64) -> bool {
        self.browser.items.to_vec().iter().any(|row| row.id() == id)
    }

    /// Les premieres lignes dont le fichier est la.
    pub fn first_rows(&self, count: usize) -> Vec<Row> {
        let rows = self.browser.items.to_vec().into_iter();
        rows.filter(|row| !row.is_missing()).take(count).collect()
    }

    pub fn select_rows(&self, rows: &[Row]) {
        self.browser.selected_item.set(rows.first().cloned());
        self.browser.set_selected_rows(rows);
    }

    /// La fiche d'un element dans le magasin.
    pub fn detail(&self, id: i64) -> Option<MediaDetailDto> {
        let store = self.store.clone();
        wait(async move { store.detail(id).await }).unwrap()
    }

    /// Une touche hors d'un champ, puis l'effet : vrai si l'ecran l'a prise.
    #[track_caller]
    pub fn press(&self, gesture: &str) -> bool {
        self.key(gesture, false)
    }

    /// Une touche dans un champ de saisie.
    #[track_caller]
    pub fn type_key(&self, gesture: &str) -> bool {
        self.key(gesture, true)
    }

    fn key(&self, gesture: &str, in_text_input: bool) -> bool {
        let chord = shortcut_catalog::parse_keys(gesture).unwrap();
        let taken = self.post.shell.current_screen().unwrap().handle_key(&chord, in_text_input);
        self.post.tick(2);
        settle();
        taken
    }

    /// Lance une action qui va poser une question ; elle continue.
    pub fn begin(&self, command: &Command) -> bool {
        let started = command.execute(&Value::Null);
        self.post.tick(1);
        started
    }

    /// Lance l'action, repond a sa question, attend la fin. Rend la question.
    #[track_caller]
    pub fn run_answering(&self, command: &Command, confirm: bool) -> String {
        assert!(self.begin(command), "action grisee");
        let question = self.post.answer(confirm);
        wait_until("la fin de l'action", || !command.is_running());
        self.rest();
        question
    }

    /// La fiche ouverte et lue.
    #[track_caller]
    pub fn sheet(&self) -> Rc<MediaDetailViewModel> {
        let sheet = self.lib.sheet.get().expect("la fiche est fermee");
        wait_until("la fiche", || sheet.is_loaded.get());
        settle();
        sheet
    }

    #[track_caller]
    pub fn open_sheet(&self, id: i64) -> Rc<MediaDetailViewModel> {
        let lib = self.lib.clone();
        wait(async move { lib.open_sheet(id).await });
        self.sheet()
    }

    /// Ce titre va aussi dans cette categorie, comme depuis un autre poste.
    #[track_caller]
    pub fn also_in(&self, id: i64, category_id: i32) {
        let request = MediaCategoryMembershipRequest {
            ids: vec![id],
            category_id,
            ..MediaCategoryMembershipRequest::default()
        };
        let store = self.store.clone();
        wait(async move { store.set_secondary_category(&request).await }).unwrap();
    }

    /// Les categories secondaires du titre dans le magasin.
    pub fn secondary_of(&self, id: i64) -> Vec<i32> {
        self.detail(id).unwrap().secondary_category_ids.unwrap_or_default()
    }

    /// Un titre de cette categorie, range aussi dans `secondary`, et sa fiche ouverte.
    #[track_caller]
    pub fn sheet_from(&self, category: &str, secondary: &[i32]) -> (Rc<MediaDetailViewModel>, i64) {
        self.select_named(category);
        let id = self.first_rows(1)[0].id();
        for category_id in secondary {
            self.also_in(id, *category_id);
        }
        self.browser.refresh_command.execute(&Value::Null);
        self.rest();
        (self.open_sheet(id), id)
    }

    pub fn close_sheet(&self) -> bool {
        let lib = self.lib.clone();
        wait(async move { lib.close_sheet().await })
    }

    #[track_caller]
    pub fn drop_on(&self, rows: &[Row], node: &Node) -> bool {
        self.drop_with(rows, node, false)
    }

    #[track_caller]
    pub fn drop_with(&self, rows: &[Row], node: &Node, also: bool) -> bool {
        let (lib, rows, node) = (self.lib.clone(), rows.to_vec(), node.clone());
        let done = wait(async move { lib.drop_on_node(&rows, &node, also).await });
        self.rest();
        done
    }

    pub fn status(&self) -> String {
        self.browser.status.get()
    }

    pub fn notice(&self) -> String {
        self.browser.move_notice.get()
    }

    /// Le dialogue affiche.
    #[track_caller]
    pub fn dialog(&self) -> Rc<DialogRequestViewModel> {
        wait_until("un dialogue", || self.post.dialogs.current.get().is_some());
        self.post.dialogs.current.get().unwrap()
    }

    pub fn is_asking(&self) -> bool {
        self.post.dialogs.current.get().is_some()
    }
}
