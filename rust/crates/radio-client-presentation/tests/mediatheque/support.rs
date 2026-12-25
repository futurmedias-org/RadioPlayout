//! Magasins de mediatheque en memoire et gestes des tests, comme `RecordingStore`, `ListStore` et `FlakyStore` du C#.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicI32, Ordering},
    },
};

use async_trait::async_trait;
use radio_audio::TimeSpan;
use radio_client_core::{Error, Result, media_store::MediaStore};
use radio_client_presentation::{
    abstractions::Answer,
    services::{ManualUiClock, PflPlayer, StubDialogService, answered, demo_media_store::DemoMediaStore},
    view_models::{
        MediaBrowserOptions, MediaBrowserViewModel, MediaDetailViewModel, MediaInsertTarget, MediaNodeViewModel, MediaRowViewModel,
        PlaylistItemViewModel,
    },
};
use radio_contracts::{
    CategoryDto, CuePointsDto, DateTime, ItemKind, MediaDetailDto, MediaHistoryDto, MediaItemDto, MediaPageDto, MediaQueryDto,
    MediaTreeDto, MediaTreeNodeDto, MediaUpdateRequest,
};
use radio_ui::{
    model::{Command, ObservableList, ToValue},
    value::Value,
};

use crate::harness::{settle, wait_until};

/// Attend la fin d'une methode d'un modele partage.
macro_rules! done {
    ($vm:ident.$($call:tt)+) => {{
        let shared = $vm.clone();
        $crate::harness::wait(async move { shared.$($call)+.await })
    }};
}
pub(crate) use done;

/// Fait l'action comme le bouton, jusqu'au bout : rien si elle est grisee.
#[track_caller]
pub fn run(command: &Command) -> bool {
    run_with(command, Value::Null)
}

#[track_caller]
pub fn run_with(command: &Command, parameter: impl ToValue) -> bool {
    let done = command.execute(&parameter.to_value());
    wait_until("la fin d'une action", || !command.is_running());
    done
}

pub fn can(command: &Command) -> bool {
    can_with(command, Value::Null)
}

pub fn can_with(command: &Command, parameter: impl ToValue) -> bool {
    command.can_execute(&parameter.to_value())
}

/// Le navigateur a fini de lire.
#[track_caller]
pub fn rest(vm: &MediaBrowserViewModel) {
    wait_until("la fin de la lecture", || !vm.is_busy.get());
    settle();
}

/// Element d'une liste observable, qui doit y etre.
#[track_caller]
pub fn find<T: Clone + 'static>(items: &ObservableList<T>, wanted: impl Fn(&T) -> bool) -> T {
    items
        .with(|items| items.iter().find(|item| wanted(item)).cloned())
        .expect("absent de la liste")
}

#[track_caller]
pub fn node(vm: &MediaBrowserViewModel, key: &str) -> Rc<MediaNodeViewModel> {
    find(&vm.nodes, |node| node.key() == key)
}

#[track_caller]
pub fn row(vm: &MediaBrowserViewModel, id: i64) -> Rc<MediaRowViewModel> {
    find(&vm.items, |row| row.id() == id)
}

pub fn visible(vm: &MediaBrowserViewModel) -> Vec<String> {
    vm.visible_nodes
        .with(|nodes| nodes.iter().map(|node| node.key().to_owned()).collect())
}

pub fn ids(vm: &MediaBrowserViewModel) -> Vec<i64> {
    vm.items.with(|rows| rows.iter().map(|row| row.id()).collect())
}

pub fn sorted_ids(vm: &MediaBrowserViewModel) -> Vec<i64> {
    let mut ids = ids(vm);
    ids.sort_unstable();
    ids
}

pub fn artists(vm: &MediaBrowserViewModel) -> Vec<String> {
    vm.items.with(|rows| rows.iter().map(|row| row.artist().to_owned()).collect())
}

pub fn titles(vm: &MediaBrowserViewModel) -> Vec<String> {
    vm.items.with(|rows| rows.iter().map(|row| row.title().to_owned()).collect())
}

/// Selectionne un noeud et attend sa liste.
#[track_caller]
pub fn select(vm: &MediaBrowserViewModel, key: &str) {
    vm.selected_node.set(node(vm, key));
    rest(vm);
}

