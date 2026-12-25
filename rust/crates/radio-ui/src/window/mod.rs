//! Les fenetres du systeme (`winit`) : chacune montre un arbre, et lui donne la souris, le clavier, le presse-papiers et l'heure.
//!
//! L'image est dessinee en memoire par Skia, comme en mode sans ecran, puis recopiee a l'ecran (`softbuffer`) : seulement ce qui a change. Les fenetres surgies
//! sont posees dans l'image de leur fenetre : elles n'en depassent pas.

mod frame;
mod host;
mod platform;
mod services;
mod translate;

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, VecDeque},
    rc::Rc,
    sync::Mutex,
    time::{Duration, Instant},
};

use softbuffer::SoftBufferError;
use winit::{
    application::ApplicationHandler,
    error::{EventLoopError, OsError},
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy, OwnedDisplayHandle},
    monitor::MonitorHandle,
    window::WindowId as SystemId,
};

use crate::{model::Dispatcher, tree::Tree, value::enums::WindowState};
use host::Host;

pub use services::{SystemClipboard, SystemFilePicker};

#[derive(Debug, thiserror::Error)]
pub enum WindowError {
    #[error("boucle de fenetres : {0}")]
    Loop(#[from] EventLoopError),
    #[error("fenetre : {0}")]
    Window(#[from] OsError),
    #[error("image a l'ecran : {0}")]
    Screen(#[from] SoftBufferError),
    #[error("affichage du systeme inconnu : {0}")]
    Display(#[from] winit::raw_window_handle::HandleError),
}

/// Une fenetre ouverte par [`Windows::open`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WindowId(u64);

/// Un rectangle de l'ecran, en pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PixelRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl PixelRect {
    pub fn contains(self, x: i32, y: i32) -> bool {
        (self.x..self.x + self.width).contains(&x) && (self.y..self.y + self.height).contains(&y)
    }
}

/// Un ecran branche.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScreenInfo {
    pub bounds: PixelRect,
    /// Sans la barre des taches. Hors de Windows, le systeme ne le dit pas : tout l'ecran.
    pub work_area: PixelRect,
    /// Pixels par unite de mise en page.
    pub scale: f64,
    pub is_primary: bool,
}

/// Place d'une fenetre : son coin en pixels, la taille de son contenu en unites de mise en page.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowPlace {
    pub x: i32,
    pub y: i32,
    pub width: f64,
    pub height: f64,
    pub state: WindowState,
}

/// Cadre et barre de titre d'une fenetre dont le contenu s'etend sous eux (`ExtendClientAreaToDecorationsHint`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WindowFrame {
    /// Comme le client C# : dessine par l'interface sur Windows, boutons du systeme sur le contenu sous macOS, cadre du systeme sous Linux.
    #[default]
    Platform,
    /// Toujours dessine par l'interface.
    Drawn,
    /// Toujours celui du systeme.
    System,
}

/// Ce qu'une fenetre ne lit pas dans les proprietes de sa racine : celles-ci donnent son titre, sa taille, ses bornes et son etat.
pub struct WindowOptions {
    /// Coin de la fenetre, en pixels. Sinon, `WindowStartupLocation` ou le systeme choisissent.
    pub position: Option<(i32, i32)>,
    /// Faux pour laisser le clavier a la fenetre qui l'a (`ShowActivated`).
    pub is_activated: bool,
    /// Image de la fenetre dans la barre des taches (PNG).
    pub icon: Option<Vec<u8>>,
    pub frame: WindowFrame,
    /// L'operateur ou l'interface demande la fermeture. Faux la refuse (`WindowClosingEventArgs.Cancel`).
    pub on_closing: Option<Box<dyn Fn() -> bool>>,
    pub on_closed: Option<Box<dyn FnOnce()>>,
    /// La fenetre a bouge, change de taille ou d'etat.
    pub on_placed: Option<Box<dyn Fn(WindowPlace)>>,
}

