//! Cartoucheur du poste sur un moteur et un magasin factices : pages, declenchement, edition, enregistrement immediat.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    sync::{Arc, Mutex, MutexGuard},
};

use async_trait::async_trait;
use radio_audio::AudioError;
use radio_automation::{
    AutomationIncident, Event,
    cartwall::{CartCell, CartPage, CartState, CartStatus, Cartwall, CartwallLayout, CartwallMode},
};
use radio_client_core::{ApiError, Error, Result, cartwall_store::CartwallStore};
use radio_client_presentation::{
    services::{CartwallRemote, ManualUiClock, StubDialogService, answered},
    view_models::{CartCellViewModel, CartMedia, CartPageViewModel, CartwallViewModel, MediaInsertTarget},
};
use radio_contracts::{CuePointsDto, DateTime, ItemKind, MediaPageDto};
use radio_ui::{
    model::{Command, ToValue},
    value::Value,
};

use crate::harness::{ms, wait, wait_until};

/// Le fichier lisible depuis ce poste.
const LOCAL: &str = "/cache/applause.wav";
const SOURCE: &str = "/srv/media/applause.wav";

// ---- moteur et magasin factices

#[derive(Default)]
struct Walls {
    layout: CartwallLayout,
    calls: Vec<String>,
    pages: HashMap<i32, String>,
    /// Un cart garde son etat quand son mur change de page.
    states: HashMap<(String, i32), CartState>,
}

impl Walls {
    fn page(&self, wall: i32) -> Option<&CartPage> {
        let id = self.pages.get(&wall)?;
        self.layout.pages.iter().find(|page| page.id == *id)
    }

    fn state(&self, wall: i32, index: i32) -> CartState {
        let Some(page) = self.page(wall) else { return CartState::Empty };
        let resting = if page.cell(index).has_content() {
            CartState::Ready
        } else {
            CartState::Empty
        };
        *self.states.get(&(page.id.clone(), index)).unwrap_or(&resting)
    }

    fn put(&mut self, wall: i32, index: i32, state: CartState) {
        if let Some(id) = self.pages.get(&wall) {
            self.states.insert((id.clone(), index), state);
        }
    }
}

/// Note les appels, simule les etats. Mur 0 : « trigger:5 », « page:NOM » ; autres murs : « trigger:1:5 », « page:1:NOM ».
#[derive(Default)]
pub struct FakeCartwall {
    walls: Mutex<Walls>,
    cell_changed: Event<(i32, CartState)>,
    incident: Event<AutomationIncident>,
}

fn on(wall: i32) -> String {
    if wall == 0 { String::new() } else { format!("{wall}:") }
}

impl FakeCartwall {
    fn walls(&self) -> MutexGuard<'_, Walls> {
        self.walls.lock().unwrap()
    }

    /// Etat impose a une case de la page du mur 0.
    pub fn put(&self, index: i32, state: CartState) {
        self.walls().put(0, index, state);
    }

    pub fn called(&self, call: &str) -> bool {
        self.walls().calls.iter().any(|c| c == call)
    }

    fn triggers(&self) -> usize {
        self.walls().calls.iter().filter(|c| c.starts_with("trigger")).count()
    }

    fn cell(&self, index: i32) -> CartCell {
        self.walls().layout.pages[0].cell(index)
    }
}

impl Cartwall for FakeCartwall {
    fn layout(&self) -> CartwallLayout {
        self.walls().layout.clone()
    }

    fn mode(&self) -> CartwallMode {
        self.walls().layout.mode
    }

    fn set_mode(&self, mode: CartwallMode) {
        self.walls().layout.mode = mode;
    }

    fn load(&self, layout: CartwallLayout) -> std::result::Result<(), AudioError> {
        let mut walls = self.walls();
        walls
            .pages
            .retain(|wall, id| *wall != 0 && layout.pages.iter().any(|page| page.id == *id));
        if let Some(first) = layout.pages.first() {
            walls.pages.insert(0, first.id.clone());
        }
        walls.layout = layout;
        walls.calls.push("load".to_owned());
        Ok(())
    }