#[track_caller]
pub fn toggle_filter(vm: &MediaBrowserViewModel, key: &str) {
    let filter = vm.quick_filter(key).expect("filtre rapide").clone();
    assert!(run_with(&vm.toggle_quick_filter_command, filter));
    rest(vm);
}

/// Avance l'horloge de l'interface par tours de 40 ms.
pub fn advance(clock: &ManualUiClock, turns: u32) {
    for _ in 0..turns {
        clock.advance(TimeSpan::from_millis(40));
    }
}

/// Les cles se suivent dans cet ordre, d'autres pouvant s'intercaler.
#[track_caller]
pub fn assert_in_order(keys: &[String], wanted: &[&str]) {
    let mut rest = keys.iter();
    for key in wanted {
        assert!(rest.any(|k| k == key), "{key} absent ou deplace : {keys:?}");
    }
}

pub fn browser(store: Arc<dyn MediaStore>, retouch: impl FnOnce(&mut MediaBrowserOptions)) -> Rc<MediaBrowserViewModel> {
    let mut options = MediaBrowserOptions::new(store, ManualUiClock::new());
    retouch(&mut options);
    let vm = MediaBrowserViewModel::new(options);
    done!(vm.initialize());
    vm
}

pub fn sheet(store: Arc<dyn MediaStore>, id: i64, can_edit: bool, dialogs: Option<&Rc<StubDialogService>>) -> Rc<MediaDetailViewModel> {
    let dialogs = dialogs.map(|dialogs| {
        let dialogs: Rc<dyn radio_client_presentation::services::DialogService> = dialogs.clone();
        dialogs
    });
    MediaDetailViewModel::new(store, id, can_edit, dialogs)
}

pub fn category(id: i32, code: &str, name: &str, kind: ItemKind, color: Option<&str>, parent_id: Option<i32>) -> CategoryDto {
    CategoryDto {
        id,
        station_id: 1,
        code: code.to_owned(),
        name: name.to_owned(),
        kind,
        color: color.map(str::to_owned),
        parent_id,
        ..CategoryDto::default()
    }
}

pub fn tree_node(key: &str, parent: Option<&str>, label: &str, count: usize) -> MediaTreeNodeDto {
    MediaTreeNodeDto {
        key: key.to_owned(),
        parent_key: parent.map(str::to_owned),
        label: label.to_owned(),
        count: count as i32,
        ..MediaTreeNodeDto::default()
    }
}

pub fn filter_node(key: &str, parent: Option<&str>, label: &str, count: usize, filter: &str) -> MediaTreeNodeDto {
    MediaTreeNodeDto {
        filter: Some(filter.to_owned()),
        ..tree_node(key, parent, label, count)
    }
}

/// La demonstration, dix lignes au plus par page, qui note les requetes et les enregistrements.
pub struct RecordingStore {
    pub inner: DemoMediaStore,
    queries: Mutex<Vec<MediaQueryDto>>,
    updates: Mutex<Vec<(i64, MediaUpdateRequest)>>,
}

impl RecordingStore {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: DemoMediaStore::new(&[], None),
            queries: Mutex::default(),
            updates: Mutex::default(),
        })
    }

    pub fn queries(&self) -> Vec<MediaQueryDto> {
        self.queries.lock().unwrap().clone()
    }

    pub fn updates(&self) -> Vec<(i64, MediaUpdateRequest)> {
        self.updates.lock().unwrap().clone()
    }
}

#[async_trait]
impl MediaStore for RecordingStore {
    async fn tree(&self) -> Result<MediaTreeDto> {
        self.inner.tree().await
    }

    async fn page(&self, query: &MediaQueryDto) -> Result<MediaPageDto> {
        self.queries.lock().unwrap().push(query.clone());
        let query = MediaQueryDto {
            take: query.take.min(10),
            ..query.clone()
        };
        self.inner.page(&query).await
    }

    async fn detail(&self, media_item_id: i64) -> Result<Option<MediaDetailDto>> {
        self.inner.detail(media_item_id).await
    }

    async fn history(&self, media_item_id: i64, take: i32) -> Result<Option<MediaHistoryDto>> {
        self.inner.history(media_item_id, take).await
    }

    async fn update(&self, media_item_id: i64, request: &MediaUpdateRequest) -> Result<MediaDetailDto> {
        self.updates.lock().unwrap().push((media_item_id, request.clone()));
        self.inner.update(media_item_id, request).await
    }

