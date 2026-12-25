//! La barre de titre qu'Avalonia dessine lui-meme sur Windows (`TitleBar`, `CaptionButtons`), et ce que l'interface demande a sa fenetre.
//!
//! La fenetre du systeme suit les proprietes de la racine : `WindowState`, `Title`, `IsExtendedIntoWindowDecorations`... Sans fenetre, ce module marche de la
//! meme facon : un essai lit l'etat et les demandes.

use crate::{
    controls,
    input::{EventKind, PointerButton},
    registry::{PropertyId, properties as p, types as t},
    tree::{ElementId, Tree},
    value::{Thickness, Value, enums::WindowState},
};

/// Ce que l'interface demande au systeme, et qui n'est pas un etat de la fenetre.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowRequest {
    /// Le bouton tenu deplace la fenetre jusqu'a ce qu'il soit lache (`Window.BeginMoveDrag`).
    Move,
    /// Fermer, si rien ne s'y oppose (`Window.Close`).
    Close,
    /// Passer devant et prendre le clavier (`Window.Activate`).
    Activate,
}

impl Tree {
    /// Etat de la fenetre : normale, agrandie, reduite.
    pub fn window_state(&self) -> WindowState {
        let root = self.root().filter(|root| self.is_a(*root, t::WINDOW));
        root.map_or(WindowState::Normal, |root| {
            WindowState::from_value(self.enumeration(root, p::WINDOW_STATE))
        })
    }

    /// Change l'etat de la fenetre. Le systeme le suit au prochain tour.
    pub fn set_window_state(&mut self, state: WindowState) {
        if let Some(root) = self.root().filter(|root| self.is_a(*root, t::WINDOW)) {
            self.set_current(root, p::WINDOW_STATE, Value::Enum(state as i32));
        }
    }

    /// Agrandit la fenetre, ou lui rend sa taille.
    pub fn toggle_maximized(&mut self) {
        self.set_window_state(match self.window_state() {
            WindowState::Maximized => WindowState::Normal,
            _ => WindowState::Maximized,
        });
    }

    /// Le bouton enfonce deplace la fenetre : a appeler depuis l'appui. Le systeme tient ensuite la souris, et son relachement n'arrive pas ici.
    pub fn begin_window_move(&mut self) {
        self.release_pointer();
        self.behaviours.window_requests.push(WindowRequest::Move);
    }

    /// Demande la fermeture de la fenetre.
    pub fn close_window(&mut self) {
        self.behaviours.window_requests.push(WindowRequest::Close);
    }

    /// Demande que la fenetre passe devant.
    pub fn activate_window(&mut self) {
        self.behaviours.window_requests.push(WindowRequest::Activate);
    }

    /// Les demandes faites depuis le dernier appel, dans l'ordre.
    pub fn take_window_requests(&mut self) -> Vec<WindowRequest> {
        std::mem::take(&mut self.behaviours.window_requests)
    }

    /// Montre la barre de titre d'Avalonia, haute de `height` : le systeme n'en dessine pas. `None` la cache.
    pub fn set_managed_title_bar(&mut self, height: Option<f64>) {
        let Some(root) = self.root().filter(|root| self.is_a(*root, t::WINDOW)) else {
            return;
        };
        self.set_current(root, p::WINDOW_IS_EXTENDED, Value::Bool(height.is_some()));
        let margin = Thickness {
            top: height.unwrap_or(0.0),
            ..Thickness::default()
        };
        self.set_current(root, p::WINDOW_DECORATION_MARGIN, Value::Thickness(margin));
    }

    /// Valeurs que `TitleBar.UpdateSize` donne a la barre et a ses boutons.
    pub(crate) fn title_bar_value(&self, id: ElementId, property: PropertyId) -> Option<Value> {
        let window = self.root().filter(|root| self.is_a(*root, t::WINDOW))?;
        let is_bar = self.is_a(id, t::TITLE_BAR);
        match property {
            p::IS_VISIBLE if is_bar => Some(Value::Bool(self.bool(window, p::WINDOW_IS_EXTENDED))),
            p::MARGIN if is_bar => Some(self.value(window, p::WINDOW_OFF_SCREEN_MARGIN)).filter(|margin| !margin.is_null()),
            p::HEIGHT => match self.value(window, p::WINDOW_DECORATION_MARGIN) {
                Value::Thickness(margin) => Some(Value::Double(margin.top)),
                _ => None,
            },
            _ => None,
        }
    }

    /// `CaptionButtons.UpdateRestoreButtonState` et `UpdateMinimizeButtonState`.
    pub(crate) fn caption_button_enabled(&self, id: ElementId) -> Option<Value> {
        let window = self.root().filter(|root| self.is_a(*root, t::WINDOW))?;
        let is_restore = self.element(id).name.as_deref() == Some("PART_RestoreButton");
        let needed = match self.window_state() {
            _ if !is_restore => p::WINDOW_CAN_MINIMIZE,
            WindowState::Maximized | WindowState::FullScreen => p::WINDOW_CAN_RESIZE,
            WindowState::Normal => p::WINDOW_CAN_MAXIMIZE,
            WindowState::Minimized => return Some(Value::Bool(true)),
        };
        Some(Value::Bool(self.bool(window, needed)))
    }

    /// Un bouton de la barre de titre. Rend faux si c'en est un autre.
    pub(super) fn caption_clicked(&mut self, id: ElementId) -> bool {
        let element = self.element(id);
        let is_caption = element.templated_parent.is_some_and(|parent| self.is_a(parent, t::CAPTION_BUTTONS));
        if !is_caption || !controls::is_effectively_enabled(self, id) {
            return false;
        }
        match element.name.as_deref() {
            Some("PART_CloseButton") => self.close_window(),
            Some("PART_RestoreButton") => self.toggle_maximized(),
            Some("PART_MinimizeButton") => self.set_window_state(WindowState::Minimized),
            Some("PART_FullScreenButton") => self.set_window_state(match self.window_state() {
                WindowState::FullScreen => WindowState::Normal,
                _ => WindowState::FullScreen,
            }),
            _ => return false,
        }
        true
    }
}

/// `WindowTitleBar.Attach` : la barre dessinee par le poste deplace la fenetre, et un double clic l'agrandit ou lui rend sa taille.
pub fn attach_title_bar(tree: &mut Tree, bar: ElementId) {
    let is_interactive = |tree: &Tree, source: ElementId| {
        std::iter::once(source)
            .chain(tree.visual_ancestors(source))
            .any(|id| tree.is_a(id, t::BUTTON) || tree.is_a(id, t::TEXT_BOX))
    };
    tree.on(bar, EventKind::PointerPressed, move |tree, _, event| {
        if event.is_down(PointerButton::Left) && event.clicks == 1 && !is_interactive(tree, event.source) {
            tree.begin_window_move();
        }
    });
    tree.on(bar, EventKind::DoubleTapped, move |tree, _, event| {
        if !is_interactive(tree, event.source) {
            tree.toggle_maximized();
        }
    });
}
