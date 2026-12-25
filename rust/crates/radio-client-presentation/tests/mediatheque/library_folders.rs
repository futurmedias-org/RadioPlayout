//! Creer un sous-dossier ; deplacer un dossier virtuel dans un autre, ou a la racine (contrat 1.36) : glisser dans l'arbre, « Déplacer le dossier vers… », refus, serveur trop ancien.

use std::{
    rc::Rc,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use radio_client_core::{ApiError, Error, Result, media_store::MediaStore};
use radio_client_presentation::{
    services::demo_media_store::DemoMediaStore,
    view_models::{MediaBrowserViewModel, MediaMoveTarget},
};
use radio_contracts::{
    CategoryDto, MediaDetailDto, MediaHistoryDto, MediaPageDto, MediaQueryDto, MediaTreeDto, MediaUpdateRequest, VirtualFolderDto,
    VirtualFolderMoveResultDto,
};

use crate::{
    api_server::{ApiServer, ok, refusal, served},
    harness::{PostOptions, wait, wait_until},
    library::{Library, Node},
    support::{browser, can, done, find, rest, run},
};

const WEEK: &str = "Sélection semaine";
const SUMMER: &str = "Été 2026";

/// « Sélection semaine » › « Rock » › « Années 80 », et « Été 2026 » a la racine.
fn with_subfolders() -> Library {
    let l = Library::new();
    let store = l.store.clone();
    wait(async move {
        let rock = store.create_folder("Rock", Some(1)).await.unwrap();
        store.create_folder("Années 80", Some(rock.id)).await.unwrap();
    });
    reread(&l);
    l
}

fn reread(l: &Library) {
    let vm = l.browser.clone();
    assert!(done!(vm.refresh_tree()));
    l.rest();
}

fn root(l: &Library) -> Node {
    find(&l.browser.nodes, |node| node.key() == "folders")
}

fn id(folder: &Node) -> i32 {
    folder.dto().folder_id.unwrap()
}

fn preview(l: &Library, folder: &Node, node: &Node) -> bool {
    l.lib.preview_folder_drop(id(folder), Some(node))
}

fn drop_folder(l: &Library, folder: &Node, node: &Node) -> bool {
    let (lib, node, folder) = (l.lib.clone(), node.clone(), id(folder));
    let moved = wait(async move { lib.drop_folder_on_node(folder, &node).await });
    l.rest();
    moved
}

fn hint(l: &Library) -> String {
    l.lib.drop_hint.get()
}

#[test]
fn a_folder_dropped_on_another_folder_goes_into_it_with_its_subfolders() {
    let l = with_subfolders();
    let (rock, summer) = (l.folder("Rock"), l.folder(SUMMER));
    assert!(preview(&l, &rock, &summer));
    for part in ["« Rock »", "« Été 2026 »", "sous-dossiers"] {
        assert!(hint(&l).contains(part), "{}", hint(&l));
    }
    assert!(drop_folder(&l, &rock, &summer));

    assert_eq!(l.folder("Rock").parent().unwrap().display_label(), SUMMER);
    assert_eq!(
        l.folder("Années 80").path_label(),
        "Été 2026 › Rock › Années 80",
        "le sous-dossier suit"
    );
    assert!(!l.browser.has_error.get());
    assert!(l.status().contains("déplacé") && l.status().contains("« Été 2026 »"));
    let folders = l.store.folders();
    let eighties = folders.iter().find(|folder| folder.name == "Années 80").unwrap();
    assert_eq!(eighties.path, "/Été 2026/Rock/Années 80");
}

/// La part du modele : le geste recu par la vue passe par ces deux appels.
#[test]
fn the_drag_and_drop_gesture_in_the_tree_moves_the_folder_and_says_what_it_does() {
    let l = with_subfolders();
    l.lib.is_dragging_folder.set(true);
    assert!(l.lib.shows_drop_hint());
    assert!(preview(&l, &l.folder("Rock"), &root(&l)));
    assert!(hint(&l).contains("la racine des dossiers"));
    l.lib.is_dragging_folder.set(false);
    assert!(drop_folder(&l, &l.folder("Rock"), &root(&l)));
    assert_eq!(
        l.folder("Rock").parent().unwrap().key(),
        "folders",
        "depose sur « Dossiers » : a la racine"
    );
}

#[test]
fn a_folder_does_not_go_into_itself_into_a_subfolder_nor_onto_a_category() {
    let l = with_subfolders();
    let week = l.folder(WEEK);
    assert!(!preview(&l, &week, &l.folder("Années 80")));
    assert!(hint(&l).contains("ne peut pas aller dans lui-même"));
    assert!(!preview(&l, &week, &week));
    assert!(!preview(&l, &week, &l.node("Gold")));
    assert!(hint(&l).contains("sur « Dossiers »"));
    assert!(!preview(&l, &week, &root(&l)), "deja a la racine");
    assert!(hint(&l).contains("déjà"));

    assert!(!drop_folder(&l, &week, &l.folder("Années 80")));
    assert!(l.browser.has_error.get());
    assert_eq!(l.folder(WEEK).parent().unwrap().key(), "folders", "rien n'a bouge");
}

#[test]
fn a_name_already_taken_in_the_destination_is_refused_before_the_gesture() {
    let l = Library::new();
    let store = l.store.clone();
    wait(async move { store.create_folder(SUMMER, Some(1)).await }).unwrap();
    reread(&l);
    let is_inner = |node: &Node| node.is_folder() && node.display_label() == SUMMER && node.parent().unwrap().is_folder();
    let inner = find(&l.browser.nodes, is_inner);
    assert!(!preview(&l, &inner, &root(&l)));
    assert!(hint(&l).contains("existe déjà dans la racine des dossiers"), "{}", hint(&l));
}

#[test]
fn move_folder_to_opens_the_picker_with_the_root_and_the_other_folders_only() {
    let l = with_subfolders();
    l.select(&l.folder("Rock"));
    assert!(l.browser.shows_folder_move());
    assert!(!l.browser.has_folder_move_reason());
    assert_eq!(l.browser.move_folder_label(), "Déplacer le dossier « Rock » vers…");
    assert!(run(&l.lib.move_folder_to_command));

    let picker = l.lib.move_picker.get().unwrap();
    assert_eq!(picker.title(), "Déplacer le dossier « Rock » vers…");
    assert!(!picker.shows_new_folder());
    let labels: Vec<_> = picker.targets.to_vec().iter().map(|target| target.label.clone()).collect();
    assert_eq!(labels, ["Dossiers (racine)", SUMMER, WEEK], "ni lui-meme ni ses sous-dossiers");
    let current = find(&picker.targets, |target| target.label == WEEK);
    assert!(current.is_current, "son dossier actuel est marque ICI");
    picker.selected.set(current);
    assert!(!picker.can_confirm());
    picker
        .selected
        .set(find(&picker.targets, |target| target.label == "Dossiers (racine)"));
    assert!(picker.preview().contains("la racine des dossiers"));
    assert_eq!(picker.confirm_label(), "Déplacer le dossier");
    assert!(run(&picker.confirm_command));
    l.rest();

    assert!(!l.lib.is_move_picker_open());
    assert_eq!(l.folder("Rock").parent().unwrap().key(), "folders");
    assert_eq!(
        l.browser.selected_node.get().unwrap().display_label(),
        "Rock",
        "le dossier deplace reste choisi"
    );
}

#[test]
fn against_a_server_older_than_1_36_the_gesture_is_greyed_and_says_why() {
    let l = Library::with_store(|store| store.configure(|options| options.knows_folder_move = false));
    l.select(&l.folder(SUMMER));
    assert!(l.browser.shows_folder_move(), "le geste se montre, grise");
    assert!(!can(&l.lib.move_folder_to_command));
    assert!(l.browser.has_folder_move_reason());
    let reason = l.browser.folder_move_reason();
    assert!(reason.contains("trop ancien") && reason.contains("1.36"));
    assert!(!preview(&l, &l.folder(SUMMER), &l.folder(WEEK)));
    assert!(hint(&l).contains("trop ancien"));
    let folders = l.store.folders();
    assert_eq!(folders.iter().find(|folder| folder.name == SUMMER).unwrap().parent_id, None);
}

#[test]
fn the_api_store_sends_the_move_only_to_a_1_36_server_and_keeps_its_refusals() {
    let server = ApiServer::new("1.36", |ask| {
        let moved = VirtualFolderMoveResultDto {
            applied: true,
            folder: Some(VirtualFolderDto {
                id: 7,
                station_id: 1,
                parent_id: Some(3),
                name: "Rock".to_owned(),
                path: "/Été/Rock".to_owned(),
            }),
            ..VirtualFolderMoveResultDto::default()
        };
        (ask.method == "POST" && ask.path == "/api/stations/RADIO/media/folders/7/move").then(|| ok(&moved))?
    });
    let store = server.store();
    assert!(store.can_move_folders());
    let send = || {
        let store = store.clone();
        served(async move { store.move_folder(7, Some(3), false).await })
    };
    assert_eq!(send().unwrap().folder.unwrap().path, "/Été/Rock");
    assert!(server.requests().last().unwrap().body.contains("\"parentId\":3"));

    *server.respond.lock().unwrap() = Box::new(|_| refusal(409, "opération refusée", "Le dossier « Rock » existe déjà dans « Été »."));
    let refused = send().unwrap_err();
    assert!(refused.api().is_some() && refused.to_string().contains("existe déjà"));
    // Route absente : 404 sans corps.
    *server.respond.lock().unwrap() = Box::new(|_| None);
    let refused = send().unwrap_err();
    assert!(matches!(refused, Error::NotSupported(_)) && refused.to_string().contains("1.36"));
}

#[test]
fn an_older_server_is_never_asked() {
    let server = ApiServer::new("1.35", |_| None);
    let store = server.store();
    assert!(store.can_move_media());
    assert!(!store.can_move_folders());
    let refused = served(async move { store.move_folder(7, None, false).await }).unwrap_err();
    assert!(refused.to_string().contains("trop ancien"));
    assert!(
        server.requests().is_empty(),
        "rien n'est envoye a un serveur qui ne connait pas la route"
    );
}

// ------------------------------------------------------------------ creer dans un dossier

fn create(l: &Library, name: &str) {
    run(&l.lib.new_folder_command);
    l.lib.folder_name.set(name);
    assert!(run(&l.lib.create_folder_command));
    l.rest();
}

#[test]
fn new_folder_is_created_inside_the_selected_folder() {
    let l = Library::new();
    let parent = l.folder(WEEK);
    l.select(&parent);
    run(&l.lib.new_folder_command);
    assert_eq!(
        l.lib.folder_prompt_title(),
        "Nouveau dossier dans « Sélection semaine »",
        "la fenetre dit ou le dossier se cree"
    );
    l.lib.folder_name.set("Rock");
    assert!(run(&l.lib.create_folder_command));
    l.rest();

    assert!(!l.lib.is_folder_prompt_open.get());
    let child = l.folder("Rock");
    assert_eq!(
        child.dto().parent_key.as_deref(),
        Some(parent.key()),
        "un sous-dossier du dossier selectionne"
    );
    assert_eq!(child.parent().unwrap().key(), parent.key());
    assert_eq!(child.path_label(), "Sélection semaine › Rock");
    assert!(l.is_shown("Rock"), "le sous-dossier se voit sous son parent");
    assert!(l.status().contains("« Rock »") && l.status().contains("« Sélection semaine »"));
    let folders = l.store.folders();
    let rock = folders.iter().find(|folder| folder.name == "Rock").unwrap();
    assert_eq!(rock.parent_id, parent.dto().folder_id);
    assert_eq!(rock.path, "/Sélection semaine/Rock");
}

#[test]
fn without_a_selected_folder_the_folder_is_created_at_the_root() {
    let l = Library::new();
    l.select_named("Gold");
    run(&l.lib.new_folder_command);
    assert_eq!(l.lib.folder_prompt_title(), "Nouveau dossier");
    l.lib.folder_name.set("À la racine");
    assert!(run(&l.lib.create_folder_command));
    l.rest();
    let parent = l.folder("À la racine").dto().parent_key.clone();
    assert_eq!(
        parent.as_deref(),
        Some("folders"),
        "aucun dossier choisi : a la racine des dossiers"
    );
}

#[test]
fn the_parent_is_the_folder_selected_when_the_prompt_opened() {
    let l = Library::new();
    l.select(&l.folder(SUMMER));
    run(&l.lib.new_folder_command);
    // La selection change pendant la saisie.
    l.select(&l.folder(WEEK));
    l.lib.folder_name.set("Plage");
    assert!(run(&l.lib.create_folder_command));
    l.rest();
    let parent = l.folder("Plage").parent().unwrap();
    assert_eq!(parent.display_label(), SUMMER, "le dossier se cree la ou la fenetre l'a annonce");
}

#[test]
fn a_name_is_unique_within_its_parent_only() {
    let l = Library::new();
    l.select(&l.folder(WEEK));
    create(&l, SUMMER);
    assert!(
        !l.lib.is_folder_prompt_open.get(),
        "le meme nom qu'un dossier de la racine est permis dans un sous-dossier"
    );
    let named = l.browser.nodes.to_vec();
    assert_eq!(
        named
            .iter()
            .filter(|node| node.is_folder() && node.display_label() == SUMMER)
            .count(),
        2
    );

    l.select(&l.folder(WEEK));
    create(&l, "été 2026");
    assert!(
        l.lib.is_folder_prompt_open.get(),
        "deja pris dans ce dossier : la saisie reste ouverte"
    );
    assert!(l.status().contains("existe déjà"));
}

#[test]
fn the_demo_refuses_to_delete_a_folder_that_has_subfolders_like_the_server() {
    let l = Library::new();
    l.select(&l.folder(WEEK));
    create(&l, "Rock");
    l.select(&l.folder(WEEK));
    l.run_answering(&l.browser.delete_folder_command, true);
    assert!(l.browser.has_error.get());
    assert!(l.status().contains("sous-dossiers"));
    l.folder(WEEK);
}

const FOLDERS: &str = "/api/stations/RADIO/media/folders";

#[test]
fn the_api_store_sends_the_parent_to_the_server() {
    let server = ApiServer::new("1.35", |ask| {
        let folder = VirtualFolderDto {
            id: 9,
            station_id: 1,
            parent_id: Some(4),
            name: "Rock".to_owned(),
            path: "/Sélection/Rock".to_owned(),
        };
        (ask.method == "POST" && ask.path == FOLDERS).then(|| ok(&folder))?
    });
    let store = server.store();
    let create = |name: &'static str, parent: Option<i32>| {
        let store = store.clone();
        let folder = served(async move { store.create_folder(name, parent).await }).unwrap();
        (folder, server.asked("POST").pop().unwrap().body)
    };
    let (folder, body) = create("Rock", Some(4));
    assert_eq!(folder.parent_id, Some(4));
    assert!(body.contains("\"parentId\":4"));
    let (_, body) = create("A la racine", None);
    assert!(body.contains("\"parentId\":null"));
}

