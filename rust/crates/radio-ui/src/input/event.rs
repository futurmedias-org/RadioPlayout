//! Evenements : ce qu'ils portent, et le chemin qu'ils suivent dans l'arbre.

use std::rc::Rc;

use super::{DragData, DragEffects, Key, Modifiers};
use crate::{
    tree::{ElementId, Tree},
    value::{Point, Rect, Value},
};

/// Nature d'un evenement, avec les noms qu'emploient les vues.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EventKind {
    PointerEntered,
    PointerExited,
    PointerMoved,
    PointerPressed,
    PointerReleased,
    PointerWheelChanged,
    PointerCaptureLost,
    Tapped,
    DoubleTapped,
    RightTapped,
    KeyDown,
    KeyUp,
    TextInput,
    GotFocus,
    LostFocus,
    Click,
    /// La touche d'acces d'un controle, avec Alt.
    AccessKey,
    /// Clic droit, ou touche de menu : un menu contextuel est demande.
    ContextRequested,
    /// Un element demande a etre visible : les `ScrollViewer` qui le contiennent defilent.
    RequestBringIntoView,
    SelectionChanged,
    TextChanged,
    ValueChanged,
    /// Une poignee (`Thumb`) est prise, deplacee, lachee.
    DragStarted,
    DragDelta,
    DragCompleted,
    /// Une fenetre surgie va s'ouvrir, s'ouvre, se ferme.
    Opening,
    Opened,
    Closed,
    DragEnter,
    DragOver,
    DragLeave,
    Drop,
    /// Un `Expander` s'ouvre ou se ferme, une case change.
    Expanded,
    Collapsed,
    IsCheckedChanged,
    /// Trie, deplace ou redimensionne une colonne de grille.
    Sorting,
    ColumnReordered,
    /// Une ligne de grille montre un element : `data` est la ligne.
    LoadingRow,
}

impl EventKind {
    /// Descend-il l'arbre avant de le remonter ?
    fn tunnels(self) -> bool {
        matches!(
            self,
            Self::PointerMoved
                | Self::PointerPressed
                | Self::PointerReleased
                | Self::PointerWheelChanged
                | Self::KeyDown
                | Self::KeyUp
                | Self::TextInput
                | Self::ContextRequested
        )
    }

    /// Vrai si l'evenement ne concerne que l'element lui-meme.
    fn is_direct(self) -> bool {
        matches!(
            self,
            Self::PointerEntered
                | Self::PointerExited
                | Self::PointerCaptureLost
                | Self::Opening
                | Self::Opened
                | Self::Closed
                | Self::Sorting
                | Self::ColumnReordered
                | Self::LoadingRow
        )
    }

    /// Nom de l'evenement dans un fichier XAML.
    fn name(self) -> String {
        format!("{self:?}")
    }
}

