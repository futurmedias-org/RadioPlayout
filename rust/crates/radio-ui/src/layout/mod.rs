//! Mise en page : portage de `Layoutable`, `LayoutHelper` et des controles qui placent leurs enfants.
//!
//! Avalonia ne remesure que ce qui change. Ici une passe refait tout l'arbre, ce qui evite de suivre les dependances ; en echange, une passe est
//! recommencee tant que ce qu'elle a lu (taille d'un element, etat d'un controle) change encore, comme le fait le gestionnaire d'Avalonia.

mod grid;
mod panels;
mod shape;
mod text;
mod virtual_stack;

use std::cell::Cell;

pub(crate) use shape::{defining_geometry, geometry_transform};
pub(crate) use text::text_top;

use crate::{
    controls,
    math::Rounding,
    registry::{properties as p, types as t},
    tree::{ElementId, Tree},
    value::{
        Matrix, Point, Rect, Size, Thickness, Value,
        enums::{HorizontalAlignment, VerticalAlignment},
    },
    views,
};
use text::LaidText;

/// Nombre de passes au-dela duquel une mise en page qui ne se stabilise pas est gardee telle quelle.
const MAX_PASSES: u32 = 10;

/// Ce que la mise en page garde d'un element.
#[derive(Debug, Default)]
pub(crate) struct LayoutState {
    /// Passe de la derniere mesure, et taille offerte ce jour-la.
    pass: u64,
    available: Size,
    /// Taille demandee, marge comprise.
    pub desired: Size,
    /// Place dans le parent visuel.
    pub bounds: Rect,
    /// Vrai si une valeur a ete calculee d'apres la taille de l'element : si elle change, la mise en page est a refaire.
    observed: Cell<bool>,
    /// Partie d'une glissiere sans course, qui n'est ni placee ni dessinee.
    pub hidden: bool,
    grid: Option<Box<grid::Grid>>,
    pub text: Option<LaidText>,
    /// Contenu et fenetre d'un `ScrollContentPresenter`.
    extent: Size,
    viewport: Size,
    virtual_stack: Option<virtual_stack::VirtualStack>,
    /// Echelle d'un `Viewbox`, posee sur son contenu.
    pub scale: Option<(f64, f64)>,
}

impl Tree {
    /// Place tout l'arbre dans une fenetre.
    pub fn layout(&mut self, size: Size) {
        let Some(root) = self.root() else { return };
        for _ in 0..MAX_PASSES {
            for _ in 0..MAX_PASSES {
                let version = self.version();
                self.next_pass();
                measure(self, root, size);
                arrange(self, root, Rect::from_size(size));
                if self.version() == version {
                    break;
                }
            }
            let resized = views::update_sizes(self);
            if !virtual_stack::update_viewports(self) && !resized {
                break;
            }
        }
    }

    /// Place d'un element dans son parent visuel.
    pub fn bounds(&self, id: ElementId) -> Rect {
        let layout = &self.element(id).layout;
        layout.observed.set(true);
        layout.bounds
    }

    /// Tailles du contenu et de la fenetre d'un `ScrollViewer`.
    pub fn scroll_sizes(&self, viewer: ElementId) -> (Size, Size) {
        let presenter = self.template_part(viewer, "PART_ContentPresenter");
        presenter.map_or_else(Default::default, |presenter| {
            let layout = &self.element(presenter).layout;
            layout.observed.set(true);
            (layout.extent, layout.viewport)
        })
    }

    /// Vrai si l'element occupe une place dans son parent.
    pub fn is_visible(&self, id: ElementId) -> bool {
        !self.element(id).layout.hidden && self.bool(id, p::IS_VISIBLE)
    }

    /// Arrondi a appliquer aux enfants et a la taille d'un element.
    pub(crate) fn rounding(&self, id: ElementId) -> Option<Rounding> {
        self.bool(id, p::USE_LAYOUT_ROUNDING).then_some(Rounding(self.scale()))
    }

    fn set_bounds(&mut self, id: ElementId, bounds: Rect) {
        let layout = &mut self.element_mut(id).layout;
        if layout.bounds != bounds {
            layout.bounds = bounds;
            if layout.observed.replace(false) {
                self.changed();
            }
        }
    }