    fn select_page(&self, page_id: &str, wall: i32) -> std::result::Result<(), AudioError> {
        let mut walls = self.walls();
        walls.pages.insert(wall, page_id.to_owned());
        // Une page ajoutee n'arrive au moteur qu'au rechargement suivant.
        let name = walls.page(wall).map(|page| page.name.clone()).unwrap_or_default();
        walls.calls.push(format!("page:{}{name}", on(wall)));
        Ok(())
    }

    fn page_on(&self, wall: i32) -> Option<CartPage> {
        self.walls().page(wall).cloned()
    }

    fn trigger(&self, index: i32, wall: i32) -> std::result::Result<(), AudioError> {
        let mut walls = self.walls();
        walls.calls.push(format!("trigger:{}{index}", on(wall)));
        let next = if walls.state(wall, index) == CartState::Playing {
            CartState::Ready
        } else {
            CartState::Playing
        };
        walls.put(wall, index, next);
        Ok(())
    }

    fn stop(&self, index: i32, _fade: bool, wall: i32) -> std::result::Result<(), AudioError> {
        let mut walls = self.walls();
        walls.calls.push(format!("stop:{}{index}", on(wall)));
        walls.put(wall, index, CartState::Ready);
        Ok(())
    }

    fn stop_all(&self, _fade: bool) -> std::result::Result<(), AudioError> {
        let mut walls = self.walls();
        walls.calls.push("stopall".to_owned());
        walls.states.values_mut().for_each(|state| *state = CartState::Ready);
        Ok(())
    }

    fn status(&self, index: i32, wall: i32) -> CartStatus {
        let walls = self.walls();
        let state = walls.state(wall, index);
        let playing = state == CartState::Playing;
        let filled = walls.page(wall).is_some_and(|page| page.cell(index).has_content());
        CartStatus {
            state,
            position_ms: if playing { 500 } else { 0 },
            remaining_ms: if playing { 2500 } else { 3000 },
            duration_ms: if filled { 3000 } else { 0 },
        }
    }

    fn last_trigger_latency_ms(&self) -> f64 {
        7.5
    }

    fn cell_changed(&self) -> &Event<(i32, CartState)> {
        &self.cell_changed
    }

    fn incident(&self) -> &Event<AutomationIncident> {
        &self.incident
    }
}

#[derive(Default)]
struct Stored {
    layout: CartwallLayout,
    saves: usize,
    failure: Option<Error>,
}

pub struct FakeStore(Mutex<Stored>);

impl FakeStore {
    /// Deux pages de 4 x 3 ; `fill` remplit la premiere.
    pub fn new(fill: impl FnOnce(&mut CartPage)) -> Arc<Self> {
        let mut layout = CartwallLayout::with_pages(2, 4, 3);
        fill(&mut layout.pages[0]);
        Arc::new(Self(Mutex::new(Stored {
            layout,
            ..Stored::default()
        })))
    }

    fn stored(&self) -> MutexGuard<'_, Stored> {
        self.0.lock().unwrap()
    }

    fn saves(&self) -> usize {
        self.stored().saves
    }

    fn cell(&self, index: i32) -> CartCell {
        self.stored().layout.pages[0].cell(index)
    }

    fn fails(&self, failure: Option<Error>) {
        self.stored().failure = failure;
    }
}

#[async_trait]
impl CartwallStore for FakeStore {
    async fn load(&self, _station: i32) -> Result<CartwallLayout> {
        Ok(self.stored().layout.clone())
    }

    async fn save(&self, _station: i32, layout: &CartwallLayout) -> Result<()> {
        let mut stored = self.stored();
        if let Some(failure) = &stored.failure {
            return Err(failure.clone());
        }
        stored.layout = CartwallLayout::from_json(&layout.to_json()).unwrap();
        stored.saves += 1;
        Ok(())
    }
}

// ---- le cartoucheur sous test

