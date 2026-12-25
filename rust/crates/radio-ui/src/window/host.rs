//! Une fenetre du systeme et l'arbre qu'elle montre : portage de ce que `WindowImpl` et `Window` se disent dans Avalonia.

use std::{num::NonZeroU32, path::PathBuf, rc::Rc, time::Duration};

use skia_safe::{AlphaType, ColorType, Data, ISize, Image, ImageInfo, image::CachingHint};
use winit::{
    dpi::{LogicalPosition, LogicalSize, PhysicalPosition, PhysicalSize, Position},
    event::{ElementState, Ime, KeyEvent, MouseButton, WindowEvent},
    event_loop::{ActiveEventLoop, OwnedDisplayHandle},
    keyboard::{KeyLocation, PhysicalKey},
    platform::modifier_supplement::KeyEventExtModifierSupplement,
    window::{Icon, UserAttentionType, Window, WindowAttributes, WindowId as SystemId},
};

use super::{
    Known, Screen as Display, SystemClipboard, WindowError, WindowFrame, WindowId, WindowOptions, WindowPlace, Windows, frame::Frame,
    platform, screen_info, translate,
};
use crate::{
    behaviour::WindowRequest,
    input::{DragData, DragEffects, Modifiers, Screen},
    registry::properties as p,
    tree::{ElementId, Tree},
    value::{
        Point, Rect, Size, Value,
        enums::{WindowStartupLocation, WindowState},
    },
};

/// Taille d'une fenetre qui ne donne pas la sienne.
const DEFAULT_SIZE: Size = Size::new(800.0, 600.0);
/// Temps entre deux lectures de la souris pendant un glisser venu du systeme, qui n'annonce pas ses deplacements.
const DRAG_PERIOD: Duration = Duration::from_millis(40);

pub struct Host {
    pub id: WindowId,
    pub tree: Tree,
    pub options: WindowOptions,
    window: Rc<Window>,
    screen: softbuffer::Surface<OwnedDisplayHandle, Rc<Window>>,
    frame: Frame,
    /// Taille de la memoire de l'ecran.
    screen_size: PhysicalSize<u32>,
    /// Le systeme a perdu l'image : tout est a recopier.
    is_lost: bool,
    is_hidden: bool,
    /// Vrai si l'interface dessine elle-meme le cadre.
    is_frame_drawn: bool,
    state: WindowState,
    is_active: bool,
    /// La place a change depuis qu'elle a ete dite.
    is_moved: bool,
    title: String,
    cursor: String,
    pointer: Point,
    /// Fenetre, principale ou surgie, ou se trouve la souris.
    over: Option<ElementId>,
    /// Boutons tenus, et fenetre ou le premier a ete enfonce : elle recoit tout jusqu'au dernier relachement.
    held: u32,
    modifiers: Modifiers,
    /// Place du curseur de texte donnee a la methode de saisie.
    text_area: Option<Rect>,
    is_composing: bool,
    files: Files,
}

/// Fichiers glisses depuis un autre programme : le systeme les annonce un par un.
#[derive(Default)]
struct Files {
    hovering: Vec<PathBuf>,
    dropped: Vec<PathBuf>,
    /// Vrai une fois l'arbre prevenu.
    is_inside: bool,
    is_left: bool,
}