    pub(crate) fn desired(&self, id: ElementId) -> Size {
        self.element(id).layout.desired
    }
}

fn round_thickness(rounding: Option<Rounding>, thickness: Thickness) -> Thickness {
    rounding.map_or(thickness, |rounding| rounding.thickness(thickness))
}

fn round_up(rounding: Option<Rounding>, size: Size) -> Size {
    rounding.map_or(size, |rounding| rounding.size_up(size))
}

/// Tailles minimale et maximale d'un element, `Width` et `Height` comprises.
fn limits(tree: &Tree, id: ElementId) -> (Size, Size) {
    let axis = |length, min, max| {
        let length = tree.double(id, length);
        let (min, max) = (tree.double(id, min), tree.double(id, max));
        let (low, high) = if length.is_nan() { (0.0, f64::INFINITY) } else { (length, length) };
        let max = high.min(max).max(min);
        (max.min(low).max(min), max)
    };
    let (min_width, max_width) = axis(p::WIDTH, p::MIN_WIDTH, p::MAX_WIDTH);
    let (min_height, max_height) = axis(p::HEIGHT, p::MIN_HEIGHT, p::MAX_HEIGHT);
    (Size::new(min_width, min_height), Size::new(max_width, max_height))
}

/// Mesure un element, et rend la taille qu'il demande, marge comprise.
pub(crate) fn measure(tree: &mut Tree, id: ElementId, available: Size) -> Size {
    let pass = tree.pass();
    let layout = &tree.element(id).layout;
    if layout.pass == pass && layout.available == available {
        return layout.desired;
    }
    let desired = measure_core(tree, id, available);
    let layout = &mut tree.element_mut(id).layout;
    layout.pass = pass;
    layout.available = available;
    layout.desired = desired;
    desired
}

fn measure_core(tree: &mut Tree, id: ElementId, available: Size) -> Size {
    // Le contenu d'un `Popup` a sa propre fenetre : il ne demande aucune place ici, quelle que soit sa taille minimale.
    if !tree.is_visible(id) || tree.is_a(id, t::POPUP) {
        return Size::default();
    }
    controls::apply_template(tree, id);
    let rounding = tree.rounding(id);
    let margin = round_thickness(rounding, tree.thickness(id, p::MARGIN));
    let (min, max) = limits(tree, id);
    let measured = measure_override(tree, id, available.deflate(margin).constrain(max).max(min));
    let size = round_up(rounding, measured.constrain(max).max(min)).constrain(available);
    let size = size.inflate(margin);
    Size::new(size.width.max(0.0), size.height.max(0.0))
}

/// Place un element dans un rectangle de son parent.
pub(crate) fn arrange(tree: &mut Tree, id: ElementId, slot: Rect) {
    // Les boutons d'une glissiere sont places sans avoir ete mesures.
    if tree.element(id).layout.pass != tree.pass() {
        measure(tree, id, slot.size());
    }
    if !tree.is_visible(id) {
        return;
    }
    let rounding = tree.rounding(id);
    let outer = tree.thickness(id, p::MARGIN);
    let margin = round_thickness(rounding, outer);
    let desired = tree.desired(id);
    let horizontal = HorizontalAlignment::from_value(tree.enumeration(id, p::HORIZONTAL_ALIGNMENT));
    let vertical = VerticalAlignment::from_value(tree.enumeration(id, p::VERTICAL_ALIGNMENT));

    let available = slot.size().deflate(margin);
    let mut size = available;
    if horizontal != HorizontalAlignment::Stretch {
        size.width = size.width.min(desired.width - margin.left - margin.right);
    }
    if vertical != VerticalAlignment::Stretch {
        size.height = size.height.min(desired.height - margin.top - margin.bottom);
    }
    let (min, max) = limits(tree, id);
    let size = round_up(rounding, size.constrain(max).max(min));
    let available = round_up(rounding, available);
    let size = arrange_override(tree, id, size).constrain(size);

    // La marge n'est pas arrondie ici : `Layoutable` l'arrondit pour les tailles seulement.
    let (mut x, mut y) = (slot.x + outer.left, slot.y + outer.top);
    match horizontal {
        HorizontalAlignment::Center | HorizontalAlignment::Stretch => x += (available.width - size.width) / 2.0,
        HorizontalAlignment::Right => x += available.width - size.width,
        HorizontalAlignment::Left => {}
    }
    match vertical {
        VerticalAlignment::Center | VerticalAlignment::Stretch => y += (available.height - size.height) / 2.0,
        VerticalAlignment::Bottom => y += available.height - size.height,
        VerticalAlignment::Top => {}
    }
    let origin = Point::new(x, y);
    let origin = rounding.map_or(origin, |rounding| rounding.point(origin));
    tree.set_bounds(id, Rect::new(origin.x, origin.y, size.width, size.height));
}