struct Bench {
    wall: Rc<CartwallViewModel>,
    engine: Arc<FakeCartwall>,
    store: Arc<FakeStore>,
    clock: Rc<ManualUiClock>,
    /// Bandeaux du poste.
    said: Rc<RefCell<Vec<String>>>,
}

fn media(id: i64, title: &str, artist: &str, kind: ItemKind, source: &str) -> CartMedia {
    CartMedia {
        id,
        title: title.to_owned(),
        artist: artist.to_owned(),
        kind,
        duration_ms: 3000,
        cues: CuePointsDto::default(),
        source_path: source.to_owned(),
        local_path: LOCAL.to_owned(),
    }
}

fn applause(id: i64) -> CartMedia {
    media(id, "Applause", "Foley", ItemKind::Jingle, SOURCE)
}

fn sweeper() -> CartMedia {
    media(7, "Sweeper", "", ItemKind::Sweeper, "/srv/media/sweeper.wav")
}

fn cart(index: i32, label: &str, file: &str) -> CartCell {
    CartCell {
        label: label.to_owned(),
        file_path: Some(file.to_owned()),
        ..CartCell::empty(index)
    }
}

/// La disposition d'une case dont le son vient de la base.
fn stored_sweeper(page: &mut CartPage) {
    page.set(CartCell {
        media_item_id: Some(7),
        ..cart(1, "Sweeper", "/srv/media/sweeper.wav")
    });
}

fn unloaded(store: Arc<FakeStore>, two_panes: bool) -> Bench {
    let (engine, clock, said) = (
        Arc::new(FakeCartwall::default()),
        ManualUiClock::new(),
        Rc::new(RefCell::new(Vec::new())),
    );
    let remote = CartwallRemote::inline(engine.clone());
    let wall = CartwallViewModel::new(remote, store.clone(), &*clock, Rc::new(StubDialogService::default()), 1, two_panes);
    Bench {
        wall,
        engine,
        store,
        clock,
        said,
    }
}

impl Bench {
    /// Le cartoucheur du poste : recherche et resolution posees, bandeaux notes.
    fn direct() -> Self {
        let bench = unloaded(FakeStore::new(|page| page.set(cart(0, "ID", LOCAL))), true);
        bench
            .wall
            .set_media_searcher(Some(Rc::new(|_| answered(Ok(MediaPageDto::default())))));
        bench
            .wall
            .set_media_resolver(Some(Rc::new(|id| answered(Ok((id != 404).then(|| applause(id)))))));
        let said = bench.said.clone();
        bench
            .wall
            .set_notify(Some(Rc::new(move |message, _, _| said.borrow_mut().push(message.to_owned()))));
        bench.load();
        bench
    }

    /// Un seul volet, edition par le mode Éditer et le bouton Enregistrer.
    fn edited() -> Self {
        let bench = unloaded(
            FakeStore::new(|page| {
                page.set(CartCell {
                    color: "#C9A227".to_owned(),
                    ..cart(0, "ID", LOCAL)
                });
                page.set(CartCell {
                    color: "#38B2AC".to_owned(),
                    ..cart(5, "Météo", LOCAL)
                });
            }),
            false,
        );
        bench.load();
        bench
    }

    fn load(&self) {
        wait(self.wall.clone().load()).unwrap();
    }

    fn tick(&self) {
        self.clock.advance(ms(40));
    }

    fn page(&self) -> Rc<CartPageViewModel> {
        self.wall.selected_page().unwrap()
    }

    fn cell(&self, index: usize) -> Rc<CartCellViewModel> {
        self.wall.left.selected_page().unwrap().cells.get(index).unwrap()
    }

    fn place(&self, cell: &Rc<CartCellViewModel>, id: i64) -> Option<String> {
        let (wall, cell) = (self.wall.clone(), cell.clone());
        wait(async move { wall.place_media(&cell, id).await })
    }