impl Host {
    pub fn open(
        id: WindowId,
        mut tree: Tree,
        options: WindowOptions,
        events: &ActiveEventLoop,
        display: &Display,
        now: Duration,
    ) -> Result<Self, WindowError> {
        let root = tree.root();
        let length = |property| root.map_or(f64::NAN, |root| tree.double(root, property));
        let or = |length: f64, default: f64| if length.is_finite() { length } else { default };
        let size = LogicalSize::new(or(length(p::WIDTH), DEFAULT_SIZE.width), or(length(p::HEIGHT), DEFAULT_SIZE.height));
        let least = LogicalSize::new(or(length(p::MIN_WIDTH), 0.0), or(length(p::MIN_HEIGHT), 0.0));
        let flag = |property, default| root.map_or(default, |root| tree.bool(root, property));
        let extends = flag(p::WINDOW_EXTENDS_CLIENT_AREA, false);
        let is_frame_drawn = extends
            && match options.frame {
                WindowFrame::Platform => cfg!(windows),
                WindowFrame::Drawn => true,
                WindowFrame::System => false,
            };
        let state = tree.window_state();
        let title = title(&tree);
        let mut attributes = Window::default_attributes()
            .with_title(&title)
            .with_inner_size(size)
            .with_min_inner_size(least)
            .with_resizable(flag(p::WINDOW_CAN_RESIZE, true))
            .with_active(options.is_activated)
            .with_decorations(!is_frame_drawn)
            .with_maximized(state == WindowState::Maximized)
            .with_window_icon(options.icon.as_deref().and_then(icon))
            // Montree avec sa premiere image.
            .with_visible(false);
        if extends && options.frame != WindowFrame::System {
            attributes = under_title_bar(attributes);
        }
        let place = root.map(|root| tree.enumeration(root, p::WINDOW_STARTUP_LOCATION));
        if let Some((x, y)) = options.position {
            attributes = attributes.with_position(PhysicalPosition::new(x, y));
        } else if place.is_some_and(|place| place != WindowStartupLocation::Manual as i32)
            && let Some(centre) = centred(events, size)
        {
            attributes = attributes.with_position(centre);
        }
        let window = Rc::new(events.create_window(attributes)?);
        let screen = softbuffer::Surface::new(display, window.clone())?;
        tree.set_clipboard(Rc::new(SystemClipboard::default()));
        let height = root.map_or(-1.0, |root| tree.double(root, p::WINDOW_TITLE_BAR_HEIGHT));
        tree.set_managed_title_bar(is_frame_drawn.then_some(if height < 0.0 { 32.0 } else { height }));
        let mut host = Self {
            id,
            tree,
            options,
            screen,
            frame: Frame::default(),
            screen_size: PhysicalSize::default(),
            is_lost: true,
            is_hidden: false,
            is_frame_drawn,
            state,
            is_active: false,
            is_moved: false,
            title,
            cursor: String::new(),
            pointer: Point::default(),
            over: None,
            held: 0,
            modifiers: Modifiers::NONE,
            text_area: None,
            is_composing: false,
            files: Files::default(),
            window,
        };
        host.resize(host.window.inner_size());
        host.tick(now);
        host.render()?;
        host.window.set_visible(true);
        Ok(host)
    }

    pub fn system_id(&self) -> SystemId {
        self.window.id()
    }

    /// Ferme la fenetre. Rend ce qu'il reste a faire une fois qu'elle l'est.
    pub fn close(mut self) -> Option<Box<dyn FnOnce()>> {
        self.options.on_closed.take()
    }

    pub fn activate(&mut self) {
        if self.tree.window_state() == WindowState::Minimized {
            self.tree.set_window_state(WindowState::Normal);
            self.follow_state();
        }
        self.window.focus_window();
        if !self.window.has_focus() {
            // Un systeme peut refuser qu'une fenetre prenne le clavier d'elle-meme : elle se signale alors.
            self.window.request_user_attention(Some(UserAttentionType::Informational));
        }
    }

    /// Dit aux autres ou est la fenetre.
    pub fn publish(&self, windows: &Windows) {
        let known = Known {
            place: self.place(),
            is_active: self.is_active,
            screen: self.window.current_monitor().map(|monitor| {
                let primary = self.window.primary_monitor();
                screen_info(&monitor, primary.as_ref())
            }),
        };
        windows.0.windows.borrow_mut().insert(self.id, known);
    }

    fn place(&self) -> WindowPlace {
        let position = self.window.outer_position().unwrap_or_default();
        let size = self.size();
        WindowPlace {
            x: position.x,
            y: position.y,
            width: size.width,
            height: size.height,
            state: self.state,
        }
    }

    /// Taille du contenu, en unites de mise en page.
    fn size(&self) -> Size {
        let size = self.window.inner_size();
        let scale = self.tree.scale();
        Size::new(f64::from(size.width) / scale, f64::from(size.height) / scale)
    }