    async fn categories(&self) -> Result<Vec<CategoryDto>> {
        self.inner.categories().await
    }
}

/// Magasin a donnees maitrisees (fichiers manquants, non analyses, jamais diffuses, categorie Nouveautés) qui imite le filtrage du serveur.
#[derive(Default)]
pub struct ListStore {
    items: Mutex<Vec<MediaItemDto>>,
    categories: Mutex<Vec<CategoryDto>>,
    queries: Mutex<Vec<MediaQueryDto>>,
}

pub const DAY_MS: i64 = 86_400_000;

/// Une ligne de ces magasins ; le test change ce qui l'interesse.
pub fn item(id: i64, artist: &str, title: &str, seconds: i32, category_id: Option<i32>) -> MediaItemDto {
    let duration_ms = seconds * 1000;
    MediaItemDto {
        id,
        station_id: 1,
        kind: ItemKind::Music,
        category_id,
        title: title.to_owned(),
        artist: artist.to_owned(),
        year: Some(2020),
        duration_ms,
        cues: CuePointsDto {
            cue_out_ms: Some(duration_ms),
            segue_ms: Some(duration_ms - 500),
            fade_out_ms: Some(200),
            ..CuePointsDto::default()
        },
        loudness_lufs: Some(-14.0),
        file_path: format!("/srv/audio/{id}.mp3"),
        added_at: DateTime::utc_now().add_ms(-id * DAY_MS),
        last_played_at: Some(DateTime::utc_now().add_ms(-id * 3_600_000)),
        play_count: 5,
        ..MediaItemDto::default()
    }
}

fn never_played(item: MediaItemDto) -> MediaItemDto {
    MediaItemDto {
        play_count: 0,
        last_played_at: None,
        ..item
    }
}

fn with_intro(mut item: MediaItemDto, intro_ms: i32) -> MediaItemDto {
    item.cues.intro_end_ms = Some(intro_ms);
    item
}

impl ListStore {
    pub fn new(categories: Vec<CategoryDto>, items: Vec<MediaItemDto>) -> Arc<Self> {
        Arc::new(Self {
            items: Mutex::new(items),
            categories: Mutex::new(categories),
            ..Self::default()
        })
    }

    pub fn items(&self) -> MutexGuard<'_, Vec<MediaItemDto>> {
        self.items.lock().unwrap()
    }

    pub fn categories(&self) -> MutexGuard<'_, Vec<CategoryDto>> {
        self.categories.lock().unwrap()
    }

    pub fn queries(&self) -> Vec<MediaQueryDto> {
        self.queries.lock().unwrap().clone()
    }

    /// Comme le serveur : une categorie contient ses sous-categories (compteur de l'arbre et page de resultats).
    fn in_category(&self, mut category: Option<i32>, root: i32) -> bool {
        let categories = self.categories();
        for _ in 0..32 {
            let Some(id) = category else { return false };
            if id == root {
                return true;
            }
            category = categories.iter().find(|c| c.id == id).and_then(|c| c.parent_id);
        }
        false
    }
}

fn is_recent(item: &MediaItemDto) -> bool {
    item.added_at >= DateTime::utc_now().add_ms(-7 * DAY_MS)
}

fn contains(text: &str, part: &str) -> bool {
    text.to_lowercase().contains(&part.to_lowercase())
}

#[async_trait]
impl MediaStore for ListStore {
    async fn tree(&self) -> Result<MediaTreeDto> {
        let (items, categories) = (self.items().clone(), self.categories().clone());
        let live: Vec<_> = items.iter().filter(|m| !m.is_missing).collect();
        let mut nodes = vec![
            filter_node("all", None, "Tout", live.len(), "live"),
            filter_node("everything", None, "Tout, manquants compris", items.len(), "all"),
            tree_node("categories", None, "Catégories", live.len()),
        ];
        for c in &categories {
            let parent = c.parent_id.map_or_else(|| "categories".to_owned(), |id| format!("cat:{id}"));
            let count = live.iter().filter(|m| self.in_category(m.category_id, c.id)).count();
            nodes.push(MediaTreeNodeDto {
                category_id: Some(c.id),
                kind: Some(c.kind),
                color: c.color.clone(),
                ..tree_node(&format!("cat:{}", c.id), Some(&parent), &format!("{} · {}", c.code, c.name), count)
            });
        }
        nodes.push(tree_node("special", None, "États", 0));
        let recent = items.iter().filter(|m| is_recent(m)).count();
        nodes.push(filter_node("recent", Some("special"), "Ajoutés depuis 7 jours", recent, "recent"));
        let missing = items.iter().filter(|m| m.is_missing).count();
        nodes.push(filter_node("missing", Some("special"), "Fichiers manquants", missing, "missing"));
        Ok(MediaTreeDto {
            station_id: 1,
            total: live.len() as i32,
            nodes,
        })
    }

