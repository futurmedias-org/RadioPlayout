//! Le poste entier, avec sa vraie racine de composition, sans carte son ni ecran : ses fenetres sont en memoire et une horloge manuelle le fait avancer.

// Chaque fichier de test ne se sert que d'une partie de ce module.
#![allow(dead_code)]

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    path::PathBuf,
    rc::{Rc, Weak},
    time::{Duration, Instant},
};

use radio_audio::TimeSpan;
use radio_client_core::ClientConfig;
use radio_client_desktop::{
    application,
    composition::app_host::{AppHost, HostOptions},
    views::{
        container_of, descendants, items,
        shell::{
            desk::Desk,
            window_system::{OpenWindow, WindowSystem},
        },
    },
};
use radio_client_presentation::{
    abstractions::{BrowserLauncher, flush_disk},
    services::ManualUiClock,
    shell::ShellViewModel,
    view_models::MainViewModel,
};
use radio_ui::{
    WindowRequest,
    input::{FocusMethod, Gesture, Modifiers, PointerButton},
    model::{Dispatcher, ToValue},
    registry::{properties as p, types as t},
    tree::{ElementId, Tree},
    ui::Ui,
    value::{Point, Size, enums::WindowState},
    window::{PixelRect, ScreenInfo, WindowOptions, WindowPlace},
};
use url::Url;
use uuid::Uuid;

/// Au-dela, une reponse attendue ne viendra plus. Large : la machine des tests est partagee.
const PATIENCE: Duration = Duration::from_secs(60);
const FRAME: Duration = Duration::from_millis(40);

/// Dossier de travail jetable.
pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("radio-client-desktop-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    pub fn settings(&self) -> PathBuf {
        self.0.join("client.json")
    }

    pub fn write(&self, change: impl FnOnce(&mut ClientConfig)) {
        let mut config = ClientConfig::default();
        config.storage_path = Some(self.settings());
        change(&mut config);
        config.save(None).unwrap();
    }

    pub fn read(&self) -> ClientConfig {
        flush_disk();
        ClientConfig::load(Some(&self.settings()))
    }
}

impl Default for Scratch {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        flush_disk();
        _ = std::fs::remove_dir_all(&self.0);
    }
}

type Work = Box<dyn FnOnce(&HeadlessWindow)>;

/// Une fenetre en memoire. Comme dans le poste, ce qu'on lui demande est fait a la fin du tour.
pub struct HeadlessWindow {
    pub tree: RefCell<Tree>,
    options: RefCell<WindowOptions>,
    is_open: Cell<bool>,
    is_active: Cell<bool>,
    place: Cell<WindowPlace>,
    work: RefCell<VecDeque<Work>>,
    owner: Weak<Headless>,
}

impl HeadlessWindow {
    fn later(&self, work: impl FnOnce(&Self) + 'static) {
        self.work.borrow_mut().push_back(Box::new(work));
    }

    pub fn is_open(&self) -> bool {
        self.is_open.get()
    }

    pub fn is_active(&self) -> bool {
        self.is_active.get()
    }

    pub fn state(&self) -> WindowState {
        self.tree.borrow().window_state()
    }

    pub fn place(&self) -> WindowPlace {
        self.place.get()
    }

    /// L'exploitant deplace ou redimensionne la fenetre.
    pub fn move_to(&self, x: i32, y: i32, width: f64, height: f64) {
        self.place.set(WindowPlace {
            x,
            y,
            width,
            height,
            ..self.place.get()
        });
        self.placed();
    }

    fn size(&self) -> Size {
        Size::new(self.place.get().width, self.place.get().height)
    }

    fn placed(&self) {
        if let Some(run) = &self.options.borrow().on_placed {
            run(self.place.get());
        }
    }

    fn turn(&self, now: Duration) {
        let mut tree = self.tree.borrow_mut();
        tree.tick(now);
        tree.layout(self.size());
        tree.tick(now);
        for request in tree.take_window_requests() {
            match request {
                WindowRequest::Close => self.later(Self::ask_to_close),
                WindowRequest::Activate => self.later(Self::take_keyboard),
                WindowRequest::Move => {}
            }
        }
        let state = tree.window_state();
        drop(tree);
        if state != self.place.get().state {
            self.place.set(WindowPlace { state, ..self.place.get() });
            self.placed();
        }
    }

    /// L'exploitant ferme la fenetre.
    pub fn ask_to_close(&self) {
        let is_allowed = self.options.borrow().on_closing.as_ref().is_none_or(|run| run());
        if is_allowed {
            self.finish();
        }
    }

