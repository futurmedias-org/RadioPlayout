use std::{
    cell::RefCell,
    collections::{HashMap, HashSet, VecDeque},
    fmt,
    rc::{Rc, Weak},
    sync::Arc,
};

use futures_util::lock::Mutex as AsyncMutex;
use radio_audio::TimeSpan;
use radio_automation::cartwall::{CartCell, CartPage, CartState, CartwallLayout, CartwallMode};
use radio_client_core::{Error, Result, cartwall_store::CartwallStore};
use radio_contracts::{CuePointsDto, ItemKind, MediaPageDto, MediaQueryDto, text};
use radio_ui::{
    bindable,
    model::{Command, Observable, ObservableList, Trigger},
};

use crate::{
    abstractions::{Answer, Inbox, LocalEvent, background, start},
    antenne::CartPickerViewModel,
    numbers,
    services::{CartwallRemote, ConfirmRequest, DialogService, Tick, UiClock},
    shell::Severity,
    shortcuts::shortcut_catalog,
    view_models::{CartCellViewModel, CartPageViewModel, MediaInsertTarget, time_text},
};

/// Media de la base du serveur choisi pour un cart : fiche, et fichier rendu lisible depuis ce poste (cache local ou chemin direct).
#[derive(Debug, Clone, PartialEq)]
pub struct CartMedia {
    pub id: i64,
    pub title: String,
    pub artist: String,
    pub kind: ItemKind,
    pub duration_ms: i32,
    pub cues: CuePointsDto,
    pub source_path: String,
    pub local_path: String,
}

/// Resout un media de la base ; `Ok(None)` : introuvable.
pub type MediaResolver = Rc<dyn Fn(i64) -> Answer<Result<Option<CartMedia>>>>;
/// Recherche dans la mediatheque : le serveur cherche, seule une page arrive.
pub type MediaSearcher = Rc<dyn Fn(MediaQueryDto) -> Answer<Result<MediaPageDto>>>;
/// Bandeau du poste : message, gravite, detail.
pub type Notify = Rc<dyn Fn(&str, Severity, Option<&str>)>;

/// Un volet du cartwall : deux volets cote a cote, chacun avec sa page, choisie a part. Le volet 0 (a gauche) est la page affichee
/// ([`CartwallViewModel::selected_page`]) ; le volet 1 (a droite) n'existe que si le cartwall en montre deux et que la station a au moins deux pages. Choisir
/// dans un volet la page de l'autre les echange.
#[derive(Debug)]
pub struct CartwallPaneViewModel {
    /// Le cartwall : SOLO / MIX, tout arreter, latence (communs aux deux volets).
    owner: Weak<CartwallViewModel>,
    /// 0 : volet de gauche (touches F1–F9 et F11) ; 1 : volet de droite (Maj+F1 a Maj+F12).
    pub index: i32,
    pub pages: Rc<ObservableList<Rc<CartPageViewModel>>>,
    pub select_page_command: Command,
}

bindable!(CartwallPaneViewModel { fn owner, index, fn pages, fn is_first, fn is_shown, fn selected_page = set_selected_page, select_page_command });

impl CartwallPaneViewModel {
    fn new(owner: &Weak<CartwallViewModel>, index: i32, pages: Rc<ObservableList<Rc<CartPageViewModel>>>) -> Rc<Self> {
        Rc::new_cyclic(|this| Self {
            owner: owner.clone(),
            index,
            pages,
            select_page_command: Command::with(this, Self::set_selected_page),
        })
    }

    pub fn owner(&self) -> Option<Rc<CartwallViewModel>> {
        self.owner.upgrade()
    }

    pub fn pages(&self) -> &ObservableList<Rc<CartPageViewModel>> {
        &self.pages
    }

    /// Le premier volet porte les reglages communs du cartwall (SOLO / MIX, tout arreter).
    pub fn is_first(&self) -> bool {
        self.index == 0
    }

    /// Le volet est a l'ecran : toujours le premier, le second quand le cartwall en montre deux.
    pub fn is_shown(&self) -> bool {
        self.is_first() || self.owner().is_some_and(|owner| owner.has_two_panes())
    }

    pub fn selected_page(&self) -> Option<Rc<CartPageViewModel>> {
        self.owner()?.page_on(self.index)
    }

    /// `None` est ignore : une liste d'onglets videe pendant un rechargement remet sa selection a zero.
    pub fn set_selected_page(&self, page: Option<Rc<CartPageViewModel>>) {
        if let Some((owner, page)) = self.owner().zip(page) {
            owner.show_page(self.index, &page);
        }
    }
}