    async fn page(&self, query: &MediaQueryDto) -> Result<MediaPageDto> {
        self.queries.lock().unwrap().push(query.clone());
        let mut found = self.items().clone();
        found.retain(|m| match query.filter.as_deref() {
            Some("missing") => m.is_missing,
            Some("recent") => is_recent(m) && !m.is_missing,
            Some("all") => true,
            _ => !m.is_missing,
        });
        found.retain(|m| query.kind.is_none_or(|kind| m.kind == kind));
        found.retain(|m| query.category_id.is_none_or(|id| self.in_category(m.category_id, id)));
        let text = query.text.clone().unwrap_or_default();
        found.retain(|m| {
            let words = format!("{} {} {}", m.artist, m.title, m.album.as_deref().unwrap_or_default());
            text.split_whitespace().all(|word| contains(&words, word))
        });
        match query.order_by.as_deref() {
            Some("title") => found.sort_by_key(|m| m.title.to_lowercase()),
            Some("duration") => found.sort_by_key(|m| m.duration_ms),
            Some("year") => found.sort_by_key(|m| m.year),
            _ => found.sort_by_key(|m| format!("{}{}", m.artist, m.title).to_lowercase()),
        }
        if query.descending {
            found.reverse();
        }
        Ok(MediaPageDto {
            total: found.len() as i32,
            skip: query.skip,
            items: found.into_iter().skip(query.skip as usize).take(query.take as usize).collect(),
        })
    }

    async fn detail(&self, _media_item_id: i64) -> Result<Option<MediaDetailDto>> {
        Ok(None)
    }

    async fn history(&self, _media_item_id: i64, _take: i32) -> Result<Option<MediaHistoryDto>> {
        Ok(None)
    }

    async fn update(&self, _media_item_id: i64, _request: &MediaUpdateRequest) -> Result<MediaDetailDto> {
        Err(Error::NotSupported("lecture seule".to_owned()))
    }

    async fn categories(&self) -> Result<Vec<CategoryDto>> {
        Ok(self.categories().clone())
    }
}

/// Six elements : un manquant, un non mesure, deux jamais diffuses, une identite sans categorie.
pub fn controlled_store(with_new_category: bool) -> Arc<ListStore> {
    let mut categories = vec![category(2, "GOLD", "Gold", ItemKind::Music, Some("#D97706"), None)];
    if with_new_category {
        categories.insert(0, category(1, "NOUVEAUTE", "1 Nouveauté", ItemKind::Music, Some("#3B82F6"), None));
    }
    let items = vec![
        MediaItemDto {
            play_count: 12,
            ..with_intro(item(1, "Angèle", "Bruxelles je t'aime", 194, Some(2)), 9000)
        },
        MediaItemDto {
            loudness_lufs: None,
            ..never_played(item(2, "Dua Lipa", "Houdini", 185, Some(1)))
        },
        MediaItemDto {
            play_count: 40,
            year: Some(2009),
            ..item(3, "Stromae", "Alors on danse", 207, Some(2))
        },
        MediaItemDto {
            is_missing: true,
            ..never_played(item(4, "Vianney", "D'or et d'étain", 188, Some(1)))
        },
        with_intro(
            never_played(item(5, "Zaho de Sagazan", "La symphonie des éclairs", 231, Some(1))),
            12000,
        ),
        MediaItemDto {
            kind: ItemKind::Id,
            play_count: 900,
            ..item(6, "Ma Radio", "Jingle top horaire", 8, None)
        },
    ];
    ListStore::new(categories, items)
}