#[test]
fn a_server_refusal_of_the_parent_keeps_its_own_words() {
    let server = ApiServer::new("1.35", |ask| {
        (ask.path == FOLDERS).then(|| refusal(400, "Dossier n° 4 inconnu pour cette station.", ""))?
    });
    let store = server.store();
    let refused = served(async move { store.create_folder("Rock", Some(4)).await }).unwrap_err();
    assert!(refused.api().is_some() && refused.to_string().contains("Dossier n° 4 inconnu"));
}

/// Le serveur ne repond pas a la creation : le poste relit l'arbre et dit ce qui s'est vraiment passe, jamais « non créé » sans le savoir.
#[test]
fn without_an_answer_the_tree_is_reread_and_says_what_happened() {
    for created_anyway in [true, false] {
        let l = Library::new();
        let vm = browser_of(
            FakeFolderStore::new(
                &l,
                Behaviour::Silent {
                    moved_anyway: created_anyway,
                },
            ),
            &l,
        );
        let parent = MediaMoveTarget {
            is_folder: true,
            id: 1,
            name: WEEK.to_owned(),
        };
        let made = done!(vm.create_folder("Tardif", Some(&parent)));
        assert!(!vm.has_error.get(), "le serveur n'a rien refuse");
        let status = vm.status.get();
        assert!(!status.contains("non créé"));
        assert_eq!(made.is_some(), created_anyway);
        if created_anyway {
            assert!(status.contains("créé"));
            assert_eq!(folder(&vm, "Tardif").parent().unwrap().dto().folder_id, Some(1));
        } else {
            assert!(status.contains("n'apparaît pas encore") && status.contains("peut-être encore en cours"));
            assert!(!status.contains("n'a pas été créé"), "la demande peut encore aboutir au serveur");
        }
    }
}