    fn finish(&self) {
        if self.is_open.replace(false) {
            self.is_active.set(false);
            let closed = self.options.borrow_mut().on_closed.take();
            if let Some(closed) = closed {
                closed();
            }
        }
    }

    /// Le systeme donne le clavier a la fenetre.
    pub fn take_keyboard(&self) {
        if self.is_active.replace(true) {
            return;
        }
        let Some(owner) = self.owner.upgrade() else { return };
        for other in owner.open_windows() {
            if !std::ptr::eq(&*other, self) && other.is_active.replace(false) {
                other.tree.borrow_mut().window_deactivated();
                other.placed();
            }
        }
        self.placed();
    }

    // ---- gestes

    pub fn key(&self, gesture: &str) -> bool {
        let gesture = Gesture::parse(gesture).unwrap_or_else(|| panic!("geste illisible : {gesture}"));
        let mut tree = self.tree.borrow_mut();
        let handled = tree.key_down(gesture.key, gesture.modifiers);
        tree.key_up(gesture.key, gesture.modifiers);
        handled
    }

    pub fn write(&self, text: &str) {
        self.tree.borrow_mut().text_input(text);
    }

    pub fn find(&self, name: &str) -> Option<ElementId> {
        let tree = self.tree.borrow();
        let root = tree.root()?;
        descendants(&tree, root).find(|id| tree.element(*id).name.as_deref() == Some(name))
    }

    pub fn named(&self, name: &str) -> ElementId {
        self.find(name).unwrap_or_else(|| panic!("« {name} » introuvable"))
    }

    /// Une vue de cette classe est a l'ecran.
    pub fn shows(&self, class: &str) -> bool {
        self.view(class).is_some()
    }

    pub fn view(&self, class: &str) -> Option<ElementId> {
        let tree = self.tree.borrow();
        let root = tree.root()?;
        descendants(&tree, root)
            .find(|id| &*tree.registry().type_info(tree.element(*id).type_id).name == class && tree.is_effectively_visible(*id))
    }

    /// Textes affiches.
    pub fn texts(&self) -> Vec<String> {
        let tree = self.tree.borrow();
        let Some(root) = tree.root() else { return Vec::new() };
        let shown =
            |id: &ElementId| tree.is_effectively_visible(*id) && &*tree.registry().type_info(tree.element(*id).type_id).name == "TextBlock";
        descendants(&tree, root)
            .filter(shown)
            .filter_map(|id| tree.value(id, p::TEXT).as_text().map(str::to_owned))
            .collect()
    }

    /// Textes des fenetres surgies : menus, listes deroulantes, bulles.
    pub fn popup_texts(&self) -> Vec<String> {
        self.popup_labels().into_iter().map(|(_, _, text)| text).collect()
    }

    fn popup_labels(&self) -> Vec<(ElementId, ElementId, String)> {
        let tree = self.tree.borrow();
        let mut found = Vec::new();
        for window in tree.windows().into_iter().skip(1) {
            for id in descendants(&tree, window) {
                let is_text = matches!(
                    &*tree.registry().type_info(tree.element(id).type_id).name,
                    "TextBlock" | "AccessText"
                );
                if let Some(text) = tree
                    .value(id, p::TEXT)
                    .as_text()
                    .filter(|_| is_text && tree.is_effectively_visible(id))
                {
                    found.push((window, id, text.to_owned()));
                }
            }
        }
        found
    }

    #[track_caller]
    pub fn click_popup_text(&self, wanted: &str) {
        let labels = self.popup_labels();
        let Some((window, id, _)) = labels.iter().find(|(_, _, text)| text == wanted) else {
            panic!("« {wanted} » absent de {labels:?}");
        };
        let at = self.at(*id, 0.5, 0.5);
        let mut tree = self.tree.borrow_mut();
        tree.pointer_moved(*window, at, Modifiers::NONE);
        tree.pointer_pressed(*window, at, PointerButton::Left, Modifiers::NONE);
        tree.pointer_released(*window, at, PointerButton::Left, Modifiers::NONE);
    }

    /// Clic droit.
    pub fn right_click(&self, id: ElementId) {
        let at = self.at(id, 0.5, 0.5);
        let mut tree = self.tree.borrow_mut();
        let window = tree.root().unwrap();
        tree.pointer_moved(window, at, Modifiers::NONE);
        tree.pointer_pressed(window, at, PointerButton::Right, Modifiers::NONE);
        tree.pointer_released(window, at, PointerButton::Right, Modifiers::NONE);
    }