    fn resize(&mut self, size: PhysicalSize<u32>) {
        // Une fenetre reduite n'a pas de taille : elle garde sa mise en page.
        if size.width == 0 || size.height == 0 {
            return;
        }
        self.tree.set_scale(self.window.scale_factor());
        let size = self.size();
        if let Some(root) = self.tree.root() {
            self.tree.set_current(root, p::WIDTH, Value::Double(size.width));
            self.tree.set_current(root, p::HEIGHT, Value::Double(size.height));
        }
        // Les fenetres surgies sont dans l'image de celle-ci.
        self.tree.set_screen(Screen {
            origin: Point::default(),
            work_area: Rect::from_size(size),
        });
        self.tree.layout(size);
        self.is_moved = true;
    }

    // --- Ce que le systeme dit. ---

    pub fn event(&mut self, event: WindowEvent, windows: &Windows) {
        match event {
            WindowEvent::Resized(size) => {
                self.resize(size);
                self.learn_state();
            }
            WindowEvent::ScaleFactorChanged { .. } => self.resize(self.window.inner_size()),
            WindowEvent::Moved(_) => self.is_moved = true,
            WindowEvent::CloseRequested => windows.request_close(self.id),
            WindowEvent::Focused(is_active) => {
                self.is_active = is_active;
                self.is_moved = true;
                self.learn_state();
                if !is_active {
                    self.held = 0;
                    self.tree.window_deactivated();
                    self.tree.release_pointer();
                }
            }
            WindowEvent::Occluded(is_hidden) => {
                self.is_hidden = is_hidden;
                self.is_lost |= !is_hidden;
            }
            WindowEvent::RedrawRequested => self.is_lost = true,
            WindowEvent::ModifiersChanged(modifiers) => self.modifiers = translate::modifiers(modifiers.state()),
            // Des touches deja tenues quand la fenetre prend le clavier : Avalonia ne les annonce pas.
            WindowEvent::KeyboardInput { is_synthetic: true, .. } => {}
            WindowEvent::KeyboardInput { event, .. } => self.key(&event),
            WindowEvent::Ime(ime) => self.compose(ime),
            WindowEvent::CursorMoved { position, .. } => {
                self.pointer = translate::point(position, self.tree.scale());
                self.pointer_moved();
            }
            WindowEvent::CursorLeft { .. } => {
                if self.held == 0
                    && let Some(over) = self.over.take()
                {
                    self.leave(over);
                }
            }
            WindowEvent::MouseInput { state, button, .. } => self.mouse_button(button, state == ElementState::Pressed),
            WindowEvent::MouseWheel { delta, .. } => {
                if let Some((window, position)) = self.target() {
                    let delta = translate::wheel(delta, self.tree.scale());
                    self.tree.pointer_wheel(window, position, delta, self.modifiers);
                }
            }
            WindowEvent::HoveredFile(path) => self.files.hovering.push(path),
            WindowEvent::HoveredFileCancelled => self.files.is_left = true,
            WindowEvent::DroppedFile(path) => self.files.dropped.push(path),
            _ => {}
        }
    }

    fn key(&mut self, event: &KeyEvent) {
        let code = match event.physical_key {
            PhysicalKey::Code(code) => Some(code),
            PhysicalKey::Unidentified(_) => None,
        };
        // Le pave numerique change de sens avec son verrouillage, qui est un modificateur.
        let logical = if event.location == KeyLocation::Numpad {
            event.logical_key.clone()
        } else {
            event.key_without_modifiers()
        };
        let key = platform::key(event).unwrap_or_else(|| translate::key(&logical, code, event.location));
        let is_down = event.state == ElementState::Pressed;
        let modifiers = translate::modifiers_during(key, is_down, self.modifiers);
        if !is_down {
            self.tree.key_up(key, modifiers);
        } else if !self.tree.key_down(key, modifiers)
            && let Some(text) = translate::text(event.text.as_deref(), modifiers)
        {
            self.tree.text_input(text);
        }
    }