// ------------------------------------------------------------------ reponse perdue, confirmation

fn browser_of(store: Arc<FakeFolderStore>, l: &Library) -> Rc<MediaBrowserViewModel> {
    let vm = browser(store, |options| {
        options.can_edit = true;
        options.can_classify = true;
        options.dialogs = Some(l.post.dialogs.clone());
    });
    done!(vm.initialize());
    rest(&vm);
    vm
}

fn folder(vm: &MediaBrowserViewModel, label: &str) -> Node {
    find(&vm.nodes, |node| node.is_folder() && node.display_label() == label)
}

/// Sans reponse, l'arbre relu dit ce qui s'est passe : deplace, ou pas ; jamais en erreur, jamais « non déplacé » sans le savoir.
#[test]
fn without_an_answer_the_tree_is_reread_and_says_whether_the_folder_moved() {
    for moved_anyway in [true, false] {
        let l = Library::new();
        let store = FakeFolderStore::new(&l, Behaviour::Silent { moved_anyway });
        let vm = browser_of(store, &l);
        let (summer, week) = (folder(&vm, SUMMER), folder(&vm, WEEK));
        assert_eq!(done!(vm.move_folder(&summer, &week)), moved_anyway);
        assert!(!vm.has_error.get(), "le serveur n'a rien refuse");
        let status = vm.status.get();
        assert!(!status.contains("non déplacé"));
        if moved_anyway {
            assert!(status.contains("déplacé dans « Sélection semaine »"));
        } else {
            assert!(status.contains("n'apparaît pas encore") && status.contains("peut-être encore en cours"));
            assert!(!status.contains("n'a pas été déplacé"), "la demande peut encore aboutir au serveur");
        }
        assert_eq!(folder(&vm, SUMMER).parent().unwrap().is_folder(), moved_anyway);
    }
}

