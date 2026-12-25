//! La fenetre principale, et celles des ecrans detaches, qui suivent la coquille et se ferment avec elle.

use std::{
    cell::{Cell, OnceCell, RefCell},
    fmt,
    rc::{Rc, Weak},
};

use radio_client_core::{
    SharedConfig,
    client_config::{DetachedScreenConfig, WindowPlacementConfig},
};
use radio_client_presentation::{
    abstractions::{Keep, start, write_to_disk},
    programming::ProgrammingScreenViewModel,
    shell::{DetachedScreenViewModel, RootViewModel, ScreenRef, Severity, ShellViewModel, ToastShow},
    view_models::ClockEditorViewModel,
};
use radio_ui::{
    input::{EventKind, Phase},
    loader,
    model::{ToValue, watch},
    registry::properties as p,
    tree::{Source, Tree},
    ui::Ui,
    value::Value,
    window::WindowOptions,
};

use super::{
    key_router,
    layers::window_activated,
    placement::{PlaceTracker, WindowOpening, detached_window, is_on_screen, main_window},
    window_system::{OpenWindow, WindowSystem},
};
use crate::{assets, log::Log, views::model};

/// Une fenetre du poste et sa place.
struct PostWindow {
    window: OnceCell<Rc<dyn OpenWindow>>,
    place: PlaceTracker,
    was_active: Cell<bool>,
}

impl PostWindow {
    fn window(&self) -> &dyn OpenWindow {
        &**self.window.get().expect("une fenetre est rangee des son ouverture")
    }
}

struct Detached {
    screen: ScreenRef,
    window: Rc<PostWindow>,
}

pub struct Desk {
    this: Weak<Self>,
    ui: Rc<Ui>,
    system: Rc<dyn WindowSystem>,
    root: Rc<RootViewModel>,
    config: SharedConfig,
    log: Log,
    main: RefCell<Option<Rc<PostWindow>>>,
    shell: RefCell<Option<Rc<ShellViewModel>>>,
    detached: RefCell<Vec<Detached>>,
    /// Place d'un ecran detache a la derniere session, le temps de le rouvrir.
    restoring: RefCell<Option<WindowPlacementConfig>>,
    is_close_confirmed: Cell<bool>,
    /// Ce qui suit la coquille ouverte.
    following: RefCell<Keep>,
    keep: Keep,
}

impl fmt::Debug for Desk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Desk({} fenêtres détachées)", self.detached.borrow().len())
    }
}

impl Desk {
    pub fn new(ui: Rc<Ui>, system: Rc<dyn WindowSystem>, root: Rc<RootViewModel>, config: SharedConfig, log: Log) -> Rc<Self> {
        let desk = Rc::new_cyclic(|this: &Weak<Self>| Self {
            this: this.clone(),
            ui,
            system,
            root: root.clone(),
            config,
            log,
            main: RefCell::default(),
            shell: RefCell::default(),
            detached: RefCell::default(),
            restoring: RefCell::default(),
            is_close_confirmed: Cell::default(),
            following: RefCell::default(),
            keep: Keep::default(),
        });
        let this = Rc::downgrade(&desk);
        desk.keep.add(watch(
            move || root.shell(),
            move |shell| {
                if let Some(desk) = this.upgrade() {
                    desk.follow(shell.clone());
                }
            },
        ));
        desk
    }

    /// Ouvre la fenetre principale a la place gardee.
    pub fn open(&self) -> Result<(), loader::LoadError> {
        let mut tree = Tree::new(self.ui.clone());
        self.load(&mut tree, "MainWindow", self.root.to_value())?;
        let opening = main_window::decide(self.config.read(|c| c.main_window.clone()).as_ref(), &self.system.screens());
        let closing = self.this.clone();
        let closed = self.this.clone();
        let options = WindowOptions {
            on_closing: Some(Box::new(move || closing.upgrade().is_none_or(|desk| desk.may_close()))),
            on_closed: Some(Box::new(move || {
                if let Some(desk) = closed.upgrade() {
                    desk.main_closed();
                }
            })),
            ..WindowOptions::default()
        };
        let window = self.show(tree, &opening, options);
        self.main.replace(Some(window));
        self.follow(self.root.shell());
        Ok(())
    }

    fn load(&self, tree: &mut Tree, view: &str, context: Value) -> Result<(), loader::LoadError> {
        let uri = self.ui.view_named(view).unwrap_or_default();
        let root = loader::load_view(tree, &uri)?;
        tree.set_root(root);
        // Un clic hors de tout controle prend le clavier a un champ de saisie ; Tab ne s'arrete pas sur la fenetre.
        tree.set_value(root, p::FOCUSABLE, Source::Value(Value::Bool(true)));
        tree.set_value(root, p::IS_TAB_STOP, Source::Value(Value::Bool(false)));
        tree.set_value(root, p::DATA_CONTEXT, Source::Value(context));
        tree.add_handler(root, EventKind::KeyDown, Phase::Tunnel, false, |tree, root, event| {
            if let Some(window) = model::<RootViewModel>(tree, root) {
                if let Some(shell) = window.shell() {
                    key_router::handle(tree, &shell, event, None);
                }
            } else if let Some(window) = model::<DetachedScreenViewModel>(tree, root) {
                key_router::handle(tree, &window.shell, event, Some(&window.screen));
            }
        });
        Ok(())
    }