/// Cartwall : pages, grille, solo / mix, edition des cellules, raccourcis F1-F12 / Maj+F1-F12.
///
/// Le media d'un cart vient de la base du serveur : la disposition garde le chemin source et l'identifiant, le moteur recoit une copie dont les fichiers sont
/// rendus lisibles depuis ce poste par le `MediaResolver`. Les etats viennent du moteur a chaque tic de l'horloge de l'interface.
///
/// Deux volets : deux pages a l'ecran cote a cote, chacune sur son mur du moteur ; par defaut la page 1 a gauche et la page 2 a droite ; une station d'une seule
/// page n'en montre qu'un. Touches ([`trigger_key`](Self::trigger_key)) : F1–F9 et F11 jouent le volet de gauche, Maj+F1 a Maj+F12 celui de droite ; avec un
/// seul volet, Maj+F1 a Maj+F12 jouent ses cases 13 a 24.
pub struct CartwallViewModel {
    this: Weak<Self>,
    engine: CartwallRemote,
    store: Arc<dyn CartwallStore>,
    dialogs: Rc<dyn DialogService>,
    station_id: i32,
    layout: RefCell<CartwallLayout>,
    pub pages: Rc<ObservableList<Rc<CartPageViewModel>>>,
    /// Page affichee : celle du volet de gauche quand il y en a deux.
    selected_page: Observable<Option<Rc<CartPageViewModel>>>,
    second_page: Observable<Option<Rc<CartPageViewModel>>>,
    /// Le cartwall peut montrer deux volets.
    pub supports_two_panes: bool,
    pub left: Rc<CartwallPaneViewModel>,
    pub right: Rc<CartwallPaneViewModel>,
    pub mode: Observable<CartwallMode>,
    pub is_edit_mode: Observable<bool>,
    pub editing_cell: Observable<Option<Rc<CartCellViewModel>>>,
    pub edit_label: Observable<String>,
    pub edit_color: Observable<String>,
    pub edit_file_path: Observable<String>,
    pub edit_media_item_id: Observable<Option<i64>>,
    pub edit_media_label: Observable<String>,
    pub edit_fade_ms: Observable<i32>,
    pub edit_loop: Observable<bool>,
    edit_media: RefCell<Option<CartMedia>>,
    local_paths: RefCell<HashMap<i64, String>>,
    media_resolver: RefCell<Option<MediaResolver>>,
    media_searcher: RefCell<Option<MediaSearcher>>,
    media_searcher_changed: Trigger,
    notify: RefCell<Option<Notify>>,
    /// La vue ouvre la mediatheque avec cette cible quand l'operateur choisit le media d'un cart.
    pub media_pick_requested: LocalEvent<Rc<dyn MediaInsertTarget>>,
    pub last_incident: Observable<String>,
    /// Latence du dernier declenchement (« 7,5 ms ») : un signal machine, dans l'infobulle du cartwall ; a l'ecran seulement quand elle devient anormale.
    pub latency_text: Observable<String>,
    pub is_latency_high: Observable<bool>,
    pub is_dirty: Observable<bool>,
    /// Le compte peut preparer le cartoucheur (animateur et plus, regle du serveur).
    pub can_prepare: Observable<bool>,
    /// Le cart qui joue, ecrit partout tant qu'il joue (« CART Rires 0:03 », « 2 CARTS · Rires 0:03 »).
    pub playing_summary: Observable<String>,
    /// Choix d'un son pour une case, ouvert.
    pub picker: Observable<Option<Rc<CartPickerViewModel>>>,
    save_gate: AsyncMutex<()>,
    notices: RefCell<VecDeque<(String, Severity, Option<String>)>>,
    incidents_said: RefCell<HashSet<String>>,
    /// Ce que dit le moteur : ouverte tant que ce ViewModel existe.
    _incidents: Inbox<String>,
    pub trigger_key_text_command: Command,
    pub trigger_command: Command,
    pub stop_all_command: Command,
    pub toggle_mode_command: Command,
    pub set_solo_command: Command,
    pub set_mix_command: Command,
    pub select_page_command: Command,
    pub select_page_by_number_command: Command,
    pub toggle_edit_mode_command: Command,
    pub pick_media_command: Command,
    pub pick_color_command: Command,
    pub apply_cell_command: Command,
    pub clear_cell_command: Command,
    pub set_grid_command: Command,
    pub add_page_command: Command,
    pub rename_page_command: Command,
    pub save_command: Command,
}

bindable!(CartwallViewModel {
    fn pages, fn selected_page = set_selected_page, supports_two_panes, fn has_two_panes, left, right, fn mode_label, fn is_solo, fn is_mix, fn colors, is_edit_mode,
    editing_cell, edit_label, edit_color, edit_file_path, edit_media_item_id, edit_media_label, edit_fade_ms, edit_loop, last_incident, latency_text,
    is_latency_high, is_dirty, fn direct_editing, can_prepare, playing_summary, fn has_playing, picker, fn is_picker_open, trigger_key_text_command,
    trigger_command, stop_all_command, toggle_mode_command, set_solo_command, set_mix_command, select_page_command, select_page_by_number_command,
    toggle_edit_mode_command, pick_media_command, pick_color_command, apply_cell_command, clear_cell_command, set_grid_command, add_page_command,
    rename_page_command, save_command,
});

impl fmt::Debug for CartwallViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CartwallViewModel")
            .field("pages", &self.pages.len())
            .field("mode", &self.mode)
            .finish_non_exhaustive()
    }
}

/// Le cart le dit pendant que son son arrive, meme si le placement est abandonne.
struct Placing<'a>(&'a CartCellViewModel);

impl<'a> Placing<'a> {
    fn new(cell: &'a CartCellViewModel) -> Self {
        cell.is_placing.set(true);
        Self(cell)
    }
}

impl Drop for Placing<'_> {
    fn drop(&mut self) {
        self.0.is_placing.set(false);
    }
}

impl CartwallViewModel {
    pub const PALETTE: [&str; 8] = [
        "#C9A227", "#D95F8B", "#38B2AC", "#A06BE0", "#7A8A99", "#4A90E2", "#2FB35A", "#E5322D",
    ];

    /// Touches de la rangee F (une par case, de la case 1 a la case 12) ; F10 et F12 restent FADE et STOP.
    pub const FUNCTION_ROW: [Option<&str>; 12] = [
        Some("F1"),
        Some("F2"),
        Some("F3"),
        Some("F4"),
        Some("F5"),
        Some("F6"),
        Some("F7"),
        Some("F8"),
        Some("F9"),
        None,
        Some("F11"),
        None,
    ];

    /// Seuil d'une latence de declenchement anormale (disque ou processeur sature).
    pub const HIGH_LATENCY_MS: f64 = 40.0;