fn move_and_answer(l: &Library, vm: &Rc<MediaBrowserViewModel>, confirm: bool) -> bool {
    let (summer, week) = (folder(vm, SUMMER), folder(vm, WEEK));
    let result = Rc::new(std::cell::Cell::new(None));
    let (stored, moving) = (result.clone(), vm.clone());
    radio_client_presentation::abstractions::start(async move {
        stored.set(Some(moving.move_folder(&summer, &week).await));
    });
    l.post.answer(confirm);
    wait_until("la reponse", || result.get().is_some());
    result.get().unwrap()
}

/// Le serveur demande confirmation (une horloge tire dans un dossier ancetre) : la question est posee, la reponse decide.
#[test]
fn when_the_server_asks_the_question_is_put_before_moving() {
    for confirm in [true, false] {
        let l = Library::new();
        let store = FakeFolderStore::new(&l, Behaviour::Asks);
        let vm = browser_of(store.clone(), &l);
        assert_eq!(move_and_answer(&l, &vm, confirm), confirm);
        let expected: &[bool] = if confirm { &[false, true] } else { &[false] };
        assert_eq!(
            store.calls(),
            expected,
            "une demande sans confirmation, puis la confirmee seulement sur oui"
        );
        assert!(!vm.has_error.get());
        let said = if confirm { "déplacé" } else { "laissé à sa place" };
        assert!(vm.status.get().contains(said));
    }
}