/// Moment du trajet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// De la fenetre vers l'element (`RoutingStrategies.Tunnel`).
    Tunnel,
    /// De l'element vers la fenetre, ou sur l'element seul.
    Bubble,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PointerButton {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

/// Boutons tenus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Buttons(u8);

impl Buttons {
    fn bit(button: PointerButton) -> u8 {
        1 << button as u8
    }

    pub fn contains(self, button: PointerButton) -> bool {
        self.0 & Self::bit(button) != 0
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub(super) fn with(self, button: PointerButton, is_down: bool) -> Self {
        Self(if is_down {
            self.0 | Self::bit(button)
        } else {
            self.0 & !Self::bit(button)
        })
    }
}

/// D'ou vient le focus (`NavigationMethod`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FocusMethod {
    #[default]
    Unspecified,
    /// La tabulation ou les fleches : le cadre du focus se montre.
    Tab,
    Directional,
    Pointer,
}

/// Un evenement. Les champs qui ne concernent pas sa nature gardent leur valeur par defaut.
#[derive(Debug, Clone)]
pub struct Event {
    pub kind: EventKind,
    /// Element d'ou part l'evenement.
    pub source: ElementId,
    pub phase: Phase,
    /// Vrai une fois que quelqu'un l'a pris : les suivants ne le recoivent plus, sauf ceux qui le demandent.
    pub handled: bool,
    pub modifiers: Modifiers,
    /// Fenetre ou se trouve la souris, et sa position dedans.
    pub window: Option<ElementId>,
    pub position: Point,
    /// Boutons tenus, celui de l'evenement, et nombre de clics de suite.
    pub buttons: Buttons,
    pub button: Option<PointerButton>,
    pub clicks: u32,
    /// Deplacement de la molette, ou d'une poignee.
    pub delta: Point,
    pub key: Key,
    pub text: Rc<str>,
    pub method: FocusMethod,
    /// Partie de la source a montrer.
    pub area: Option<Rect>,
    /// Donnee qui accompagne l'evenement : la colonne triee.
    pub data: Value,
    /// Ce qui est glisse.
    pub drag: Option<Rc<DragData>>,
    /// Effets que la source d'un glisser permet, puis celui que la cible choisit.
    pub effects: DragEffects,
}

impl Event {
    pub fn new(kind: EventKind, source: ElementId) -> Self {
        Self {
            kind,
            source,
            phase: Phase::Bubble,
            handled: false,
            modifiers: Modifiers::NONE,
            window: None,
            position: Point::default(),
            buttons: Buttons::default(),
            button: None,
            clicks: 0,
            delta: Point::default(),
            key: Key::None,
            text: "".into(),
            method: FocusMethod::default(),
            area: None,
            data: Value::Null,
            drag: None,
            effects: DragEffects::NONE,
        }
    }

    /// Position de la souris dans un element (`GetPosition`).
    pub fn position_in(&self, tree: &Tree, id: ElementId) -> Point {
        tree.to_local(id, self.window, self.position)
    }

    /// Vrai si ce bouton est tenu.
    pub fn is_down(&self, button: PointerButton) -> bool {
        self.buttons.contains(button)
    }
}

pub(super) type Handler = Rc<dyn Fn(&mut Tree, ElementId, &mut Event)>;

/// Un gestionnaire pose par l'application.
#[derive(Clone)]
pub(super) struct Registered {
    pub kind: EventKind,
    pub phase: Phase,
    /// Recoit aussi un evenement deja pris (`handledEventsToo`).
    pub even_handled: bool,
    pub run: Handler,
}

impl Tree {
    /// Appelle `run` quand un evenement passe par un element (`AddHandler`), une fois que ses parents, en descendant, ou ses enfants, en remontant, l'ont eu.
    pub fn on(&mut self, id: ElementId, kind: EventKind, run: impl Fn(&mut Self, ElementId, &mut Event) + 'static) {
        self.add_handler(id, kind, Phase::Bubble, false, run);
    }

    /// Le meme, en choisissant la phase, et s'il faut aussi recevoir un evenement deja pris.
    pub fn add_handler(
        &mut self,
        id: ElementId,
        kind: EventKind,
        phase: Phase,
        even_handled: bool,
        run: impl Fn(&mut Self, ElementId, &mut Event) + 'static,
    ) {
        self.input.handlers.entry(id).or_default().push(Registered {
            kind,
            phase,
            even_handled,
            run: Rc::new(run),
        });
    }

    /// Parent par lequel passe un evenement : le parent visuel, ou ce qui a ouvert une fenetre surgie.
    pub(crate) fn event_parent(&self, id: ElementId) -> Option<ElementId> {
        let element = self.element(id);
        element.visual_parent.or_else(|| {
            let is_popup = self.is_popup_root(id);
            is_popup.then_some(element.logical_parent).flatten()
        })
    }

    /// Un element et ceux par lesquels passent ses evenements, du plus proche au plus lointain.
    pub(crate) fn event_route(&self, id: ElementId) -> Vec<ElementId> {
        let get = |id: &ElementId| self.get(*id).is_some();
        std::iter::successors(Some(id).filter(get), |id| self.event_parent(*id).filter(get)).collect()
    }

    /// Fait suivre un evenement a travers l'arbre. Rend vrai s'il a ete pris.
    pub fn raise(&mut self, event: &mut Event) -> bool {
        let route = if event.kind.is_direct() {
            vec![event.source]
        } else {
            self.event_route(event.source)
        };
        if event.kind.tunnels() {
            event.phase = Phase::Tunnel;
            for id in route.iter().rev() {
                self.deliver(*id, event);
            }
        }
        event.phase = Phase::Bubble;
        for id in route {
            self.deliver(id, event);
        }
        self.route_finished(event);
        event.handled
    }

    /// Un evenement arrive a un element : son type d'abord, puis l'application.
    fn deliver(&mut self, id: ElementId, event: &mut Event) {
        if self.get(id).is_none() {
            return;
        }
        if !event.handled {
            self.react(id, event);
        }
        if let Some(handlers) = self.input.handlers.get(&id) {
            let wanted = |handler: &&Registered| handler.kind == event.kind && handler.phase == event.phase;
            let handlers: Vec<Registered> = handlers.iter().filter(wanted).cloned().collect();
            for handler in handlers {
                if !event.handled || handler.even_handled {
                    (handler.run)(self, id, event);
                }
            }
        }
        if event.phase == Phase::Bubble && !event.handled {
            self.call_named(id, event);
        }
    }

    /// Methodes que le fichier de la vue nomme : `PointerPressed="OnRowPressed"`.
    fn call_named(&mut self, id: ElementId, event: &mut Event) {
        let Some(element) = self.get(id) else { return };
        if element.events.is_empty() {
            return;
        }
        let name = event.kind.name();
        let methods: Vec<Rc<str>> = (element.events.iter())
            .filter(|(event, _)| **event == *name)
            .map(|(_, method)| method.clone())
            .collect();
        for method in methods {
            if let Some(run) = self.ui().handler(&method) {
                run(self, id, event);
            }
        }
    }
}