    fn show(&self, mut tree: Tree, opening: &WindowOpening, options: WindowOptions) -> Rc<PostWindow> {
        opening.apply(&mut tree);
        let window = Rc::new(PostWindow {
            window: OnceCell::new(),
            place: PlaceTracker::new(opening),
            was_active: Cell::default(),
        });
        let placed = Rc::downgrade(&window);
        let options = WindowOptions {
            position: opening.position,
            icon: assets::icon(),
            on_placed: Some(Box::new(move |place| {
                if let Some(window) = placed.upgrade()
                    && let Some(shown) = window.window.get()
                {
                    window.place.remember(place, shown.screen());
                    // Le dialogue ouvert suit l'exploitant d'une fenetre a l'autre.
                    let is_active = shown.is_active();
                    if is_active && !window.was_active.replace(is_active) {
                        shown.run(Box::new(window_activated));
                    }
                    window.was_active.set(is_active);
                }
            })),
            ..options
        };
        // Vide jusqu'ici : la fenetre ne se place qu'une fois rendue.
        _ = window.window.set(self.system.open(tree, options));
        window
    }

    /// Redessine toutes les fenetres : les couleurs du poste ont change.
    pub fn redraw(&self) {
        let detached = self
            .detached
            .borrow()
            .iter()
            .map(|detached| detached.window.clone())
            .collect::<Vec<_>>();
        for window in self.main.borrow().iter().cloned().chain(detached) {
            window.window().run(Box::new(Tree::invalidate_all));
        }
    }

    // ---- fermeture

    /// L'operateur ferme le poste : ce qui serait perdu se demande dans la fenetre, en le nommant.
    fn may_close(&self) -> bool {
        let Some(shell) = self.root.shell().filter(|_| !self.is_close_confirmed.get()) else {
            return true;
        };
        // Une heure tapee dans un champ des horloges s'applique d'abord ; refusee, le poste reste ouvert sur la Programmation, qui dit pourquoi.
        if let Some(refusal) = shell.apply_pending_input() {
            let clocks = shell
                .screen::<ProgrammingScreenViewModel>("programmation")
                .and_then(|screen| screen.clocks());
            if let Some(clocks) = clocks.and_then(|clocks| clocks.downcast::<ClockEditorViewModel>()) {
                clocks.report_input_refusal(&refusal);
            }
            shell.navigate("programmation");
            return false;
        }
        if !shell.needs_close_confirmation() {
            return true;
        }
        let desk = self.this.clone();
        start(async move {
            // « Continuer l'édition » : la coquille montre l'ecran concerne.
            if shell.confirm_close().await
                && let Some(desk) = desk.upgrade()
            {
                desk.is_close_confirmed.set(true);
                if let Some(main) = &*desk.main.borrow() {
                    main.window().request_close();
                }
            }
        });
        false
    }

    fn main_closed(&self) {
        self.follow(None);
        if let Some(main) = self.main.take() {
            let place = main.place.capture();
            self.config.update(|config| config.main_window = Some(place));
            self.save();
        }
    }

    fn save(&self) {
        let (config, log) = (self.config.clone(), self.log.clone());
        write_to_disk(move || {
            if let Err(error) = config.save() {
                log.write(&format!("Place des fenêtres non enregistrée : {error}"));
            }
        });
    }

    // ---- ecrans detaches

    pub fn detached_count(&self) -> usize {
        self.detached.borrow().len()
    }

    fn follow(&self, shell: Option<Rc<ShellViewModel>>) {
        if *self.shell.borrow() == shell {
            return;
        }
        self.following.take();
        if self.shell.replace(None).is_some() {
            let closing = self.detached.take();
            let kept = closing.iter().map(|detached| DetachedScreenConfig {
                key: detached.screen.base().key.to_owned(),
                place: detached.window.place.capture(),
            });
            let kept: Vec<_> = kept.collect();
            self.config.update(|config| config.detached_screens = kept);
            self.save();
            // Sorties de la liste d'abord : la coquille n'a plus a etre prevenue de ces fermetures.
            for detached in closing {
                detached.window.window().close();
            }
        }
        let Some(shell) = shell else { return };
        self.shell.replace(Some(shell.clone()));
        let keep = Keep::default();
        let (desk, screens) = (self.this.clone(), shell.clone());
        keep.add(watch(
            move || screens.detached_screens.to_vec(),
            move |screens| {
                if let Some(desk) = desk.upgrade() {
                    desk.show_detached(screens);
                }
            },
        ));
        let desk = self.this.clone();
        keep.add(shell.screen_focus_requested.subscribe(move |screen| {
            if let Some(desk) = desk.upgrade() {
                desk.bring_forward(screen);
            }
        }));
        self.following.replace(keep);
        self.restore(&shell);
    }