    /// Clique sur ce qui montre ce texte.
    #[track_caller]
    pub fn click_text(&self, wanted: &str) {
        let found = {
            let tree = self.tree.borrow();
            let is_shown = |id: &ElementId| tree.value(*id, p::TEXT).as_text() == Some(wanted) && tree.is_effectively_visible(*id);
            descendants(&tree, tree.root().unwrap()).filter(is_shown).last()
        };
        self.click(found.unwrap_or_else(|| panic!("« {wanted} » n'est pas à l'écran")));
    }

    /// Un point d'un element, en fraction de sa taille.
    pub fn at(&self, id: ElementId, x: f64, y: f64) -> Point {
        let bounds = self.tree.borrow().window_bounds(id);
        Point::new(bounds.x + bounds.width * x, bounds.y + bounds.height * y)
    }

    pub fn move_mouse(&self, at: Point) {
        let mut tree = self.tree.borrow_mut();
        let window = tree.root().unwrap();
        tree.pointer_moved(window, at, Modifiers::NONE);
    }

    pub fn press(&self, at: Point) {
        self.press_with(at, Modifiers::NONE);
    }

    pub fn press_with(&self, at: Point, modifiers: Modifiers) {
        let mut tree = self.tree.borrow_mut();
        let window = tree.root().unwrap();
        tree.pointer_moved(window, at, modifiers);
        tree.pointer_pressed(window, at, PointerButton::Left, modifiers);
    }

    pub fn release(&self, at: Point) {
        let mut tree = self.tree.borrow_mut();
        let window = tree.root().unwrap();
        tree.pointer_released(window, at, PointerButton::Left, Modifiers::NONE);
    }

    pub fn click(&self, id: ElementId) {
        let at = self.at(id, 0.5, 0.5);
        self.press(at);
        self.release(at);
    }

    /// Un double clic.
    pub fn double_click(&self, id: ElementId) {
        self.click(id);
        self.click(id);
    }

    /// Attrape un point et le mene a un autre, sans lacher.
    pub fn drag(&self, from: Point, to: Point) {
        self.press(from);
        // Au-dela du seuil d'abord, comme une main.
        self.move_mouse(Point::new(from.x + 4.0, from.y + if to.y > from.y { 12.0 } else { -12.0 }));
        self.move_mouse(to);
    }

    /// Premier element visible sous un autre qui a cette classe.
    pub fn within(&self, id: ElementId, class: &str) -> Option<ElementId> {
        let tree = self.tree.borrow();
        descendants(&tree, id).find(|id| tree.has_class(*id, class) && tree.is_effectively_visible(*id))
    }

    /// Ligne construite d'une liste, qui montre cet objet.
    #[track_caller]
    pub fn row(&self, list: ElementId, item: &impl ToValue) -> ElementId {
        let (tree, item) = (self.tree.borrow(), item.to_value());
        let is_row = |id: &ElementId| {
            tree.is_a(*id, t::DATA_GRID_ROW) && tree.value(*id, p::DATA_CONTEXT) == item && tree.is_effectively_visible(*id)
        };
        let row = container_of(&tree, list, &item).or_else(|| descendants(&tree, list).find(is_row));
        row.expect("ligne hors de l'écran")
    }

    /// Premier element visible qui montre cet objet.
    #[track_caller]
    pub fn showing(&self, item: &impl ToValue) -> ElementId {
        let (tree, item) = (self.tree.borrow(), item.to_value());
        let is_shown =
            |id: &ElementId| tree.value(*id, p::DATA_CONTEXT) == item && tree.is_effectively_visible(*id) && tree.bounds(*id).height > 0.0;
        descendants(&tree, tree.root().unwrap())
            .find(is_shown)
            .expect("rien ne montre cet objet")
    }

    /// Classes de depot posees sur les lignes d'une liste, et leur rang.
    pub fn drop_marks(&self, list: ElementId) -> Vec<(usize, &'static str)> {
        let tree = self.tree.borrow();
        let count = items(&tree, list).len();
        let rows = (0..count).filter_map(|index| Some((index, tree.container_at(list, index)?)));
        rows.flat_map(|(index, row)| {
            let classes = ["dropbefore", "dropafter", "dropno"]
                .into_iter()
                .filter(|class| tree.has_class(row, class));
            classes.map(|class| (index, class)).collect::<Vec<_>>()
        })
        .collect()
    }

    pub fn text(&self, id: ElementId) -> String {
        self.tree.borrow().value(id, p::TEXT).as_text().unwrap_or_default().to_owned()
    }