    #[track_caller]
    fn refused(&self, cell: &Rc<CartCellViewModel>, id: i64, words: &[&str]) {
        let refusal = self.place(cell, id).unwrap();
        assert!(words.iter().all(|word| refusal.contains(word)), "{refusal}");
    }

    fn insert(&self, id: i64) -> Option<String> {
        wait(self.wall.cart_target().insert(id, false))
    }

    /// Execute une commande qui enregistre ou recharge, et attend sa fin.
    fn run(&self, command: &Command, parameter: Value) {
        assert!(command.execute(&parameter));
        wait_until("la fin de la commande", || !command.is_running());
    }

    #[track_caller]
    fn says(&self, words: &str) {
        self.tick();
        assert!(self.said.borrow().iter().any(|s| s.contains(words)), "{:?}", self.said);
    }
}

fn press(command: &Command) {
    command.execute(&Value::Null);
}

// ---- gestes directs

#[test]
fn placing_a_sound_saves_at_once_and_the_engine_gets_the_local_file() {
    let bench = Bench::direct();
    let cell = bench.cell(3);
    assert!(cell.shows_add_hint());
    assert_eq!(bench.place(&cell, 42), None);
    assert!(cell.has_content.get());
    assert_eq!(cell.label.get(), "Applause");
    assert_eq!(bench.store.saves(), 1, "pas de bouton Enregistrer : le geste enregistre");
    assert_eq!(
        bench.store.cell(3).file_path.as_deref(),
        Some(SOURCE),
        "la disposition garde le chemin de la base"
    );
    assert_eq!(bench.store.cell(3).media_item_id, Some(42));
    assert_eq!(
        bench.engine.cell(3).file_path.as_deref(),
        Some(LOCAL),
        "le moteur recoit le fichier lisible depuis ce poste"
    );
    assert!(!bench.wall.is_dirty.get());
}

#[test]
fn a_refused_save_leaves_the_cell_as_it_was_and_a_read_only_account_is_told() {
    let bench = Bench::direct();
    let cell = bench.cell(3);
    let unreachable = || Some(Error::Http("injoignable".to_owned()));
    bench.store.fails(Some(Error::Api(Box::new(ApiError::new(403, None, "")))));
    bench.refused(&cell, 42, &["Le serveur refuse"]);
    assert!(!cell.has_content.get(), "le serveur a refuse : la case n'a pas change");
    assert!(!bench.engine.cell(3).has_content());

    bench.store.fails(unreachable());
    bench.refused(&cell, 42, &["Non enregistré", "injoignable"]);
    assert!(!cell.has_content.get());

    bench.store.fails(None);
    bench.refused(&cell, 404, &["introuvable"]);
    assert_eq!(bench.place(&cell, 42), None);

    // Retirer : un refus remet le son.
    bench.store.fails(unreachable());
    let (wall, removed) = (bench.wall.clone(), cell.clone());
    wait(async move { wall.remove(&removed).await });
    assert!(cell.has_content.get(), "non enregistre : le son reste");

    bench.store.fails(None);
    bench.wall.can_prepare.set(false);
    bench.refused(&bench.cell(4), 42, &["lecture seule"]);
    bench.wall.open_picker(&bench.cell(4));
    assert!(!bench.wall.is_picker_open());
}

#[test]
fn a_cart_on_air_cannot_be_changed_and_a_click_on_an_empty_cell_opens_the_choice_instead_of_playing() {
    let bench = Bench::direct();
    let empty = bench.cell(3);
    let triggers = bench.engine.triggers();
    press(&empty.trigger_command);
    assert_eq!(bench.engine.triggers(), triggers, "une case vide n'a rien a jouer");
    assert!(bench.wall.picker.get().unwrap().cell == empty);
    bench.wall.close_picker();

    let full = bench.cell(0);
    press(&full.trigger_command);
    assert!(bench.engine.called("trigger:0"), "une case pleine joue");
    bench.tick();
    assert!(full.is_playing());
    assert!(bench.wall.playing_summary.get().contains("ID"));
    bench.refused(&full, 42, &["à l'antenne"]);
    assert_eq!(full.label.get(), "ID");
    press(&full.choose_command);
    assert!(!bench.wall.is_picker_open());
    bench.says("à l'antenne");
}