/// Facon de placer les enfants, choisie d'apres le type de l'element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Behaviour {
    Overlay,
    Grid,
    Stack,
    VirtualStack,
    Dock,
    Wrap,
    Uniform,
    Canvas,
    Track,
    Decorator,
    Presenter,
    ScrollPresenter,
    Viewbox,
    Text,
    TextPresenter,
    Shape,
}

fn behaviour(tree: &Tree, id: ElementId) -> Behaviour {
    [
        (t::GRID, Behaviour::Grid),
        (t::STACK_PANEL, Behaviour::Stack),
        (t::VIRTUALIZING_STACK_PANEL, Behaviour::VirtualStack),
        (t::DOCK_PANEL, Behaviour::Dock),
        (t::WRAP_PANEL, Behaviour::Wrap),
        (t::UNIFORM_GRID, Behaviour::Uniform),
        (t::CANVAS, Behaviour::Canvas),
        (t::TRACK, Behaviour::Track),
        (t::VIEWBOX, Behaviour::Viewbox),
        (t::DECORATOR, Behaviour::Decorator),
        (t::SCROLL_CONTENT_PRESENTER, Behaviour::ScrollPresenter),
        (t::CONTENT_PRESENTER, Behaviour::Presenter),
        (t::TEXT_BLOCK, Behaviour::Text),
        (t::TEXT_PRESENTER, Behaviour::TextPresenter),
        (t::SHAPE, Behaviour::Shape),
    ]
    .into_iter()
    .find(|(kind, _)| tree.is_a(id, *kind))
    .map_or(Behaviour::Overlay, |(_, behaviour)| behaviour)
}

fn measure_override(tree: &mut Tree, id: ElementId, available: Size) -> Size {
    let children = tree.element(id).visual_children.clone();
    match behaviour(tree, id) {
        Behaviour::Overlay => measure_overlay(tree, &children, available),
        Behaviour::Grid => grid::measure(tree, id, available),
        Behaviour::Stack => panels::measure_stack(tree, id, &children, available),
        Behaviour::VirtualStack => virtual_stack::measure_virtual(tree, id, available),
        Behaviour::Dock => panels::measure_dock(tree, id, &children, available),
        Behaviour::Wrap => panels::measure_wrap(tree, id, &children, available),
        Behaviour::Uniform => panels::measure_uniform(tree, id, &children, available),
        Behaviour::Canvas => {
            for child in children {
                measure(tree, child, Size::INFINITE);
            }
            Size::default()
        }
        Behaviour::Track => panels::measure_track(tree, id, available),
        Behaviour::Decorator => {
            // Les couches d'une fenetre se superposent a son contenu, sans compter dans sa taille.
            let (layers, child) = decorated(tree, id);
            measure_overlay(tree, &layers, available);
            let around = around(tree, id, child);
            child.map_or_else(
                || Size::default().inflate(around),
                |child| measure(tree, child, available.deflate(around)).inflate(around),
            )
        }
        Behaviour::Presenter => {
            let around = around(tree, id, children.first().copied());
            measure_overlay(tree, &children, available.deflate(around)).inflate(around)
        }
        Behaviour::ScrollPresenter => {
            let limit = |property, length| if tree.bool(id, property) { f64::INFINITY } else { length };
            let room = Size::new(
                limit(p::CAN_HORIZONTALLY_SCROLL, available.width),
                limit(p::CAN_VERTICALLY_SCROLL, available.height),
            );
            measure_overlay(tree, &children, room).constrain(available)
        }
        Behaviour::Viewbox => {
            let size = measure_overlay(tree, &children, Size::INFINITE);
            let (x, y) = viewbox_scale(tree, id, available, size);
            Size::new(size.width * x, size.height * y)
        }
        Behaviour::Text => text::measure_block(tree, id, available),
        Behaviour::TextPresenter => text::measure_presenter(tree, id, available),
        Behaviour::Shape => shape::measure(tree, id, available),
    }
}