    pub fn new(
        mut engine: CartwallRemote,
        store: Arc<dyn CartwallStore>,
        clock: &dyn UiClock,
        dialogs: Rc<dyn DialogService>,
        station_id: i32,
        two_panes: bool,
    ) -> Rc<Self> {
        let wall = Rc::new_cyclic(|this: &Weak<Self>| {
            let incidents = this.clone();
            let incidents = Inbox::new(move |message: String| {
                if let Some(this) = incidents.upgrade() {
                    this.on_engine_incident(&message);
                }
            });
            let send = incidents.sender();
            engine.on_incident(move |incident| send(incident.message.clone()));
            let pages = Rc::new(ObservableList::new());
            Self {
                this: this.clone(),
                engine,
                store,
                dialogs,
                station_id,
                layout: RefCell::new(CartwallLayout::standard()),
                left: CartwallPaneViewModel::new(this, 0, pages.clone()),
                right: CartwallPaneViewModel::new(this, 1, pages.clone()),
                pages,
                selected_page: Observable::default(),
                second_page: Observable::default(),
                supports_two_panes: two_panes,
                mode: Observable::default(),
                is_edit_mode: Observable::default(),
                editing_cell: Observable::default(),
                edit_label: Observable::default(),
                edit_color: Observable::new("#C9A227".to_owned()),
                edit_file_path: Observable::default(),
                edit_media_item_id: Observable::default(),
                edit_media_label: Observable::new("Aucun média".to_owned()),
                edit_fade_ms: Observable::new(500),
                edit_loop: Observable::default(),
                edit_media: RefCell::default(),
                local_paths: RefCell::default(),
                media_resolver: RefCell::default(),
                media_searcher: RefCell::default(),
                media_searcher_changed: Trigger::default(),
                notify: RefCell::default(),
                media_pick_requested: LocalEvent::new(),
                last_incident: Observable::default(),
                latency_text: Observable::default(),
                is_latency_high: Observable::default(),
                is_dirty: Observable::default(),
                can_prepare: Observable::new(true),
                playing_summary: Observable::default(),
                picker: Observable::default(),
                save_gate: AsyncMutex::new(()),
                notices: RefCell::default(),
                incidents_said: RefCell::default(),
                _incidents: incidents,
                trigger_key_text_command: Command::with(this, |wall: &Self, key: String| {
                    if let Some(key) = text::parse_int(&key) {
                        wall.trigger_key(key);
                    }
                }),
                trigger_command: Command::with(this, |wall: &Self, index: String| {
                    if let Some(one_based) = text::parse_int(&index).filter(|i| *i >= 1) {
                        wall.fire_cell(0, one_based - 1);
                    }
                }),
                stop_all_command: Command::new(this, |wall: &Self| wall.engine.stop_all(true)),
                toggle_mode_command: Command::new(this, |wall: &Self| {
                    let solo = wall.is_solo();
                    wall.mode.set(if solo { CartwallMode::Mix } else { CartwallMode::Solo });
                }),
                set_solo_command: Command::new(this, |wall: &Self| {
                    wall.mode.set(CartwallMode::Solo);
                }),
                set_mix_command: Command::new(this, |wall: &Self| {
                    wall.mode.set(CartwallMode::Mix);
                }),
                select_page_command: Command::with(this, Self::set_selected_page),
                select_page_by_number_command: Command::with(this, |wall: &Self, n: String| {
                    let at = text::parse_int(&n).and_then(|n| usize::try_from(n.checked_sub(1)?).ok());
                    if let Some(page) = at.and_then(|at| wall.pages.get(at)) {
                        wall.set_selected_page(Some(page));
                    }
                }),
                toggle_edit_mode_command: Command::new(this, Self::toggle_edit_mode),
                pick_media_command: Command::new(this, |wall: &Self| wall.media_pick_requested.raise(&wall.cart_target()))
                    .when(this, Self::can_edit_cell),
                pick_color_command: Command::with(this, |wall: &Self, hex: String| {
                    wall.edit_color.set(hex);
                }),
                apply_cell_command: Command::future(this, |wall: Rc<Self>| async move { wall.apply_cell().await })
                    .when(this, Self::can_edit_cell),
                clear_cell_command: Command::future(this, |wall: Rc<Self>| async move { wall.clear_cell().await })
                    .when(this, Self::can_edit_cell),
                set_grid_command: Command::future_with(this, |wall: Rc<Self>, spec: String| async move { wall.set_grid(&spec).await }),
                add_page_command: Command::new(this, Self::add_page),
                rename_page_command: Command::with(this, |wall: &Self, name: String| wall.rename_page(&name)),
                save_command: Command::future(this, |wall: Rc<Self>| async move {
                    if let Err(error) = wall.save_layout_raw().await {
                        wall.say(&format!("Cartoucheur non enregistré : {error}"), Severity::Warning, None);
                    }
                })
                .when(this, |wall: &Self| wall.is_dirty.get()),
            }
        });
        wall.mode.changed(&wall.this, |wall, mode| wall.on_mode_changed(*mode));
        clock.tick().on(&wall.this, Self::on_tick);
        wall
    }

    fn me(&self) -> Option<Rc<Self>> {
        self.this.upgrade()
    }

    // ---- volets

    pub fn pages(&self) -> &ObservableList<Rc<CartPageViewModel>> {
        &self.pages
    }

    /// Deux volets a l'ecran : le cartwall en montre deux et la station a au moins deux pages.
    pub fn has_two_panes(&self) -> bool {
        self.supports_two_panes && self.pages.len() >= 2
    }

    pub fn selected_page(&self) -> Option<Rc<CartPageViewModel>> {
        self.selected_page.get()
    }

    pub fn set_selected_page(&self, page: Option<Rc<CartPageViewModel>>) {
        let old = self.selected_page.get();
        if !self.selected_page.set(page.clone()) {
            return;
        }
        let Some(new) = page else { return };
        // La page passe a gauche alors qu'elle etait a droite : les deux volets echangent.
        if self.has_two_panes() && self.second_page.with(|second| second.as_ref() == Some(&new)) {
            let old = old.filter(|old| self.pages.index_of(old).is_some());
            self.second_page.set(old.or_else(|| self.first_other_than(Some(&new))));
        }
        self.engine.select_page(&new.id, new.cells.len() as i32, 0);
        self.editing_cell.set(None);
        self.panes_changed();
    }

    fn first_other_than(&self, page: Option<&Rc<CartPageViewModel>>) -> Option<Rc<CartPageViewModel>> {
        self.pages.with(|pages| pages.iter().find(|p| Some(*p) != page).cloned())
    }

    /// Page affichee dans un volet (`None` : volet absent).
    pub fn page_on(&self, pane: i32) -> Option<Rc<CartPageViewModel>> {
        match pane {
            0 => self.selected_page.get(),
            1 if self.has_two_panes() => self.second_page.get(),
            _ => None,
        }
    }

    /// Volet qui affiche une page.
    pub fn pane_of(&self, page_id: &str) -> Option<i32> {
        (0..2).find(|pane| self.page_on(*pane).is_some_and(|page| page.id == page_id))
    }

    /// Affiche une page dans un volet ; si l'autre volet l'affiche deja, les deux volets echangent leurs pages.
    pub fn show_page(&self, pane: i32, page: &Rc<CartPageViewModel>) {
        if self.pages.index_of(page).is_none() {
            return;
        }
        if pane == 0 {
            self.set_selected_page(Some(page.clone()));
            return;
        }
        let previous = self.second_page.get();
        if pane != 1 || !self.has_two_panes() || previous.as_ref() == Some(page) {
            return;
        }
        self.second_page.set(Some(page.clone()));
        if self.selected_page.get().as_ref() == Some(page) {
            self.set_selected_page(previous.or_else(|| self.first_other_than(Some(page))));
        }
        self.panes_changed();
    }