impl Default for WindowOptions {
    fn default() -> Self {
        Self {
            position: None,
            is_activated: true,
            icon: None,
            frame: WindowFrame::Platform,
            on_closing: None,
            on_closed: None,
            on_placed: None,
        }
    }
}

enum Command {
    Open(WindowId, Box<Tree>, WindowOptions),
    /// Vrai pour fermer sans demander.
    Close(WindowId, bool),
    Activate(WindowId),
    Run(WindowId, Box<dyn FnOnce(&mut Tree)>),
    Quit,
}

/// Ce qu'on sait d'une fenetre ouverte sans la deranger.
#[derive(Debug, Clone, Copy)]
struct Known {
    place: WindowPlace,
    is_active: bool,
    screen: Option<ScreenInfo>,
}

#[derive(Default)]
struct Shared {
    last_id: Cell<u64>,
    commands: RefCell<VecDeque<Command>>,
    windows: RefCell<BTreeMap<WindowId, Known>>,
    screens: RefCell<Vec<ScreenInfo>>,
}

/// Les fenetres de l'application. Chaque demande est faite a la fin du tour en cours : elle peut partir d'un ViewModel ou d'un controle.
#[derive(Clone, Default)]
pub struct Windows(Rc<Shared>);

impl Windows {
    fn ask(&self, command: Command) {
        self.0.commands.borrow_mut().push_back(command);
    }

    /// Ouvre une fenetre sur un arbre dont la racine est une `Window`.
    pub fn open(&self, tree: Tree, options: WindowOptions) -> WindowId {
        let id = WindowId(self.0.last_id.get() + 1);
        self.0.last_id.set(id.0);
        self.ask(Command::Open(id, Box::new(tree), options));
        id
    }

    /// Demande la fermeture, que `on_closing` peut refuser.
    pub fn request_close(&self, id: WindowId) {
        self.ask(Command::Close(id, false));
    }

    /// Ferme sans rien demander.
    pub fn close(&self, id: WindowId) {
        self.ask(Command::Close(id, true));
    }

    /// Passe une fenetre devant et lui donne le clavier. Une fenetre reduite reprend sa taille.
    pub fn activate(&self, id: WindowId) {
        self.ask(Command::Activate(id));
    }

    /// Fait quelque chose sur l'arbre d'une fenetre.
    pub fn run(&self, id: WindowId, run: impl FnOnce(&mut Tree) + 'static) {
        self.ask(Command::Run(id, Box::new(run)));
    }

    /// Ferme tout sans rien demander et arrete la boucle.
    pub fn quit(&self) {
        self.ask(Command::Quit);
    }

    /// Fenetres ouvertes, de la plus ancienne a la plus recente.
    pub fn all(&self) -> Vec<WindowId> {
        self.0.windows.borrow().keys().copied().collect()
    }

    pub fn place(&self, id: WindowId) -> Option<WindowPlace> {
        self.0.windows.borrow().get(&id).map(|known| known.place)
    }

    /// Vrai si la fenetre a le clavier.
    pub fn is_active(&self, id: WindowId) -> bool {
        self.0.windows.borrow().get(&id).is_some_and(|known| known.is_active)
    }

    /// Ecran ou se trouve une fenetre.
    pub fn screen_of(&self, id: WindowId) -> Option<ScreenInfo> {
        self.0.windows.borrow().get(&id).and_then(|known| known.screen)
    }

    /// Ecrans branches, le principal en premier.
    pub fn screens(&self) -> Vec<ScreenInfo> {
        self.0.screens.borrow().clone()
    }
}

/// Fait vivre les fenetres jusqu'a la fermeture de la derniere. `start` ouvre les premieres ; il est appele sur le fil de l'interface, qui doit etre le fil
/// principal du programme.
pub fn run(start: impl FnOnce(&Windows) + 'static) -> Result<(), WindowError> {
    let events = EventLoop::<Wake>::with_user_event().build()?;
    let waker = Mutex::new(events.create_proxy());
    Dispatcher::set_notify(move || {
        if let Ok(waker) = waker.lock() {
            // La boucle est finie : plus rien n'attend ce travail.
            let _ = waker.send_event(Wake);
        }
    });
    let mut application = Application {
        start: Some(Box::new(start)),
        windows: Windows::default(),
        context: softbuffer::Context::new(events.owned_display_handle())?,
        hosts: Vec::new(),
        epoch: Instant::now(),
        begin: Dispatcher::now(),
        alarm: alarm::Alarm::new(events.create_proxy()),
        failure: None,
    };
    events.run_app(&mut application)?;
    application.failure.map_or(Ok(()), Err)
}