fn arrange_override(tree: &mut Tree, id: ElementId, size: Size) -> Size {
    let children = tree.element(id).visual_children.clone();
    let slot = Rect::from_size(size);
    match behaviour(tree, id) {
        Behaviour::Overlay => children.into_iter().for_each(|child| arrange(tree, child, slot)),
        Behaviour::Grid => grid::arrange(tree, id, size),
        Behaviour::Stack => panels::arrange_stack(tree, id, &children, size),
        Behaviour::VirtualStack => return virtual_stack::arrange_virtual(tree, id, size),
        Behaviour::Dock => panels::arrange_dock(tree, id, &children, size),
        Behaviour::Wrap => panels::arrange_wrap(tree, id, &children, size),
        Behaviour::Uniform => panels::arrange_uniform(tree, id, &children, size),
        Behaviour::Canvas => panels::arrange_canvas(tree, &children, size),
        Behaviour::Track => panels::arrange_track(tree, id, size),
        Behaviour::Decorator => {
            let (layers, child) = decorated(tree, id);
            for layer in layers {
                arrange(tree, layer, slot);
            }
            if let Some(child) = child {
                let around = around(tree, id, Some(child));
                arrange(tree, child, slot.deflate(around));
            }
        }
        Behaviour::Presenter => arrange_content(tree, id, &children, size, Point::default()),
        Behaviour::ScrollPresenter => arrange_scrolled(tree, id, &children, size),
        Behaviour::Viewbox => {
            let Some(child) = children.first().copied() else {
                return Size::default();
            };
            let wanted = tree.desired(child);
            let (x, y) = viewbox_scale(tree, id, size, wanted);
            arrange(tree, child, Rect::from_size(wanted));
            tree.element_mut(id).layout.scale = Some((x, y));
            return Size::new(wanted.width * x, wanted.height * y);
        }
        Behaviour::Text => text::arrange_block(tree, id, size),
        Behaviour::TextPresenter => return text::arrange_presenter(tree, id, size),
        // Une figure sans trace n'occupe rien.
        Behaviour::Shape if defining_geometry(tree, id).is_none() => return Size::default(),
        Behaviour::Shape => {}
    }
    size
}

/// Enfants superposes : la plus grande taille de chaque axe.
fn measure_overlay(tree: &mut Tree, children: &[ElementId], available: Size) -> Size {
    children
        .iter()
        .fold(Size::default(), |size, child| size.max(measure(tree, *child, available)))
}

/// Couches et enfant d'un decorateur.
fn decorated(tree: &Tree, id: ElementId) -> (Vec<ElementId>, Option<ElementId>) {
    let child = tree.value(id, p::CHILD).as_element();
    let children = &tree.element(id).visual_children;
    (children.iter().copied().filter(|c| Some(*c) != child).collect(), child)
}

/// Marge interieure et bordure d'un element, arrondies seulement s'il a un enfant (`LayoutHelper.MeasureChild`).
fn around(tree: &Tree, id: ElementId, child: Option<ElementId>) -> Thickness {
    let rounding = child.and_then(|_| tree.rounding(id));
    let padding = round_thickness(rounding, tree.thickness(id, p::PADDING));
    if tree.is_a(id, t::BORDER) || tree.is_a(id, t::CONTENT_PRESENTER) {
        padding + round_thickness(rounding, tree.thickness(id, p::BORDER_THICKNESS))
    } else {
        padding
    }
}