    /// Pages des deux volets prises en compte : moteur (un mur par volet), etats, touches ecrites.
    fn panes_changed(&self) {
        if let Some(second) = self.page_on(1) {
            self.engine.select_page(&second.id, second.cells.len() as i32, 1);
        }
        self.refresh_cells();
        self.refresh_keys();
    }

    /// Touches ecrites sur les cases a l'ecran, selon le systeme. Rien sur les cases qu'aucune touche ne joue.
    fn refresh_keys(&self) {
        for page in self.pages.to_vec() {
            let pane = self.pane_of(&page.id);
            for cell in page.cells.to_vec() {
                let gesture = pane.and_then(|pane| self.key_gesture_for(pane, cell.index));
                cell.key_label
                    .set(gesture.map(|g| shortcut_catalog::display(&g)).unwrap_or_default());
            }
        }
    }

    /// Geste (format des reglages, « Shift+F3 ») qui joue la case `index` (0 = premiere) du volet.
    pub fn key_gesture_for(&self, pane: i32, index: i32) -> Option<String> {
        let split = self.has_two_panes();
        match (pane, index) {
            (1, 0..12) if split => Some(format!("Shift+F{}", index + 1)),
            (0, 0..12) => Self::FUNCTION_ROW[index as usize].map(str::to_owned),
            (0, 12..24) if !split => Some(format!("Shift+F{}", index - 11)),
            _ => None,
        }
    }

    /// Touche n du clavier du poste (1–12 : F1–F12, 13–24 : Maj+F1–F12) : deux volets, la rangee F joue le volet de gauche et Maj la rangee du volet de droite ;
    /// un volet, la case n.
    pub fn trigger_key(&self, key: i32) {
        if !(1..=24).contains(&key) {
            return;
        }
        let (pane, index) = if self.has_two_panes() && key > 12 {
            (1, key - 13)
        } else {
            (0, key - 1)
        };
        if self.page_on(pane).is_some_and(|page| (index as usize) < page.cells.len()) {
            self.fire_cell(pane, index);
        }
    }

    // ---- mode, chargement