    fn compose(&mut self, ime: Ime) {
        match ime {
            Ime::Preedit(text, caret) => {
                // Un texte vide termine une composition ; il arrive aussi sans qu'aucune n'ait commence.
                if self.is_composing || !text.is_empty() {
                    self.is_composing = !text.is_empty();
                    self.tree.set_preedit(&text, caret.map(|(start, _)| start));
                }
            }
            Ime::Commit(text) => {
                if std::mem::take(&mut self.is_composing) {
                    self.tree.set_preedit("", None);
                }
                self.tree.text_input(&text);
            }
            Ime::Enabled | Ime::Disabled => {}
        }
    }

    // --- La souris. ---

    /// Fenetre qui recoit la souris, principale ou surgie, et position dedans.
    fn target(&self) -> Option<(ElementId, Point)> {
        let windows = self.tree.windows();
        let main = *windows.first()?;
        let holder = self.over.filter(|over| self.held > 0 && windows.contains(over));
        let window = holder.unwrap_or_else(|| {
            let is_under = |window: &ElementId| self.tree.popup_bounds(*window).is_some_and(|bounds| bounds.contains(self.pointer));
            windows.iter().skip(1).rev().copied().find(is_under).unwrap_or(main)
        });
        let origin = self.tree.window_origin(window);
        Some((window, Point::new(self.pointer.x - origin.x, self.pointer.y - origin.y)))
    }

    fn leave(&mut self, window: ElementId) {
        if self.tree.windows().contains(&window) {
            self.tree.pointer_left(window);
        }
    }

    fn pointer_moved(&mut self) {
        if self.edge().is_some() {
            if let Some(over) = self.over.take() {
                self.leave(over);
            }
            return;
        }
        let Some((window, position)) = self.target() else { return };
        if let Some(old) = self.over.replace(window).filter(|old| *old != window) {
            self.leave(old);
        }
        self.tree.pointer_moved(window, position, self.modifiers);
    }

    fn mouse_button(&mut self, button: MouseButton, is_down: bool) {
        if let Some(edge) = self.edge().filter(|_| is_down && button == MouseButton::Left) {
            // Le systeme tient la souris jusqu'au relachement. S'il refuse, la fenetre garde sa taille.
            let _ = self.window.drag_resize_window(edge);
            return;
        }
        let Some(button) = translate::button(button) else { return };
        let Some((window, position)) = self.target() else { return };
        self.over = Some(window);
        if is_down {
            self.held += 1;
            self.tree.pointer_pressed(window, position, button, self.modifiers);
        } else {
            self.tree.pointer_released(window, position, button, self.modifiers);
            self.held = self.held.saturating_sub(1);
        }
    }

    /// Bord sous la souris, si l'interface dessine le cadre.
    fn edge(&self) -> Option<winit::window::ResizeDirection> {
        let is_free = self.is_frame_drawn && self.held == 0 && self.state == WindowState::Normal;
        let can_resize = || self.tree.root().is_some_and(|root| self.tree.bool(root, p::WINDOW_CAN_RESIZE));
        (is_free && can_resize())
            .then(|| translate::edge(self.pointer, self.size()))
            .flatten()
    }

    // --- Fichiers venus du systeme. ---

    /// Dit a l'arbre ce que le systeme a annonce, fichier par fichier, depuis le dernier tour. Rend vrai si des fichiers survolent la fenetre.
    fn follow_files(&mut self) -> bool {
        let all = DragEffects::COPY | DragEffects::MOVE | DragEffects::LINK;
        if self.files.hovering.is_empty() && self.files.dropped.is_empty() {
            return false;
        }
        if let Some((x, y)) = platform::pointer_in(&self.window) {
            self.pointer = translate::point(PhysicalPosition::new(x.into(), y.into()), self.tree.scale());
        }
        let Some((window, position)) = self.target() else { return false };
        let dropped = std::mem::take(&mut self.files.dropped);
        if !std::mem::replace(&mut self.files.is_inside, true) {
            let files = if dropped.is_empty() { &self.files.hovering } else { &dropped };
            let data = DragData::of_files(files.iter().cloned());
            self.tree.drag_entered(window, position, data, all, self.modifiers);
        }
        if !dropped.is_empty() {
            self.tree.dropped(window, position, all, self.modifiers);
        } else if self.files.is_left {
            self.tree.drag_left(window);
        } else {
            self.tree.drag_over(window, position, all, self.modifiers);
            return true;
        }
        self.files = Files::default();
        false
    }