/// Dossiers comme une base mAirList reelle : « 1 MUSIQUE » (HITS, GOLD), « 1-1 MUSIQUE ELECTRO », « 8 BRUITAGES » (arme, Ambiance › foule),
/// « 9 EMISSIONS SPECIALES » (Archives) sans rien de diffusable, et « Nouveautés » vide, reste de l'installation.
pub fn hits_store() -> Arc<ListStore> {
    use ItemKind::{Jingle, Music};
    let categories = vec![
        category(10, "1_MUSIQUE", "1 MUSIQUE", Music, Some("#4A90E2"), None),
        category(11, "HITS", "HITS", Music, Some("#4A90E2"), Some(10)),
        category(12, "GOLD", "GOLD", Music, Some("#4A90E2"), Some(10)),
        category(20, "8_BRUITAGES", "8 BRUITAGES", Jingle, Some("#6B7280"), None),
        category(21, "ARME", "arme", Jingle, Some("#6B7280"), Some(20)),
        category(22, "AMBIANCE", "Ambiance", Jingle, Some("#6B7280"), Some(20)),
        category(23, "FOULE", "foule", Jingle, Some("#6B7280"), Some(22)),
        category(30, "CURRENT", "Nouveautés", Music, Some("#3B82F6"), None),
        category(31, "1_1_MUSIQUE_ELECTRO", "1-1 MUSIQUE ELECTRO", Music, Some("#7C3AED"), None),
        category(40, "9_EMISSIONS_SPECIALES", "9 EMISSIONS SPECIALES", Music, None, None),
        category(41, "ARCHIVES", "Archives", Music, None, Some(40)),
    ];
    let jingle = |item| MediaItemDto { kind: Jingle, ..item };
    let items = vec![
        item(1, "Angèle", "Bruxelles je t'aime", 194, Some(11)),
        item(2, "Dua Lipa", "Houdini", 185, Some(11)),
        item(3, "Téléphone", "Un autre monde", 262, Some(12)),
        jingle(item(4, "Bruitage", "Coup de feu", 2, Some(21))),
        jingle(item(5, "Bruitage", "Stade plein", 25, Some(23))),
        item(6, "Martin Garrix", "Animals", 303, Some(31)),
        MediaItemDto {
            is_missing: true,
            ..item(7, "Perdu", "Fichier absent", 200, Some(41))
        },
    ];
    ListStore::new(categories, items)
}

/// Un serveur qui ne repond plus, puis revient.
pub struct FlakyStore {
    pub inner: DemoMediaStore,
    pub fail: AtomicBool,
    pub pages: AtomicI32,
}

impl FlakyStore {
    pub fn new(fail: bool) -> Arc<Self> {
        Arc::new(Self {
            inner: DemoMediaStore::new(&[], None),
            fail: fail.into(),
            pages: AtomicI32::default(),
        })
    }

    fn answer(&self) -> Result<()> {
        if self.fail.load(Ordering::SeqCst) {
            return Err(Error::Http("connexion refusée".to_owned()));
        }
        Ok(())
    }
}

#[async_trait]
impl MediaStore for FlakyStore {
    async fn tree(&self) -> Result<MediaTreeDto> {
        self.answer()?;
        self.inner.tree().await
    }

    async fn page(&self, query: &MediaQueryDto) -> Result<MediaPageDto> {
        self.pages.fetch_add(1, Ordering::SeqCst);
        self.answer()?;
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

/// Playlist fictive : note les insertions, ou les refuse.
#[derive(Default)]
pub struct RecordingTarget {
    pub inserted: RefCell<Vec<(i64, bool)>>,
    pub refusal: RefCell<Option<String>>,
}

impl MediaInsertTarget for RecordingTarget {
    fn label(&self) -> String {
        "cible test".to_owned()
    }

    fn can_insert(&self) -> bool {
        true
    }

    fn insert(&self, media_item_id: i64, at_end: bool) -> Answer<Option<String>> {
        self.inserted.borrow_mut().push((media_item_id, at_end));
        answered(self.refusal.borrow().clone())
    }
}

#[derive(Default)]
pub struct FakePfl {
    pub playing: Cell<bool>,
    pub played: RefCell<Vec<Option<i64>>>,
}

impl PflPlayer for FakePfl {
    fn is_available(&self) -> bool {
        true
    }

    fn is_playing(&self) -> bool {
        self.playing.get()
    }

    fn play(&self, item: &Rc<PlaylistItemViewModel>) -> Answer<Result<bool>> {
        self.played.borrow_mut().push(item.media_item_id);
        self.playing.set(true);
        answered(Ok(true))
    }

    fn stop(&self) {
        self.playing.set(false);
    }
}