    /// Accorde les fenetres aux ecrans detaches.
    fn show_detached(&self, screens: &[ScreenRef]) {
        let gone: Vec<_> = {
            let mut detached = self.detached.borrow_mut();
            detached.extract_if(.., |detached| !screens.contains(&detached.screen)).collect()
        };
        for detached in gone {
            let window = detached.window.window();
            // « Ramener » depuis la fenetre : le clavier repart dans la fenetre principale, qui va montrer l'ecran.
            if window.is_active() {
                self.activate_main();
            }
            window.close();
        }
        for screen in screens {
            let is_open = self.detached.borrow().iter().any(|detached| detached.screen == *screen);
            if !is_open {
                self.open_detached(screen);
            }
        }
    }

    fn open_detached(&self, screen: &ScreenRef) {
        let Some(shell) = self.shell.borrow().clone() else { return };
        let mut tree = Tree::new(self.ui.clone());
        let view = DetachedScreenViewModel::new(shell.clone(), screen.clone());
        if let Err(error) = self.load(&mut tree, "DetachedScreenWindow", view.to_value()) {
            self.log.write(&format!("Fenêtre détachée : {error}"));
            shell.detached_window_closed(screen);
            return;
        }
        let restored = self.restoring.take();
        let is_restored = restored.is_some();
        let (opening, is_other_screen) = restored.as_ref().map_or_else(
            || {
                let area = |window: &PostWindow| window.window().screen().map(|screen| screen.work_area);
                let main = self.main.borrow().as_deref().and_then(area);
                let screens = self.system.screens();
                let busy: Vec<_> = self
                    .detached
                    .borrow()
                    .iter()
                    .filter_map(|detached| area(&detached.window))
                    .collect();
                detached_window::decide(main.or_else(|| Some(screens.first()?.work_area)), &screens, &busy)
            },
            |place| (place.into(), true),
        );
        let (closed, own) = (self.this.clone(), screen.clone());
        let options = WindowOptions {
            // Rouverte au demarrage : le clavier reste a la fenetre principale.
            is_activated: !is_restored,
            on_closed: Some(Box::new(move || {
                if let Some(desk) = closed.upgrade() {
                    desk.detached_closed(&own);
                }
            })),
            ..WindowOptions::default()
        };
        let window = self.show(tree, &opening, options);
        self.detached.borrow_mut().push(Detached {
            screen: screen.clone(),
            window,
        });
        if !is_other_screen {
            let detail = "La fenêtre s'ouvre ici : glissez-la où vous voulez.";
            shell.toasts.show("Un seul écran branché", Severity::Info, Some(detail));
        }
    }

    fn detached_closed(&self, screen: &ScreenRef) {
        let was_open = {
            let mut detached = self.detached.borrow_mut();
            let before = detached.len();
            detached.retain(|detached| detached.screen != *screen);
            detached.len() < before
        };
        let shell = self.shell.borrow().clone();
        if let Some(shell) = shell.filter(|_| was_open) {
            shell.detached_window_closed(screen);
        }
    }

    fn activate_main(&self) {
        if let Some(main) = &*self.main.borrow() {
            main.window().activate();
        }
    }

    /// Navigation : la fenetre de l'ecran passe devant ; un ecran de la fenetre principale, demande depuis une fenetre detachee, y ramene le clavier.
    fn bring_forward(&self, screen: &ScreenRef) {
        let detached = self.detached.borrow();
        if let Some(own) = detached.iter().find(|detached| detached.screen == *screen) {
            own.window.window().activate();
        } else if detached.iter().any(|detached| detached.window.window().is_active()) {
            self.activate_main();
        }
    }

    /// Les ecrans detaches de la derniere session reviennent dans leur fenetre, si l'ecran qui les affichait est encore branche ; sinon ils restent sur le
    /// rail.
    fn restore(&self, shell: &Rc<ShellViewModel>) {
        let screens = self.system.screens();
        for kept in self.config.read(|config| config.detached_screens.clone()) {
            let place = kept.place;
            let is_large = place.width >= detached_window::MIN_WIDTH && place.height >= detached_window::MIN_HEIGHT;
            if !is_large || !is_on_screen(&place, &screens) || !shell.can_detach(&kept.key) {
                continue;
            }
            self.restoring.replace(Some(place));
            if shell.detach(&kept.key) {
                self.show_detached(&shell.detached_screens.to_vec());
            }
            self.restoring.take();
        }
    }
}