/// Du travail attend le fil de l'interface.
#[derive(Debug, Clone, Copy)]
struct Wake;

type Start = Box<dyn FnOnce(&Windows)>;
type Screen = softbuffer::Context<OwnedDisplayHandle>;

struct Application {
    start: Option<Start>,
    windows: Windows,
    context: Screen,
    hosts: Vec<Host>,
    /// Debut de la boucle, et heure du repartiteur a ce moment.
    epoch: Instant,
    begin: Duration,
    alarm: alarm::Alarm,
    failure: Option<WindowError>,
}

impl Application {
    fn now(&self) -> Duration {
        self.begin + self.epoch.elapsed()
    }

    /// Un tour : travail en attente, demandes de l'interface, puis l'image de chaque fenetre.
    fn turn(&mut self, events: &ActiveEventLoop) {
        /// Tours au bout desquels la main revient au systeme, meme si des demandes en appellent toujours d'autres.
        const MAX_ROUNDS: u32 = 20;
        let mut next = None;
        for _ in 0..MAX_ROUNDS {
            let now = self.now();
            next = Dispatcher::run(now);
            for host in &mut self.hosts {
                next = next.into_iter().chain(host.tick(now)).min();
            }
            for index in 0..self.hosts.len() {
                self.hosts[index].follow(&self.windows);
            }
            let commands = std::mem::take(&mut *self.windows.0.commands.borrow_mut());
            if commands.is_empty() {
                break;
            }
            for command in commands {
                self.obey(command, events);
            }
        }
        for host in &mut self.hosts {
            match host.render() {
                // Le survol suit ce qui vient d'etre dessine.
                Ok(true) => next = next.into_iter().chain(host.tick(self.begin + self.epoch.elapsed())).min(),
                Ok(false) => {}
                Err(error) => self.failure = Some(error),
            }
        }
        if self.failure.is_some() || (self.hosts.is_empty() && self.start.is_none()) {
            self.hosts.clear();
            events.exit();
            return;
        }
        self.alarm.set(next.map(|due| self.epoch + due.saturating_sub(self.begin)));
        events.set_control_flow(next.map_or(ControlFlow::Wait, |due| {
            ControlFlow::WaitUntil(self.epoch + due.saturating_sub(self.begin))
        }));
    }

    fn obey(&mut self, command: Command, events: &ActiveEventLoop) {
        let position = |hosts: &[Host], id| hosts.iter().position(|host| host.id == id);
        match command {
            Command::Open(id, tree, options) => match Host::open(id, *tree, options, events, &self.context, self.now()) {
                Ok(host) => {
                    host.publish(&self.windows);
                    self.hosts.push(host);
                    self.update_screens(events);
                }
                Err(error) => self.failure = Some(error),
            },
            Command::Close(id, is_sure) => {
                let Some(index) = position(&self.hosts, id) else { return };
                let options = &self.hosts[index].options;
                if !is_sure && options.on_closing.as_ref().is_some_and(|may_close| !may_close()) {
                    return;
                }
                let host = self.hosts.remove(index);
                self.windows.0.windows.borrow_mut().remove(&id);
                if let Some(closed) = host.close() {
                    closed();
                }
            }
            Command::Activate(id) => {
                if let Some(index) = position(&self.hosts, id) {
                    self.hosts[index].activate();
                }
            }
            Command::Run(id, run) => {
                if let Some(index) = position(&self.hosts, id) {
                    run(&mut self.hosts[index].tree);
                }
            }
            Command::Quit => {
                self.start = None;
                for host in std::mem::take(&mut self.hosts) {
                    self.windows.0.windows.borrow_mut().remove(&host.id);
                    if let Some(closed) = host.close() {
                        closed();
                    }
                }
            }
        }
    }