    pub fn focus(&self, id: ElementId) {
        self.tree.borrow_mut().focus(id, FocusMethod::Pointer, Modifiers::NONE);
    }

    pub fn is_focus_within(&self, id: ElementId) -> bool {
        self.tree.borrow().is_focus_within(id)
    }

    pub fn is_enabled(&self, id: ElementId) -> bool {
        let tree = self.tree.borrow();
        std::iter::once(id)
            .chain(tree.visual_ancestors(id))
            .all(|id| tree.bool(id, p::IS_ENABLED))
    }

    pub fn focused_name(&self) -> Option<String> {
        let tree = self.tree.borrow();
        tree.element(tree.focused()?).name.as_deref().map(str::to_owned)
    }

    pub fn has_class(&self, id: ElementId, class: &str) -> bool {
        self.tree.borrow().has_class(id, class)
    }
}

struct Handle(Rc<HeadlessWindow>);

impl OpenWindow for Handle {
    fn run(&self, run: Box<dyn FnOnce(&mut Tree)>) {
        self.0.later(move |window| run(&mut window.tree.borrow_mut()));
    }

    fn activate(&self) {
        self.0.later(HeadlessWindow::take_keyboard);
    }

    fn request_close(&self) {
        self.0.later(HeadlessWindow::ask_to_close);
    }

    fn close(&self) {
        self.0.later(HeadlessWindow::finish);
    }

    fn is_active(&self) -> bool {
        self.0.is_active()
    }

    fn screen(&self) -> Option<ScreenInfo> {
        let place = self.0.place();
        self.0
            .owner
            .upgrade()?
            .screens
            .borrow()
            .iter()
            .find(|s| s.bounds.contains(place.x, place.y))
            .copied()
    }
}

/// Les fenetres et les ecrans d'un poste d'essai.
pub struct Headless {
    this: Weak<Self>,
    windows: RefCell<Vec<Rc<HeadlessWindow>>>,
    pub screens: RefCell<Vec<ScreenInfo>>,
}

pub fn screen(x: i32, width: i32, height: i32) -> ScreenInfo {
    let bounds = PixelRect { x, y: 0, width, height };
    ScreenInfo {
        bounds,
        work_area: bounds,
        scale: 1.0,
        is_primary: x == 0,
    }
}

impl Headless {
    pub fn new(screens: Vec<ScreenInfo>) -> Rc<Self> {
        Rc::new_cyclic(|this| Self {
            this: this.clone(),
            windows: RefCell::default(),
            screens: RefCell::new(screens),
        })
    }

    pub fn open_windows(&self) -> Vec<Rc<HeadlessWindow>> {
        self.windows.borrow().iter().filter(|window| window.is_open()).cloned().collect()
    }

    fn turn(&self, now: Duration) {
        for window in self.open_windows() {
            window.turn(now);
        }
        for window in self.windows.borrow().clone() {
            loop {
                let Some(work) = window.work.borrow_mut().pop_front() else { break };
                if window.is_open() {
                    work(&window);
                }
            }
        }
    }
}

impl WindowSystem for Headless {
    fn open(&self, tree: Tree, options: WindowOptions) -> Rc<dyn OpenWindow> {
        let root = tree.root().unwrap();
        let side = |property| tree.value(root, property).as_double().unwrap();
        let (x, y) = options.position.unwrap_or_default();
        let place = WindowPlace {
            x,
            y,
            width: side(p::WIDTH),
            height: side(p::HEIGHT),
            state: tree.window_state(),
        };
        let is_activated = options.is_activated;
        let window = Rc::new(HeadlessWindow {
            tree: RefCell::new(tree),
            options: RefCell::new(options),
            is_open: Cell::new(true),
            is_active: Cell::default(),
            place: Cell::new(place),
            work: RefCell::default(),
            owner: self.this.clone(),
        });
        window.later(move |window| {
            window.placed();
            if is_activated {
                window.take_keyboard();
            }
        });
        self.windows.borrow_mut().push(window.clone());
        Rc::new(Handle(window))
    }

    fn screens(&self) -> Vec<ScreenInfo> {
        self.screens.borrow().clone()
    }

    fn quit(&self) {
        for window in self.open_windows() {
            window.later(HeadlessWindow::finish);
        }
    }
}

#[derive(Default)]
pub struct RecordingBrowser(pub RefCell<Vec<Url>>);