    pub fn mode_label(&self) -> &'static str {
        if self.is_solo() { "SOLO" } else { "MIX" }
    }

    pub fn is_solo(&self) -> bool {
        self.mode.get() == CartwallMode::Solo
    }

    pub fn is_mix(&self) -> bool {
        self.mode.get() == CartwallMode::Mix
    }

    pub fn colors(&self) -> Vec<String> {
        Self::PALETTE.map(str::to_owned).to_vec()
    }

    pub fn set_media_resolver(&self, resolver: Option<MediaResolver>) {
        self.media_resolver.replace(resolver);
    }

    fn resolver(&self) -> Option<MediaResolver> {
        self.media_resolver.borrow().clone()
    }

    /// Recherche dans la mediatheque pour remplir une case au clic ; sans elle, l'edition passe par le mode Éditer.
    pub fn set_media_searcher(&self, searcher: Option<MediaSearcher>) {
        self.media_searcher.replace(searcher);
        self.media_searcher_changed.raise();
    }

    /// Le poste edite directement : clic sur une case vide, depot, clic droit ; chaque changement s'enregistre tout de suite.
    pub fn direct_editing(&self) -> bool {
        self.media_searcher_changed.track();
        self.media_searcher.borrow().is_some()
    }

    /// Bandeau du poste, pose par la coquille.
    pub fn set_notify(&self, notify: Option<Notify>) {
        self.notify.replace(notify);
    }

    pub(crate) fn tell(&self, message: &str, severity: Severity, detail: Option<&str>) {
        let notify = self.notify.borrow().clone();
        if let Some(notify) = notify {
            notify(message, severity, detail);
        }
    }

    pub async fn load(self: Rc<Self>) -> Result<()> {
        let (store, station) = (self.store.clone(), self.station_id);
        let mut layout = match background(async move { store.load(station).await }).await {
            Ok(layout) => layout,
            // Disposition illisible : pas de cases, donc aucun geste qui l'ecraserait ; le bandeau dit pourquoi.
            Err(error) if self.direct_editing() => {
                self.say(&format!("Cartoucheur illisible : {error}"), Severity::Warning, None);
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        // Une disposition enregistree sans page laisserait un ecran sans une case a remplir : les pages par defaut, ecrites au premier geste.
        if layout.pages.is_empty() {
            layout.pages = CartwallLayout::standard().pages;
        }
        self.layout.replace(layout);
        // Les cases d'abord, sans attendre le telechargement des sons.
        self.engine.load(self.engine_layout(true));
        self.rebuild();
        if self.resolver().is_some() && !self.unresolved().is_empty() {
            self.reload_engine().await;
        }
        self.is_dirty.set(false);
        Ok(())
    }

    /// Carts de la base sans fichier lisible sur ce poste : identifiant et libelle.
    fn unresolved(&self) -> Vec<(i64, String)> {
        let (layout, paths) = (self.layout.borrow(), self.local_paths.borrow());
        let cells = layout.pages.iter().flat_map(|p| &p.cells);
        cells
            .filter_map(|c| Some((c.media_item_id?, c.label.clone())))
            .filter(|(id, _)| !paths.contains_key(id))
            .collect()
    }

    /// Charge le moteur avec la disposition ; les carts issus de la base recoivent le fichier rendu lisible depuis ce poste, demande une fois par media.
    async fn reload_engine(&self) {
        if let Some(resolve) = self.resolver() {
            for (id, label) in self.unresolved() {
                if self.local_paths.borrow().contains_key(&id) {
                    continue;
                }
                match resolve(id).await {
                    Ok(Some(media)) => {
                        self.local_paths.borrow_mut().insert(id, media.local_path);
                    }
                    Ok(None) => {
                        self.last_incident
                            .set(format!("Cart « {label} » : média n°{id} introuvable dans la base"));
                    }
                    Err(error) => {
                        self.last_incident
                            .set(format!("Cart « {label} » : média n°{id} illisible ({error})"));
                    }
                }
            }
        }
        self.engine.load(self.engine_layout(false));
        for pane in 0..2 {
            if let Some(page) = self.page_on(pane) {
                self.engine.select_page(&page.id, page.cells.len() as i32, pane);
            }
        }
    }

    /// Copie de la disposition pour le moteur, avec les fichiers lisibles depuis ce poste. `blank_unresolved` : les carts qui n'en ont pas encore restent vides au
    /// lieu de passer pour manquants (leur chemin est celui du serveur).
    fn engine_layout(&self, blank_unresolved: bool) -> CartwallLayout {
        let mut layout = self.layout.borrow().clone();
        if self.media_resolver.borrow().is_none() {
            return layout;
        }
        let paths = self.local_paths.borrow();
        for cell in layout.pages.iter_mut().flat_map(|p| &mut p.cells) {
            let Some(id) = cell.media_item_id else { continue };
            match paths.get(&id) {
                Some(local) => cell.file_path = Some(local.clone()),
                None if blank_unresolved => cell.file_path = None,
                None => {}
            }
        }
        layout
    }

    fn rebuild(&self) {
        let keep = self.selected_page.get().map(|p| p.id.clone());
        let keep_second = self.second_page.get().map(|p| p.id.clone());
        let (pages, mode) = {
            let layout = self.layout.borrow();
            let pages: Vec<_> = layout.pages.iter().map(|p| CartPageViewModel::new(p, &self.this)).collect();
            (pages, layout.mode)
        };
        self.pages.clear();
        self.pages.extend(pages);
        self.mode.set(mode);
        let with_id = |id: &Option<String>| self.pages.with(|pages| pages.iter().find(|p| Some(&p.id) == id.as_ref()).cloned());
        let left = with_id(&keep).or_else(|| self.pages.get(0));
        // Volet de droite : sa page si elle existe encore, sinon la premiere autre page (par defaut la page 2).
        let second = with_id(&keep_second).filter(|p| Some(p) != left.as_ref());
        self.second_page.set(
            self.has_two_panes()
                .then(|| second.or_else(|| self.first_other_than(left.as_ref())))
                .flatten(),
        );
        self.set_selected_page(left);
        self.refresh_cells();
    }

    fn on_mode_changed(&self, mode: CartwallMode) {
        self.engine.set_mode(mode);
        if self.layout.borrow().mode == mode {
            return;
        }
        self.layout.borrow_mut().mode = mode;
        self.is_dirty.set(true);
        // Le choix SOLO / MIX tient apres un redemarrage, comme le contenu des cases (un compte en lecture seule l'applique a ce poste seulement).
        if let Some(wall) = self.me().filter(|wall| wall.direct_editing() && wall.can_prepare.get()) {
            start(async move {
                if let Some(failure) = wall.save_layout().await {
                    wall.say(
                        &format!("SOLO / MIX vaut sur ce poste, sans être enregistré : {failure}"),
                        Severity::Warning,
                        None,
                    );
                }
            });
        }
    }

    fn shown_pages(&self) -> impl Iterator<Item = (Rc<CartPageViewModel>, i32)> {
        (0..2).filter_map(|pane| Some((self.page_on(pane)?, pane)))
    }

    fn refresh_cells(&self) {
        for (shown, _) in self.shown_pages() {
            let Some(page) = self.page_copy(&shown.id) else { continue };
            for vm in shown.cells.to_vec() {
                let cell = page.cell(vm.index);
                vm.has_content.set(cell.has_content());
                vm.label.set(cell.label);
                vm.color_hex.set(cell.color);
            }
        }
    }

    fn page_copy(&self, id: &str) -> Option<CartPage> {
        self.layout.borrow().pages.iter().find(|p| p.id == id).cloned()
    }

    fn change_page(&self, id: &str, change: impl FnOnce(&mut CartPage)) {
        if let Some(page) = self.layout.borrow_mut().pages.iter_mut().find(|p| p.id == id) {
            change(page);
        }
    }

    // ---- lecture

    pub(crate) fn cell_pressed(&self, cell: &Rc<CartCellViewModel>) {
        if self.is_edit_mode.get() {
            self.begin_edit(cell);
        } else if self.direct_editing() && cell.is_empty() {
            // Une case vide se remplit au clic, elle n'a rien a jouer.
            self.open_picker(cell);
        } else if let Some(pane) = self.pane_of(&cell.page_id) {
            self.fire_cell(pane, cell.index);
        }
    }

    /// Point d'entree unique du declenchement d'une case : clic, touches du clavier, console de studio passent ici. Joue la case `index` (0 = premiere) de la
    /// page du volet `pane` sur le moteur de cartwall de ce poste, ou la coupe en fondu si elle joue. Rend le refus, deja dit par un bandeau : case vide, fichier
    /// manquant, son encore en chemin.
    pub fn fire_cell(&self, pane: i32, index: i32) -> Option<String> {
        if self.direct_editing()
            && let Some(refusal) = self.why_not_playable(pane, index)
        {
            self.say(&refusal, Severity::Info, None);
            return Some(refusal);
        }
        self.engine.trigger(index, pane);
        None
    }

    fn why_not_playable(&self, pane: i32, index: i32) -> Option<String> {
        let cell = usize::try_from(index).ok().and_then(|at| self.page_on(pane)?.cells.get(at));
        let Some(cell) = cell else {
            return Some(format!("Aucune case {} sur cette page du cartoucheur.", index + 1));
        };
        let label = cell.label.get();
        match self.engine.status(index, pane).state {
            CartState::Error => Some(format!(
                "« {label} » ne peut pas jouer : fichier manquant ou illisible sur ce poste."
            )),
            CartState::Empty if cell.is_empty() => Some(format!(
                "Rien à jouer sur {} : la case est vide. Elle se remplit dans le Cartoucheur.",
                cell.place()
            )),
            CartState::Empty => Some(format!("« {label} » arrive sur ce poste : réessayez dans un instant.")),
            _ => None,
        }
    }

    fn has_cell(&self, one_based: i32) -> bool {
        let index = usize::try_from(one_based.saturating_sub(1)).ok();
        index
            .zip(self.selected_page.get())
            .is_some_and(|(index, page)| index < page.cells.len())
    }

    /// Console de studio en mode suivi : demarre la case si elle ne joue pas deja. Rend la phrase de refus.
    pub fn start_cart(&self, one_based: i32) -> Option<String> {
        if !self.has_cell(one_based) {
            return Some(format!("case {one_based} hors de la page affichée"));
        }
        match self.engine.status(one_based - 1, 0).state {
            CartState::Playing => None,
            CartState::Empty => Some(format!("case {one_based} vide")),
            _ => self.fire_cell(0, one_based - 1),
        }
    }

    /// Console de studio en mode suivi : arrete (fondu) la case si elle joue ; rien sinon.
    pub fn stop_cart(&self, one_based: i32) -> Option<String> {
        if !self.has_cell(one_based) {
            return Some(format!("case {one_based} hors de la page affichée"));
        }
        if self.engine.status(one_based - 1, 0).state == CartState::Playing {
            self.engine.stop(one_based - 1, true, 0);
        }
        None
    }

    fn on_tick(&self, _tick: &Tick) {
        while let Some((message, severity, detail)) = { self.notices.borrow_mut().pop_front() } {
            self.tell(&message, severity, detail.as_deref());
        }
        if self.selected_page.get().is_none() {
            return;
        }
        let mut playing = Vec::new();
        for (page, pane) in self.shown_pages() {
            for cell in page.cells.to_vec() {
                let status = self.engine.status(cell.index, pane);
                cell.state.set(status.state);
                let shown = match status.state {
                    CartState::Playing => Some(status.remaining_ms),
                    _ => Some(status.duration_ms).filter(|ms| cell.has_content.get() && *ms > 0),
                };
                let shown = shown.map(|ms| time_text::duration(TimeSpan::from_millis(ms.into())));
                cell.remaining_text.set(shown.unwrap_or_default());
                if status.state == CartState::Playing {
                    playing.push(cell);
                }
            }
        }
        self.playing_summary.set(playing.first().map_or_else(String::new, |first| {
            let what = format!("{} {}", first.label.get(), first.remaining_text.get());
            if playing.len() == 1 {
                format!("CART {what}")
            } else {
                format!("{} CARTS · {what}", playing.len())
            }
        }));
        let latency = self.engine.last_trigger_latency_ms();
        let text = if latency > 0.0 {
            format!("{} ms", numbers::french_fixed(latency, 1))
        } else {
            String::new()
        };
        self.latency_text.set(text);
        self.is_latency_high.set(latency >= Self::HIGH_LATENCY_MS);
    }

    // ---- gestes directs : remplir, remplacer, retirer une case

    pub fn has_playing(&self) -> bool {
        !self.playing_summary.with(String::is_empty)
    }

    pub fn is_picker_open(&self) -> bool {
        self.picker.with(Option::is_some)
    }

    /// Dit au prochain tic de l'horloge.
    fn say(&self, message: &str, severity: Severity, detail: Option<&str>) {
        self.notices
            .borrow_mut()
            .push_back((message.to_owned(), severity, detail.map(str::to_owned)));
    }

    fn on_engine_incident(&self, message: &str) {
        self.last_incident.set(message);
        // Un fichier manquant revient a chaque rechargement du moteur : dit une fois par session. La case le montre deja (MANQUANT).
        if self.direct_editing() && self.incidents_said.borrow_mut().insert(message.to_owned()) {
            self.say(&message.replace("Cartwall", "Cart"), Severity::Warning, None);
        }
    }

    /// Ce qui interdit de changer une case : un compte en lecture seule, un cart a l'antenne (son libelle et son son ne se separent pas).
    fn why_not_editable(&self, cell: &CartCellViewModel) -> Option<String> {
        if !self.can_prepare.get() {
            return Some("Ce compte est en lecture seule : préparer le cartoucheur demande le droit « Modifier le cartwall ».".to_owned());
        }
        let is_playing = self
            .pane_of(&cell.page_id)
            .is_some_and(|pane| self.engine.status(cell.index, pane).state == CartState::Playing);
        is_playing.then(|| {
            format!(
                "« {} » est à l'antenne : arrêtez-le avant de changer {}.",
                cell.label.get(),
                cell.place()
            )
        })
    }

    /// Clic sur une case vide, clic droit « Choisir un son… » ou « Remplacer le son… » : recherche dans la mediatheque, ou le refus ecrit.
    pub fn open_picker(&self, cell: &Rc<CartCellViewModel>) {
        if let Some(refusal) = self.why_not_editable(cell) {
            self.say(&refusal, Severity::Warning, None);
            return;
        }
        let search = self.media_searcher.borrow().clone();
        if let Some((search, wall)) = search.zip(self.me()) {
            self.picker.set(Some(CartPickerViewModel::new(&wall, cell.clone(), search)));
        }
    }

    pub fn close_picker(&self) {
        self.picker.set(None);
    }

    /// Place un element de la mediatheque sur une case et l'enregistre tout de suite. Rend le refus : la case n'a alors pas change. La disposition garde le chemin
    /// de la base ; le moteur recoit le fichier rendu lisible depuis ce poste.
    pub async fn place_media(&self, cell: &CartCellViewModel, media_item_id: i64) -> Option<String> {
        if let Some(refusal) = self.why_not_editable(cell) {
            return Some(refusal);
        }
        let Some(resolve) = self.resolver() else {
            return Some("Médiathèque indisponible sur ce poste.".to_owned());
        };
        if self.page_copy(&cell.page_id).is_none() {
            return Some("Cette page du cartoucheur n'existe plus.".to_owned());
        }
        let _placing = Placing::new(cell);
        let media = match resolve(media_item_id).await {
            Ok(Some(media)) => media,
            Ok(None) => return Some("Élément introuvable dans la base, ou fichier manquant.".to_owned()),
            Err(error) => return Some(format!("Élément illisible depuis ce poste : {error}")),
        };
        // Le fichier a pu mettre du temps a arriver : le cart peut etre parti entre-temps.
        if let Some(late) = self.why_not_editable(cell) {
            return Some(late);
        }
        let Some(before) = self.page_copy(&cell.page_id).map(|page| page.cell(cell.index)) else {
            return Some("Cette page du cartoucheur n'existe plus.".to_owned());
        };
        self.local_paths.borrow_mut().insert(media.id, media.local_path.clone());
        let color = if before.has_content() {
            before.color.clone()
        } else {
            color_of(media.kind).to_owned()
        };
        let placed = CartCell {
            label: media.title.clone(),
            color,
            ..with_media(before.clone(), &media)
        };
        self.change_page(&cell.page_id, |page| page.set(placed));
        self.commit(&cell.page_id, before).await
    }

    /// Depot de lignes de la mediatheque : la premiere sur la case visee (remplacer se confirme, ce qui y etait est perdu), les suivantes sur les cases vides
    /// d'apres, sur la meme page. Le resultat et les refus s'ecrivent dans un bandeau.
    pub async fn drop_media(&self, cell: &Rc<CartCellViewModel>, media_item_ids: &[i64]) {
        if media_item_ids.is_empty() {
            return;
        }
        if let Some(refusal) = self.why_not_editable(cell) {
            self.say(&refusal, Severity::Warning, None);
            return;
        }
        let place = cell.place();
        if cell.has_content.get() {
            let question = format!("Remplacer « {} » ?", cell.label.get());
            let detail = format!("Le son déposé prend la place du son de {place}. Le fichier reste dans la médiathèque.");
            if !self
                .dialogs
                .confirm(ConfirmRequest::destructive(question, detail, "Remplacer"))
                .await
            {
                return;
            }
        }
        let mut targets = vec![cell.clone()];
        if let Some(page) = self.pages.with(|pages| pages.iter().find(|p| p.id == cell.page_id).cloned()) {
            targets.extend(page.cells.to_vec().into_iter().filter(|c| c.index > cell.index && c.is_empty()));
        }
        let mut placed = 0;
        for (id, target) in media_item_ids.iter().zip(targets) {
            if let Some(failure) = self.place_media(&target, *id).await {
                self.say(&failure, Severity::Warning, None);
                if placed == 0 {
                    return;
                }
                break;
            }
            placed += 1;
        }
        let wanted = media_item_ids.len();
        if wanted == 1 {
            self.say(&format!("« {} » placé sur {place}", cell.label.get()), Severity::Ok, None);
        } else if placed == wanted {
            self.say(&format!("{placed} sons placés à partir de {place}"), Severity::Ok, None);
        } else {
            let left = format!("{placed} sons placés sur {wanted} : plus de case vide après {place} sur cette page.");
            self.say(&left, Severity::Warning, None);
        }
    }

    /// Un refus dit par un bandeau sans passer par une case (depot d'autre chose qu'un element de la mediatheque).
    pub fn refuse(&self, message: &str, detail: Option<&str>) {
        self.say(message, Severity::Warning, detail);
    }

    /// Retire le son d'une case, apres confirmation : ce qui y etait est perdu ; le fichier reste dans la mediatheque.
    pub async fn remove(&self, cell: &CartCellViewModel) {
        if cell.is_empty() {
            return;
        }
        if let Some(refusal) = self.why_not_editable(cell) {
            self.say(&refusal, Severity::Warning, None);
            return;
        }
        if self.page_copy(&cell.page_id).is_none() {
            return;
        }
        let (label, place) = (cell.label.get(), cell.place());
        let request = ConfirmRequest::destructive(
            format!("Retirer « {label} » de {place} ?"),
            "La case redevient vide. Le fichier reste dans la médiathèque.",
            "Retirer",
        );
        if !self.dialogs.confirm(request).await {
            return;
        }
        let Some(before) = self.page_copy(&cell.page_id).map(|page| page.cell(cell.index)) else {
            return;
        };
        self.change_page(&cell.page_id, |page| page.clear(cell.index));
        match self.commit(&cell.page_id, before).await {
            Some(failure) => self.say(&failure, Severity::Warning, None),
            None => self.say(&format!("« {label} » retiré de {place}"), Severity::Ok, None),
        }
    }

    /// Enregistre d'abord : une ecriture refusee laisse la case comme elle etait, le moteur et l'ecran ne la voient jamais. Rend la phrase du refus.
    async fn commit(&self, page_id: &str, before: CartCell) -> Option<String> {
        self.is_dirty.set(true);
        let failure = self.save_layout().await;
        if failure.is_some() {
            self.change_page(page_id, |page| {
                page.clear(before.index);
                page.set(before);
            });
        }
        self.reload_engine().await;
        self.refresh_cells();
        failure
    }

    /// Une ecriture a la fois : le serveur recoit la disposition entiere, une ancienne ne doit pas passer apres une recente.
    async fn save_layout_raw(&self) -> Result<()> {
        let _one_at_a_time = self.save_gate.lock().await;
        let (store, station, layout) = (self.store.clone(), self.station_id, self.layout.borrow().clone());
        background(async move { store.save(station, &layout).await }).await?;
        self.is_dirty.set(false);
        Ok(())
    }

    async fn save_layout(&self) -> Option<String> {
        match self.save_layout_raw().await {
            Ok(()) => None,
            Err(Error::Api(refusal)) if refusal.status == 403 => {
                Some("Le serveur refuse : ce compte n'a pas le droit « Modifier le cartwall ». Rien n'a changé.".to_owned())
            }
            Err(error) => Some(format!("Non enregistré, la case n'a pas changé : {error}")),
        }
    }

    // ---- edition

    fn toggle_edit_mode(&self) {
        self.is_edit_mode.set(!self.is_edit_mode.get());
        if !self.is_edit_mode.get() {
            self.editing_cell.set(None);
        }
    }

    fn begin_edit(&self, cell: &Rc<CartCellViewModel>) {
        if let Some(previous) = self.editing_cell.get() {
            previous.is_editing.set(false);
        }
        self.editing_cell.set(Some(cell.clone()));
        cell.is_editing.set(true);
        let Some(edited) = self.edited_page().map(|page| page.cell(cell.index)) else {
            return;
        };
        let label = match (&edited.media_title, edited.media_item_id) {
            (Some(title), _) => title.clone(),
            (None, Some(id)) => format!("Média n°{id}"),
            (None, None) => match edited.file_path.as_deref().filter(|p| !p.is_empty()) {
                Some(path) => path.rsplit(['/', '\\']).next().unwrap_or_default().to_owned(),
                None => "Aucun média".to_owned(),
            },
        };
        self.edit_label.set(edited.label);
        self.edit_color.set(edited.color);
        self.edit_file_path.set(edited.file_path.unwrap_or_default());
        self.edit_fade_ms.set(edited.fade_out_ms);
        self.edit_loop.set(edited.r#loop);
        self.edit_media.replace(None);
        self.edit_media_item_id.set(edited.media_item_id);
        self.edit_media_label.set(label);
    }

    fn can_edit_cell(&self) -> bool {
        self.is_edit_mode.get() && self.editing_cell.with(Option::is_some)
    }

    fn edited_page_id(&self) -> Option<String> {
        let of_cell = self.editing_cell.get().map(|cell| cell.page_id.clone()).filter(|id| !id.is_empty());
        of_cell.or_else(|| self.selected_page.get().map(|page| page.id.clone()))
    }

    /// Page de la disposition qui contient la case en edition (elle peut etre dans l'un ou l'autre volet).
    fn edited_page(&self) -> Option<CartPage> {
        self.page_copy(&self.edited_page_id()?)
    }

    /// Cible d'insertion « cart en edition » pour le navigateur de mediatheque.
    pub fn cart_target(&self) -> Rc<dyn MediaInsertTarget> {
        Rc::new(CartInsertTarget(self.this.clone()))
    }

    /// Place un media de la base sur le cart en edition et l'applique tout de suite. Rend le message a afficher.
    pub async fn assign_media(&self, media_item_id: i64) -> Option<String> {
        if !self.can_edit_cell() {
            return Some("Passez en mode Éditer et choisissez une case du cartwall.".to_owned());
        }
        let Some(resolve) = self.resolver() else {
            return Some("Médiathèque indisponible sur ce poste.".to_owned());
        };
        let media = match resolve(media_item_id).await {
            Ok(Some(media)) => media,
            Ok(None) => return Some("Média introuvable dans la base, ou fichier manquant.".to_owned()),
            Err(error) => return Some(format!("Média illisible depuis ce poste : {error}")),
        };
        self.local_paths.borrow_mut().insert(media.id, media.local_path.clone());
        self.edit_media_item_id.set(Some(media.id));
        self.edit_file_path.set(media.source_path.clone());
        self.edit_media_label.set(time_text::item_label(&media.artist, &media.title));
        if self.edit_label.with(|label| label.trim().is_empty()) {
            self.edit_label.set(media.title.clone());
        }
        self.edit_media.replace(Some(media));
        self.apply_cell().await;
        None
    }

    async fn apply_cell(&self) {
        let Some((cell, page_id)) = self.editing_cell.get().zip(self.edited_page_id()) else {
            return;
        };
        let Some(old) = self.page_copy(&page_id).map(|page| page.cell(cell.index)) else {
            return;
        };
        // Le media ne change que par la mediatheque ; libelle, couleur, fondu et boucle se modifient a part.
        let media = self.edit_media.borrow().clone().filter(|m| Some(m.id) != old.media_item_id);
        let changed = CartCell {
            label: self.edit_label.with(|label| label.trim().to_owned()),
            color: self.edit_color.get(),
            fade_out_ms: self.edit_fade_ms.get().clamp(0, 30_000),
            r#loop: self.edit_loop.get(),
            ..match media {
                Some(media) => with_media(old, &media),
                None => old,
            }
        };
        self.change_page(&page_id, |page| page.set(changed));
        self.is_dirty.set(true);
        self.reload_engine().await;
        self.refresh_cells();
    }

    async fn clear_cell(&self) {
        let Some((cell, page_id)) = self.editing_cell.get().zip(self.edited_page_id()) else {
            return;
        };
        self.change_page(&page_id, |page| page.clear(cell.index));
        self.edit_label.set("");
        self.edit_file_path.set("");
        self.edit_media_item_id.set(None);
        self.edit_media_label.set("Aucun média");
        self.edit_media.replace(None);
        self.is_dirty.set(true);
        self.reload_engine().await;
        self.refresh_cells();
    }

    /// « 4x3 », « 6x4 »…
    async fn set_grid(&self, spec: &str) {
        let size = spec.split_once('x').and_then(|(c, r)| text::parse_int(c).zip(text::parse_int(r)));
        let Some(((columns, rows), page)) = size.zip(self.selected_page.get()) else {
            return;
        };
        self.change_page(&page.id, |page| {
            page.columns = columns.clamp(1, 12);
            page.rows = rows.clamp(1, 12);
            let capacity = page.capacity();
            page.cells.retain(|c| c.index < capacity);
        });
        self.is_dirty.set(true);
        self.reload_engine().await;
        self.rebuild();
    }

    fn add_page(&self) {
        {
            let mut layout = self.layout.borrow_mut();
            let name = format!("PAGE {}", layout.pages.len() + 1);
            layout.pages.push(CartPage {
                name,
                ..CartPage::default()
            });
        }
        self.is_dirty.set(true);
        self.rebuild();
        self.set_selected_page(self.pages.with(|pages| pages.last().cloned()));
    }

    fn rename_page(&self, name: &str) {
        let name = text::upper(name.trim());
        if let Some(page) = self.selected_page.get().filter(|_| !name.is_empty()) {
            self.change_page(&page.id, |page| page.name.clone_from(&name));
            page.name.set(name);
            self.is_dirty.set(true);
        }
    }
}

fn with_media(cell: CartCell, media: &CartMedia) -> CartCell {
    CartCell {
        media_item_id: Some(media.id),
        media_title: Some(time_text::item_label(&media.artist, &media.title)),
        file_path: Some(media.source_path.clone()),
        kind: media.kind,
        duration_ms: media.duration_ms,
        cues: media.cues.clone(),
        ..cell
    }
}

/// Couleur d'une case neuve : celle de sa nature, pour qu'une page se lise d'un coup d'oeil.
fn color_of(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Jingle | ItemKind::Id | ItemKind::Sweeper => "#C9A227",
        ItemKind::Ad => "#D95F8B",
        ItemKind::Bed => "#38B2AC",
        ItemKind::Music => "#4A90E2",
        ItemKind::News => "#A06BE0",
        _ => "#7A8A99",
    }
}

/// Cible « cart en edition » du navigateur de mediatheque : un seul bouton, PLACER SUR LE CART, applique tout de suite.
struct CartInsertTarget(Weak<CartwallViewModel>);

impl MediaInsertTarget for CartInsertTarget {
    fn label(&self) -> String {
        match self.0.upgrade().and_then(|wall| wall.editing_cell.get()) {
            Some(cell) if cell.has_key() => format!("cart {}", cell.key_label.get()),
            Some(cell) => format!("case {}", cell.index + 1),
            None => "cart".to_owned(),
        }
    }

    fn next_label(&self) -> String {
        "PLACER SUR LE CART".to_owned()
    }

    fn supports_end(&self) -> bool {
        false
    }

    fn can_insert(&self) -> bool {
        self.0.upgrade().is_some_and(|wall| wall.can_edit_cell())
    }

    fn confirmation(&self, title: &str, _at_end: bool) -> String {
        format!("« {title} » placé sur le {}", self.label())
    }

    fn insert(&self, media_item_id: i64, _at_end: bool) -> Answer<Option<String>> {
        let wall = self.0.clone();
        Box::pin(async move { wall.upgrade()?.assign_media(media_item_id).await })
    }
}