    fn update_screens(&self, events: &ActiveEventLoop) {
        let primary = events.primary_monitor();
        let mut screens: Vec<ScreenInfo> = (events.available_monitors())
            .map(|monitor| screen_info(&monitor, primary.as_ref()))
            .collect();
        screens.sort_by_key(|screen| !screen.is_primary);
        *self.windows.0.screens.borrow_mut() = screens;
    }
}

fn screen_info(monitor: &MonitorHandle, primary: Option<&MonitorHandle>) -> ScreenInfo {
    let (position, size) = (monitor.position(), monitor.size());
    ScreenInfo {
        bounds: PixelRect {
            x: position.x,
            y: position.y,
            width: size.width as i32,
            height: size.height as i32,
        },
        work_area: platform::work_area(monitor),
        scale: monitor.scale_factor(),
        is_primary: Some(monitor) == primary,
    }
}

impl ApplicationHandler<Wake> for Application {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        self.update_screens(events);
        if let Some(start) = self.start.take() {
            start(&self.windows);
        }
        self.turn(events);
    }

    fn window_event(&mut self, events: &ActiveEventLoop, id: SystemId, event: WindowEvent) {
        let Some(index) = self.hosts.iter().position(|host| host.system_id() == id) else {
            return;
        };
        let is_moved = matches!(event, WindowEvent::Moved(_) | WindowEvent::ScaleFactorChanged { .. });
        // Le systeme demande une image pendant qu'on tire la fenetre : la boucle n'a pas d'autre moment pour travailler.
        let is_urgent = matches!(event, WindowEvent::RedrawRequested);
        self.hosts[index].event(event, &self.windows);
        if is_moved {
            self.update_screens(events);
        }
        if is_urgent {
            self.turn(events);
        }
    }

    fn user_event(&mut self, events: &ActiveEventLoop, Wake: Wake) {
        self.turn(events);
    }

    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        self.turn(events);
    }
}

/// Sous Windows, la boucle ne dit plus rien tant que l'operateur tient la barre de titre ou un bord : un fil a part la reveille a l'heure de chaque minuterie,
/// pour que les horloges et les vumetres avancent. Ailleurs, la boucle suffit.
mod alarm {
    use super::{EventLoopProxy, Instant, Wake};

    #[cfg(windows)]
    pub struct Alarm(std::sync::mpsc::Sender<Option<Instant>>);

    #[cfg(windows)]
    impl Alarm {
        pub fn new(proxy: EventLoopProxy<Wake>) -> Self {
            use std::sync::mpsc::{RecvTimeoutError, channel};
            /// Retard laisse a la boucle : elle se reveille d'elle-meme quand rien ne la retient.
            const PATIENCE: std::time::Duration = std::time::Duration::from_millis(5);
            let (sender, receiver) = channel::<Option<Instant>>();
            std::thread::spawn(move || {
                let mut due = None;
                loop {
                    let received = match due {
                        Some(due) => receiver.recv_timeout(Instant::saturating_duration_since(&due, Instant::now()) + PATIENCE),
                        None => receiver.recv().map_err(|_| RecvTimeoutError::Disconnected),
                    };
                    match received {
                        Ok(next) => due = next,
                        Err(RecvTimeoutError::Timeout) => {
                            due = None;
                            if proxy.send_event(Wake).is_err() {
                                return;
                            }
                        }
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
            });
            Self(sender)
        }

        pub fn set(&self, due: Option<Instant>) {
            // Le fil ne s'arrete qu'avec la boucle.
            let _ = self.0.send(due);
        }
    }

    #[cfg(not(windows))]
    pub struct Alarm;

    #[cfg(not(windows))]
    impl Alarm {
        pub fn new(_proxy: EventLoopProxy<Wake>) -> Self {
            Self
        }

        #[allow(clippy::unused_self)]
        pub fn set(&self, _due: Option<Instant>) {}
    }
}