/// `ContentPresenter.ArrangeOverrideImpl`.
fn arrange_content(tree: &mut Tree, id: ElementId, children: &[ElementId], size: Size, offset: Point) {
    let Some(child) = children.first().copied() else { return };
    let rounding = tree.rounding(id);
    let horizontal = HorizontalAlignment::from_value(tree.enumeration(id, p::HORIZONTAL_CONTENT_ALIGNMENT));
    let vertical = VerticalAlignment::from_value(tree.enumeration(id, p::VERTICAL_CONTENT_ALIGNMENT));
    let desired = tree.desired(id);
    let mut room = size;
    if horizontal != HorizontalAlignment::Stretch {
        room.width = room.width.min(desired.width);
    }
    if vertical != VerticalAlignment::Stretch {
        room.height = room.height.min(desired.height);
    }
    let (room, available) = (round_up(rounding, room), round_up(rounding, size));
    let x = match horizontal {
        HorizontalAlignment::Center => (available.width - room.width) / 2.0,
        HorizontalAlignment::Right => available.width - room.width,
        HorizontalAlignment::Left | HorizontalAlignment::Stretch => 0.0,
    };
    let y = match vertical {
        VerticalAlignment::Center => (available.height - room.height) / 2.0,
        VerticalAlignment::Bottom => available.height - room.height,
        VerticalAlignment::Top | VerticalAlignment::Stretch => 0.0,
    };
    let origin = Point::new(offset.x + x, offset.y + y);
    let origin = rounding.map_or(origin, |rounding| rounding.point(origin));
    let slot = Rect::new(origin.x, origin.y, room.width, room.height).deflate(around(tree, id, Some(child)));
    arrange(tree, child, slot);
}

/// `ScrollContentPresenter.ArrangeOverride`, sans l'ancrage, qui ne joue que pendant un defilement.
fn arrange_scrolled(tree: &mut Tree, id: ElementId, children: &[ElementId], size: Size) {
    /// Ecart sous lequel le contenu est tenu pour aussi grand que la fenetre.
    const EPSILON: f64 = 0.000_001_53;
    let Some(child) = children.first().copied() else { return };
    let desired = tree.desired(child);
    let length = |property, wanted: f64, room: f64| if tree.bool(id, property) { wanted.max(room) } else { room };
    let room = Size::new(
        length(p::CAN_HORIZONTALLY_SCROLL, desired.width, size.width),
        length(p::CAN_VERTICALLY_SCROLL, desired.height, size.height),
    );
    let offset = match tree.value(id, p::OFFSET) {
        Value::Point(offset) => Point::new(-offset.x, -offset.y),
        _ => Point::default(),
    };
    arrange_content(tree, id, children, room, offset);
    let margin = round_thickness(tree.rounding(child), tree.thickness(child, p::MARGIN));
    let extent = tree.element(child).layout.bounds.size().inflate(margin);
    let snap = |length: f64, room: f64| if (length - room).abs() < EPSILON { room } else { length };
    let extent = Size::new(snap(extent.width, size.width), snap(extent.height, size.height));
    let layout = &mut tree.element_mut(id).layout;
    if (layout.extent, layout.viewport) != (extent, size) {
        (layout.extent, layout.viewport) = (extent, size);
        if layout.observed.replace(false) {
            tree.changed();
        }
    }
}

fn viewbox_scale(tree: &Tree, id: ElementId, available: Size, size: Size) -> (f64, f64) {
    use crate::value::enums::{Stretch, StretchDirection};
    let stretch = Stretch::from_value(tree.enumeration(id, p::VIEWBOX_STRETCH));
    if stretch == Stretch::None || available == Size::INFINITE {
        return (1.0, 1.0);
    }
    let ratio = |room: f64, length: f64| if crate::math::is_zero(length) { 0.0 } else { room / length };
    let (mut x, mut y) = (ratio(available.width, size.width), ratio(available.height, size.height));
    if available.width.is_infinite() {
        x = y;
    } else if available.height.is_infinite() {
        y = x;
    } else if stretch == Stretch::Uniform {
        (x, y) = (x.min(y), x.min(y));
    } else if stretch == Stretch::UniformToFill {
        (x, y) = (x.max(y), x.max(y));
    }
    match StretchDirection::from_value(tree.enumeration(id, p::VIEWBOX_STRETCH_DIRECTION)) {
        StretchDirection::UpOnly => (x.max(1.0), y.max(1.0)),
        StretchDirection::DownOnly => (x.min(1.0), y.min(1.0)),
        StretchDirection::Both => (x, y),
    }
}

/// Transformation qu'un controle applique a son contenu, en plus de `RenderTransform`.
pub(crate) fn content_scale(tree: &Tree, id: ElementId) -> Option<Matrix> {
    let parent = tree.element(id).visual_parent?;
    tree.element(parent).layout.scale.map(|(x, y)| Matrix::scale(x, y))
}