#[test]
fn every_way_to_play_goes_through_one_entry_and_an_empty_cell_says_so() {
    let bench = Bench::direct();
    assert_eq!(bench.wall.fire_cell(0, 0), None);
    assert!(bench.engine.called("trigger:0"));
    bench.wall.trigger_key(14);
    bench.says("vide");
    assert!(!bench.engine.called("trigger:1:1"));
    assert!(bench.wall.fire_cell(0, 99).unwrap().contains("Aucune case"));
    assert_eq!(bench.wall.start_cart(1), None, "deja en lecture : rien a faire");
}

#[test]
fn solo_mix_is_saved_by_the_post_and_not_by_the_old_client() {
    let bench = Bench::direct();
    press(&bench.wall.set_mix_command);
    wait_until("l'enregistrement du mode", || bench.store.saves() == 1);
    assert_eq!(bench.store.stored().layout.mode, CartwallMode::Mix);

    let old = Bench::edited();
    press(&old.wall.set_mix_command);
    crate::harness::settle();
    assert_eq!(old.store.saves(), 0, "sans edition directe, le bouton Enregistrer reste");
    assert!(old.wall.is_dirty.get());
}

#[test]
fn the_cells_arrive_before_the_files_and_an_empty_layout_still_has_pages() {
    let bench = unloaded(FakeStore::new(stored_sweeper), true);
    bench
        .wall
        .set_media_searcher(Some(Rc::new(|_| answered(Ok(MediaPageDto::default())))));
    let (send, receive) = tokio::sync::oneshot::channel::<CartMedia>();
    let slow = RefCell::new(Some(receive));
    bench.wall.set_media_resolver(Some(Rc::new(move |_| {
        let sound = slow.borrow_mut().take().unwrap();
        Box::pin(async move { Ok(sound.await.ok()) })
    })));
    let loaded = Rc::new(Cell::new(false));
    let (wall, done) = (bench.wall.clone(), loaded.clone());
    radio_client_presentation::abstractions::start(async move {
        wall.load().await.unwrap();
        done.set(true);
    });
    wait_until("les cases", || bench.wall.pages.len() == 2);
    assert!(!loaded.get(), "les cases sont la sans attendre le telechargement");
    assert_eq!(bench.cell(1).label.get(), "Sweeper");
    assert!(
        !bench.engine.cell(1).has_content(),
        "pas encore de fichier local : ni manquant ni jouable"
    );
    send.send(sweeper()).unwrap();
    wait_until("la fin du chargement", || loaded.get());
    assert_eq!(bench.engine.cell(1).file_path.as_deref(), Some(LOCAL));

    bench.store.stored().layout = CartwallLayout::default();
    bench.load();
    assert!(
        !bench.wall.pages.is_empty(),
        "une disposition sans page laisserait un ecran sans une case a remplir"
    );
}

// ---- pages, declenchement, mode Éditer

#[test]
fn load_builds_pages_and_cells_from_the_layout() {
    let bench = Bench::edited();
    assert_eq!(bench.wall.pages.len(), 2);
    let page = bench.page();
    assert_eq!(page.name.get(), "JINGLES");
    assert_eq!(page.cells.len(), 12);
    assert_eq!(bench.cell(0).label.get(), "ID");
    assert_eq!(bench.cell(0).hotkey, "F1");
    assert!(bench.cell(5).has_content.get());
    assert!(!bench.cell(1).has_content.get());
    assert!(bench.engine.called("load"));
    bench.tick();
    assert_eq!(bench.cell(0).state.get(), CartState::Ready);
    assert_eq!(bench.cell(0).remaining_text.get(), "0:03");
    assert_eq!(bench.wall.latency_text.get(), "7,5 ms");
    assert!(!bench.wall.is_dirty.get());
}

