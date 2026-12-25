//! Ce que l'operateur fait : souris, clavier, focus, gestes. L'arbre recoit les evenements de sa fenetre et les fait suivre a ses elements ; ce que
//! chaque controle en fait est dans `behaviour`.

mod clipboard;
mod drag;
mod event;
mod focus;
mod gestures;
mod hit_test;
mod keyboard;
mod keys;
mod navigation;
mod pointer;
mod timers;

use std::{collections::HashMap, rc::Rc};

pub use clipboard::{Clipboard, MemoryClipboard};
pub use drag::{DragData, DragEffects};
pub use event::{Buttons, Event, EventKind, FocusMethod, Phase, PointerButton};
pub use keyboard::KeyBinding;
pub use keys::{Gesture, Key, Modifiers};
pub use navigation::Direction;
pub use timers::TimerId;

use crate::{
    registry::PropertyId,
    tree::{ElementId, Tree},
    value::{Point, Rect, Value},
};
use event::Registered;

/// Ecran ou se trouve la fenetre, en unites de mise en page : les fenetres surgies y tiennent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Screen {
    /// Coin du contenu de la fenetre sur l'ecran.
    pub origin: Point,
    /// Place libre de l'ecran, sans la barre des taches.
    pub work_area: Rect,
}

impl Default for Screen {
    fn default() -> Self {
        Self {
            origin: Point::default(),
            work_area: Rect::new(0.0, 0.0, 1920.0, 1280.0),
        }
    }
}

type Watcher = Rc<dyn Fn(&mut Tree, ElementId)>;

/// Une propriete suivie, et sa derniere valeur vue.
struct Watched {
    id: ElementId,
    property: PropertyId,
    value: Value,
    run: Watcher,
}

/// Etat de la souris, du clavier et du focus d'un arbre.
pub(crate) struct Input {
    handlers: HashMap<ElementId, Vec<Registered>>,
    watched: Vec<Watched>,
    /// Code a lancer apres chaque mise en page.
    laid_out: Vec<(ElementId, Watcher)>,
    clipboard: Rc<dyn Clipboard>,
    pub(crate) screen: Screen,
    drag: drag::Drag,
    pub(crate) pointer: pointer::Pointer,
    pub(crate) focus: focus::Focus,
    pub(crate) timers: timers::Timers,
}

impl Default for Input {
    fn default() -> Self {
        Self {
            handlers: HashMap::new(),
            watched: Vec::new(),
            laid_out: Vec::new(),
            clipboard: Rc::new(MemoryClipboard::default()),
            screen: Screen::default(),
            drag: drag::Drag::default(),
            pointer: pointer::Pointer::default(),
            focus: focus::Focus::default(),
            timers: timers::Timers::default(),
        }
    }
}

impl Tree {
    /// Place de la fenetre sur l'ecran.
    pub fn set_screen(&mut self, screen: Screen) {
        self.input.screen = screen;
    }

    pub fn screen(&self) -> Screen {
        self.input.screen
    }

    /// Appelle `run` chaque fois qu'une propriete a change, au tour suivant (`OnPropertyChanged`, `TextChanged`, `SelectionChanged`) : le changement vienne de
    /// l'operateur, d'un ViewModel ou du code.
    pub fn on_change(&mut self, id: ElementId, property: PropertyId, run: impl Fn(&mut Self, ElementId) + 'static) {
        let value = self.value(id, property);
        self.input.watched.push(Watched {
            id,
            property,
            value,
            run: Rc::new(run),
        });
    }

    /// Appelle `run` apres chaque mise en page, avant le dessin (`LayoutUpdated`) : pour un code qui mesure ce qui est en place. Ce qu'il change est place
    /// avant l'image.
    pub fn on_layout(&mut self, id: ElementId, run: impl Fn(&mut Self, ElementId) + 'static) {
        self.input.laid_out.push((id, Rc::new(run)));
    }

    pub(crate) fn run_layout_code(&mut self) {
        let mut laid_out = std::mem::take(&mut self.input.laid_out);
        laid_out.retain(|(id, _)| self.get(*id).is_some());
        for (id, run) in &laid_out {
            if self.get(*id).is_some() {
                run(self, *id);
            }
        }
        self.input.laid_out.splice(0..0, laid_out);
    }

    /// Previent ceux qui suivent une propriete. Rend vrai si l'une d'elles a change.
    pub(crate) fn run_watchers(&mut self) -> bool {
        let mut watched = std::mem::take(&mut self.input.watched);
        watched.retain(|watched| self.get(watched.id).is_some());
        let mut changed = Vec::new();
        for watched in &mut watched {
            let value = self.value(watched.id, watched.property);
            if value != watched.value {
                watched.value = value;
                changed.push((watched.id, watched.run.clone()));
            }
        }
        // Un gestionnaire peut suivre d'autres proprietes a son tour.
        self.input.watched.splice(0..0, watched);
        for (id, run) in &changed {
            if self.get(*id).is_some() {
                run(self, *id);
            }
        }
        !changed.is_empty()
    }

    /// Un element quitte l'arbre : la souris, le focus et ses gestionnaires l'oublient.
    pub(crate) fn forget_input(&mut self, id: ElementId, parent: Option<ElementId>) {
        self.input.handlers.remove(&id);
        self.input.pointer.forget(id, parent);
        self.input.focus.forget(id);
    }
}