#[test]
fn a_confirmed_move_the_server_still_does_not_apply_is_never_said_moved() {
    let l = Library::open(PostOptions::default(), |_| {});
    let store = FakeFolderStore::new(&l, Behaviour::AsksAgain);
    let vm = browser_of(store.clone(), &l);
    assert!(!move_and_answer(&l, &vm, true), "le serveur n'a rien ecrit");
    assert_eq!(store.calls(), [false, true]);
    assert!(vm.has_error.get());
    let status = vm.status.get();
    assert!(status.contains("non déplacé") && !status.contains("déplacé dans"));
}

#[test]
fn the_demo_answers_an_unknown_folder_like_the_server() {
    let store = DemoMediaStore::new(&[], None);
    let refused = wait(async move { store.move_folder(999, None, false).await }).unwrap_err();
    assert!(refused.to_string().contains("Dossier n° 999 inconnu"));
}

#[derive(Clone, Copy, PartialEq)]
enum Behaviour {
    /// Pas de reponse ; le dossier a pu bouger quand meme.
    Silent {
        moved_anyway: bool,
    },
    Asks,
    AsksAgain,
}

/// Le magasin de demonstration, avec une creation ou un deplacement de dossier qui reste sans reponse, ou qui demande confirmation.
struct FakeFolderStore {
    inner: Arc<DemoMediaStore>,
    behaviour: Behaviour,
    calls: Mutex<Vec<bool>>,
}