#[test]
fn pressing_a_cell_triggers_the_engine_and_hotkeys_map_one_based_indexes() {
    let bench = Bench::edited();
    press(&bench.cell(0).trigger_command);
    assert!(bench.engine.called("trigger:0"));
    let trigger = |index: &str| bench.wall.trigger_command.execute(&index.to_value());
    trigger("6");
    assert!(bench.engine.called("trigger:5"));
    trigger("13");
    assert!(bench.engine.called("trigger:12"));
    trigger("abc");
    bench.tick();
    assert!(bench.cell(0).is_playing());
    assert_eq!(bench.cell(0).remaining_text.get(), "0:02");
    press(&bench.wall.stop_all_command);
    assert!(bench.engine.called("stopall"));
}

#[test]
fn page_selection_and_mode_toggle_reach_the_engine() {
    let bench = Bench::edited();
    let wall = &bench.wall;
    wall.select_page_command.execute(&wall.pages.get(1).to_value());
    assert!(bench.engine.called("page:PAGE 2"));
    wall.select_page_by_number_command.execute(&"1".to_value());
    assert_eq!(bench.engine.active_page().unwrap().name, "JINGLES");
    assert_eq!(wall.mode.get(), CartwallMode::Solo);
    press(&wall.toggle_mode_command);
    assert_eq!(wall.mode.get(), CartwallMode::Mix);
    assert_eq!(bench.engine.mode(), CartwallMode::Mix);
    assert_eq!(wall.mode_label(), "MIX");
    assert!(wall.is_dirty.get(), "le mode fait partie de la disposition");
}

#[test]
fn edit_mode_turns_a_press_into_a_selection_and_apply_updates_the_layout() {
    let bench = Bench::edited();
    let wall = &bench.wall;
    press(&wall.toggle_edit_mode_command);
    assert!(wall.is_edit_mode.get());
    let triggers = bench.engine.triggers();
    press(&bench.cell(3).trigger_command);
    assert_eq!(bench.engine.triggers(), triggers, "en edition, appuyer selectionne");
    assert_eq!(wall.editing_cell.get().unwrap().index, 3);
    assert!(bench.cell(3).is_editing.get());

    wall.set_media_resolver(Some(Rc::new(|id| answered(Ok(Some(applause(id)))))));
    assert!(wall.cart_target().can_insert());
    assert_eq!(bench.insert(42), None);
    assert_eq!(wall.edit_media_item_id.get(), Some(42));
    assert_eq!(
        wall.edit_file_path.get(),
        SOURCE,
        "la disposition garde le chemin de la base, portable entre postes"
    );
    assert_eq!(
        wall.edit_media_label.get(),
        "Foley — Applause",
        "un element se nomme toujours « Artiste — Titre »"
    );
    assert_eq!(wall.edit_label.get(), "Applause", "le libelle est prerempli avec le titre");
    let engine = bench.engine.cell(3);
    assert_eq!(engine.media_item_id, Some(42));
    assert_eq!(
        engine.file_path.as_deref(),
        Some(LOCAL),
        "le moteur recoit le fichier rendu lisible depuis ce poste"
    );
    assert_eq!(engine.media_title.as_deref(), Some("Foley — Applause"));
    wall.edit_label.set("Applaudissements");
    wall.pick_color_command.execute(&"#D95F8B".to_value());
    wall.edit_fade_ms.set(800);
    bench.run(&wall.apply_cell_command, Value::Null);

    let cell = bench.cell(3);
    assert_eq!(cell.label.get(), "Applaudissements");
    assert_eq!(cell.color_hex.get(), "#D95F8B");
    assert!(cell.has_content.get());
    assert_eq!(bench.engine.cell(3).fade_out_ms, 800);
    assert!(wall.is_dirty.get());

    bench.run(&wall.save_command, Value::Null);
    assert_eq!(bench.store.saves(), 1);
    let stored = bench.store.cell(3);
    assert_eq!(stored.label, "Applaudissements");
    assert_eq!(stored.file_path.as_deref(), Some(SOURCE));
    assert_eq!(stored.media_item_id, Some(42));
    assert!(!wall.is_dirty.get());

    press(&bench.cell(0).trigger_command);
    bench.run(&wall.clear_cell_command, Value::Null);
    assert!(!bench.cell(0).has_content.get());
    press(&wall.toggle_edit_mode_command);
    assert_eq!(wall.editing_cell.get(), None);
}