impl BrowserLauncher for RecordingBrowser {
    fn open(&self, url: &Url) -> bool {
        self.0.borrow_mut().push(url.clone());
        true
    }
}

pub struct Post {
    pub desk: Rc<Desk>,
    pub host: Rc<AppHost>,
    pub clock: Rc<ManualUiClock>,
    pub windows: Rc<Headless>,
    pub ui: Rc<Ui>,
    pub browser: Rc<RecordingBrowser>,
    pub scratch: Rc<Scratch>,
}

impl Post {
    /// Le poste qui vient de demarrer, sur l'ecran de connexion.
    pub fn start_in(scratch: Rc<Scratch>, screens: Vec<ScreenInfo>) -> Self {
        let clock = ManualUiClock::new();
        let browser = Rc::new(RecordingBrowser::default());
        let ui = application::interface().unwrap();
        ui.set_reduced_motion(true);
        let host = AppHost::new(HostOptions {
            is_audio_simulated: true,
            clock: Some(clock.clone()),
            browser: browser.clone(),
            ..HostOptions::new(scratch.0.clone(), ui.clone())
        });
        let host = host.unwrap();
        let windows = Headless::new(screens);
        let desk = Desk::new(
            ui.clone(),
            windows.clone(),
            host.root.clone(),
            host.config.clone(),
            host.log.clone(),
        );
        desk.open().unwrap();
        let painted = Rc::downgrade(&desk);
        let redraw = move |(): &()| painted.upgrade().into_iter().for_each(|desk| desk.redraw());
        host.theme_changed.subscribe(redraw).forever();
        let post = Self {
            desk,
            host,
            clock,
            windows,
            ui,
            browser,
            scratch,
        };
        post.tick(2);
        post
    }

    pub fn start() -> Self {
        Self::start_in(Rc::new(Scratch::new()), vec![screen(0, 1600, 900)])
    }

    /// Le poste en demonstration.
    pub fn demo() -> Self {
        Self::demo_in(Rc::new(Scratch::new()), vec![screen(0, 1600, 900)])
    }

    pub fn demo_in(scratch: Rc<Scratch>, screens: Vec<ScreenInfo>) -> Self {
        let post = Self::start_in(scratch, screens);
        post.host.start_demo();
        post.wait("la démonstration", |post| post.host.root.shell().is_some());
        post.tick(3);
        post
    }

    pub fn shell(&self) -> Rc<ShellViewModel> {
        self.host.root.shell().expect("aucune antenne ouverte")
    }

    pub fn main(&self) -> Rc<MainViewModel> {
        self.shell().main()
    }

    pub fn window(&self) -> Rc<HeadlessWindow> {
        self.windows.windows.borrow()[0].clone()
    }

    pub fn detached(&self) -> Vec<Rc<HeadlessWindow>> {
        self.windows
            .open_windows()
            .into_iter()
            .skip(usize::from(self.window().is_open()))
            .collect()
    }

    /// Laisse l'interface finir ce qu'elle a a faire, sans que l'heure avance.
    pub fn turn(&self) {
        for _ in 0..4 {
            Dispatcher::advance(Duration::ZERO);
            self.windows.turn(Dispatcher::now());
        }
    }

    pub fn tick(&self, frames: u32) {
        for _ in 0..frames {
            self.clock.advance(TimeSpan::from_millis(FRAME.as_millis() as i64));
            Dispatcher::advance(FRAME);
            self.turn();
        }
    }

    /// Fait tourner le poste jusqu'a ce que `done` soit vrai : seuls les autres fils (disque, reseau) sont attendus.
    #[track_caller]
    pub fn wait(&self, what: &str, done: impl Fn(&Self) -> bool) {
        let limit = Instant::now() + PATIENCE;
        loop {
            self.turn();
            if done(self) {
                return;
            }
            assert!(Instant::now() < limit, "rien ne vient : {what}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    pub fn toasts(&self) -> Vec<String> {
        self.host
            .toasts
            .items()
            .to_vec()
            .iter()
            .map(|toast| toast.message.clone())
            .collect()
    }

    /// Aucune liaison des vues n'a manque son ViewModel, aucun fichier n'a d'erreur.
    #[track_caller]
    pub fn assert_views_are_whole(&self) {
        let errors = self.ui.take_errors();
        assert!(errors.is_empty(), "{errors:?}");
        let failures = self.ui.take_binding_failures();
        assert!(failures.is_empty(), "{failures:#?}");
    }
}

impl Drop for Post {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            self.host.shut_down();
            radio_ui::model::Dispatcher::clear();
        }
    }
}