    // --- Ce que l'arbre demande. ---

    /// Un tour de l'arbre. Rend l'heure de la prochaine minuterie.
    pub fn tick(&mut self, now: Duration) -> Option<Duration> {
        let is_hovered = self.follow_files();
        let next = self.tree.tick(now);
        next.into_iter().chain(is_hovered.then(|| now + DRAG_PERIOD)).min()
    }

    /// Accorde la fenetre a l'arbre.
    pub fn follow(&mut self, windows: &Windows) {
        for request in self.tree.take_window_requests() {
            match request {
                WindowRequest::Move => {
                    self.held = 0;
                    // Un systeme sans deplacement a la souris garde la fenetre en place.
                    let _ = self.window.drag_window();
                }
                WindowRequest::Close => windows.request_close(self.id),
                WindowRequest::Activate => windows.activate(self.id),
            }
        }
        self.follow_state();
        let title = title(&self.tree);
        if title != self.title {
            self.window.set_title(&title);
            self.title = title;
        }
        self.follow_cursor();
        self.follow_text();
        if std::mem::take(&mut self.is_moved) {
            self.publish(windows);
            if let Some(placed) = &self.options.on_placed {
                placed(self.place());
            }
        }
    }

    /// L'interface a change l'etat de la fenetre.
    fn follow_state(&mut self) {
        let state = self.tree.window_state();
        let before = std::mem::replace(&mut self.state, state);
        if state == before {
            return;
        }
        if before == WindowState::FullScreen {
            self.window.set_fullscreen(None);
        }
        match state {
            WindowState::Minimized => self.window.set_minimized(true),
            WindowState::FullScreen => self.window.set_fullscreen(Some(winit::window::Fullscreen::Borderless(None))),
            WindowState::Normal | WindowState::Maximized => {
                if before == WindowState::Minimized {
                    self.window.set_minimized(false);
                }
                self.window.set_maximized(state == WindowState::Maximized);
            }
        }
        self.is_moved = true;
    }

    /// Le systeme a change l'etat de la fenetre : un raccourci, la barre des taches, un bord de l'ecran.
    fn learn_state(&mut self) {
        let state = if self.window.is_minimized() == Some(true) {
            WindowState::Minimized
        } else if self.window.fullscreen().is_some() {
            WindowState::FullScreen
        } else if self.window.is_maximized() {
            WindowState::Maximized
        } else {
            WindowState::Normal
        };
        if state != self.state {
            self.state = state;
            self.tree.set_window_state(state);
            self.is_moved = true;
        }
    }

    fn follow_cursor(&mut self) {
        let cursor = match (self.edge(), self.tree.drag_effect()) {
            (Some(edge), _) => {
                self.window.set_cursor(winit::window::CursorIcon::from(edge));
                self.cursor = "bord".to_owned();
                return;
            }
            (None, Some(effect)) => translate::drag_cursor(effect).to_owned(),
            (None, None) => self.tree.cursor(),
        };
        if cursor == self.cursor {
            return;
        }
        let icon = translate::cursor(&cursor);
        self.window.set_cursor_visible(icon.is_some());
        if let Some(icon) = icon {
            self.window.set_cursor(icon);
        }
        self.cursor = cursor;
    }

    /// La methode de saisie suit le curseur du champ qui a le focus.
    fn follow_text(&mut self) {
        let area = self.tree.text_cursor().map(|(window, area)| {
            let origin = self.tree.window_origin(window);
            Rect::new(area.x + origin.x, area.y + origin.y, area.width, area.height)
        });
        if area == self.text_area {
            return;
        }
        if area.is_some() != self.text_area.is_some() {
            self.window.set_ime_allowed(area.is_some());
        }
        if let Some(area) = area {
            let size = LogicalSize::new(area.width.max(1.0), area.height);
            self.window.set_ime_cursor_area(LogicalPosition::new(area.x, area.y), size);
        }
        self.text_area = area;
    }