#[test]
fn grid_size_and_pages_can_be_changed() {
    let bench = Bench::edited();
    let wall = &bench.wall;
    bench.run(&wall.set_grid_command, "6x4".to_value());
    assert_eq!(bench.page().cells.len(), 24);
    assert_eq!(bench.cell(23).hotkey, "Maj+F12");
    assert_eq!(bench.cell(0).label.get(), "ID", "les cellules existantes sont conservees");
    press(&wall.add_page_command);
    assert_eq!(wall.pages.len(), 3);
    assert_eq!(bench.page().name.get(), "PAGE 3");
    wall.rename_page_command.execute(&"effets".to_value());
    assert_eq!(bench.page().name.get(), "EFFETS");
    assert!(wall.is_dirty.get());
}

#[test]
fn engine_incidents_are_surfaced() {
    let bench = Bench::edited();
    bench.engine.incident.raise(&AutomationIncident {
        at_utc: DateTime::utc_now(),
        kind: "fichier".to_owned(),
        message: "Cartwall « Météo » : fichier manquant".to_owned(),
        entry_id: None,
    });
    wait_until("l'incident", || bench.wall.last_incident.get().contains("manquant"));
}

#[test]
fn cart_target_refuses_outside_edit_mode_and_pick_raises_the_request() {
    let bench = Bench::edited();
    let wall = &bench.wall;
    let target = wall.cart_target();
    assert!(!target.can_insert());
    assert!(bench.insert(1).unwrap().contains("Éditer"));
    assert!(!target.supports_end());
    assert_eq!(target.next_label(), "PLACER SUR LE CART");
    let asked = Rc::new(RefCell::new(None::<Rc<dyn MediaInsertTarget>>));
    let note = asked.clone();
    let _asking = wall.media_pick_requested.subscribe(move |target| {
        note.replace(Some(target.clone()));
    });
    press(&wall.toggle_edit_mode_command);
    press(&bench.cell(2).trigger_command);
    assert!(wall.pick_media_command.can_execute(&Value::Null));
    press(&wall.pick_media_command);
    assert_eq!(asked.borrow().as_ref().unwrap().label(), "cart F3");
    assert_eq!(wall.cart_target().label(), "cart F3");
    wall.set_media_resolver(None);
    assert!(bench.insert(1).unwrap().contains("indisponible"));
}

#[test]
fn layout_from_the_database_is_localized_for_the_engine_at_load() {
    let bench = unloaded(FakeStore::new(stored_sweeper), false);
    let wall = &bench.wall;
    let resolutions = Rc::new(Cell::new(0));
    let count = resolutions.clone();
    wall.set_media_resolver(Some(Rc::new(move |id| {
        count.set(count.get() + 1);
        answered(Ok((id == 7).then(sweeper)))
    })));
    bench.load();
    assert_eq!(bench.engine.cell(1).file_path.as_deref(), Some(LOCAL));
    assert_eq!(
        bench.store.cell(1).file_path.as_deref(),
        Some("/srv/media/sweeper.wav"),
        "la disposition partagee n'est pas modifiee"
    );
    press(&wall.toggle_edit_mode_command);
    press(&bench.cell(1).trigger_command);
    assert_eq!(wall.edit_media_label.get(), "Média n°7");
    wall.edit_fade_ms.set(250);
    bench.run(&wall.apply_cell_command, Value::Null);
    assert_eq!(
        resolutions.get(),
        1,
        "un media resolu une fois n'est pas re-telecharge a chaque modification"
    );
    assert_eq!(bench.engine.cell(1).file_path.as_deref(), Some(LOCAL));
}