impl FakeFolderStore {
    fn new(l: &Library, behaviour: Behaviour) -> Arc<Self> {
        Arc::new(Self {
            inner: l.store.clone(),
            behaviour,
            calls: Mutex::default(),
        })
    }

    fn calls(&self) -> Vec<bool> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait]
impl MediaStore for FakeFolderStore {
    fn can_move_media(&self) -> bool {
        true
    }

    fn can_move_folders(&self) -> bool {
        true
    }

    async fn move_folder(&self, folder_id: i32, parent_id: Option<i32>, confirmed: bool) -> Result<VirtualFolderMoveResultDto> {
        self.calls.lock().unwrap().push(confirmed);
        match self.behaviour {
            Behaviour::Silent { moved_anyway } => {
                if moved_anyway {
                    self.inner.move_folder(folder_id, parent_id, true).await?;
                }
                Err(ApiError::new(504, None, "délai dépassé").into())
            }
            Behaviour::Asks if confirmed => self.inner.move_folder(folder_id, parent_id, true).await,
            Behaviour::Asks | Behaviour::AsksAgain => Ok(VirtualFolderMoveResultDto {
                confirm_question: Some("Déplacer le dossier « Été 2026 » dans « Sélection semaine » ?".to_owned()),
                confirm_detail: Some("Ce que tire l'horloge MATIN change.".to_owned()),
                ..VirtualFolderMoveResultDto::default()
            }),
        }
    }

    async fn create_folder(&self, name: &str, parent_id: Option<i32>) -> Result<VirtualFolderDto> {
        let folder = match self.behaviour {
            Behaviour::Silent { moved_anyway: false } => None,
            _ => Some(self.inner.create_folder(name, parent_id).await?),
        };
        match (self.behaviour, folder) {
            (Behaviour::Asks | Behaviour::AsksAgain, Some(folder)) => Ok(folder),
            _ => Err(Error::Http("délai dépassé".to_owned())),
        }
    }

    async fn tree(&self) -> Result<MediaTreeDto> {
        self.inner.tree().await
    }

    async fn page(&self, query: &MediaQueryDto) -> Result<MediaPageDto> {
        self.inner.page(query).await
    }

    async fn detail(&self, media_item_id: i64) -> Result<Option<MediaDetailDto>> {
        self.inner.detail(media_item_id).await
    }

    async fn history(&self, media_item_id: i64, take: i32) -> Result<Option<MediaHistoryDto>> {
        self.inner.history(media_item_id, take).await
    }

    async fn update(&self, media_item_id: i64, request: &MediaUpdateRequest) -> Result<MediaDetailDto> {
        self.inner.update(media_item_id, request).await
    }

    async fn categories(&self) -> Result<Vec<CategoryDto>> {
        self.inner.categories().await
    }
}