    // --- L'image. ---

    /// Dessine ce qui a change et le montre. Rend vrai si l'image est nouvelle.
    pub fn render(&mut self) -> Result<bool, WindowError> {
        let size = self.window.inner_size();
        let (Some(width), Some(height)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else {
            return Ok(false);
        };
        if self.is_hidden || self.state == WindowState::Minimized {
            return Ok(false);
        }
        let is_new = self.frame.draw(&mut self.tree, ISize::new(size.width as i32, size.height as i32));
        if !is_new && !self.is_lost {
            return Ok(false);
        }
        if size != self.screen_size {
            self.screen.resize(width, height)?;
            self.screen_size = size;
        }
        let mut screen = self.screen.buffer_mut()?;
        let age = if std::mem::take(&mut self.is_lost) { 0 } else { screen.age() };
        let areas = self.frame.stale(age);
        self.frame.copy(&areas, &mut screen, size.width as usize);
        let damage: Vec<softbuffer::Rect> = areas.iter().filter_map(damage).collect();
        self.window.pre_present_notify();
        screen.present_with_damage(&damage)?;
        Ok(is_new)
    }
}

fn damage(area: &skia_safe::IRect) -> Option<softbuffer::Rect> {
    Some(softbuffer::Rect {
        x: u32::try_from(area.left).ok()?,
        y: u32::try_from(area.top).ok()?,
        width: NonZeroU32::new(u32::try_from(area.width()).ok()?)?,
        height: NonZeroU32::new(u32::try_from(area.height()).ok()?)?,
    })
}

fn title(tree: &Tree) -> String {
    let title = tree.root().map(|root| tree.value(root, p::WINDOW_TITLE));
    title.and_then(|title| title.as_text().map(str::to_owned)).unwrap_or_default()
}

/// Coin d'une fenetre au milieu de la place libre de l'ecran principal.
fn centred(events: &ActiveEventLoop, size: LogicalSize<f64>) -> Option<Position> {
    let monitor = events.primary_monitor().or_else(|| events.available_monitors().next())?;
    let area = platform::work_area(&monitor);
    let size: PhysicalSize<i32> = size.to_physical(monitor.scale_factor());
    // Une fenetre plus grande que l'ecran garde sa barre de titre visible.
    let corner = PhysicalPosition::new(
        area.x + ((area.width - size.width) / 2).max(0),
        area.y + ((area.height - size.height) / 2).max(0),
    );
    Some(corner.into())
}

fn icon(encoded: &[u8]) -> Option<Icon> {
    let image = Image::from_encoded(Data::new_copy(encoded))?;
    let info = ImageInfo::new(image.dimensions(), ColorType::RGBA8888, AlphaType::Unpremul, None);
    let mut pixels = vec![0; info.compute_min_byte_size()];
    let is_read = image.read_pixels(&info, &mut pixels, info.min_row_bytes(), (0, 0), CachingHint::Disallow);
    is_read
        .then(|| Icon::from_rgba(pixels, image.width() as u32, image.height() as u32).ok())
        .flatten()
}

/// Le contenu passe sous la barre de titre, qui garde ses boutons.
#[cfg(target_os = "macos")]
fn under_title_bar(attributes: WindowAttributes) -> WindowAttributes {
    use winit::platform::macos::WindowAttributesExtMacOS;
    attributes
        .with_titlebar_transparent(true)
        .with_title_hidden(true)
        .with_fullsize_content_view(true)
}

/// Une fenetre sans cadre garde l'ombre du systeme.
#[cfg(windows)]
fn under_title_bar(attributes: WindowAttributes) -> WindowAttributes {
    use winit::platform::windows::WindowAttributesExtWindows;
    attributes.with_undecorated_shadow(true)
}

#[cfg(not(any(windows, target_os = "macos")))]
fn under_title_bar(attributes: WindowAttributes) -> WindowAttributes {
    attributes
}
