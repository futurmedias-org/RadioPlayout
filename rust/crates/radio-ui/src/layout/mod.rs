//! Mise en page : portage de `Layoutable`, `LayoutHelper` et des controles qui placent leurs enfants.
//!
//! Comme dans Avalonia, seul ce qui change est refait. La mesure et le placement de chaque element suivent ce qu'ils lisent (`reactive`) : aucune
//! propriete n'a a dire si elle touche la mise en page. Une mesure qui donne une autre taille remonte au parent ; sinon elle s'arrete la.

mod grid;
mod panels;
mod shape;
mod text;
mod virtual_stack;

use std::collections::VecDeque;

pub(crate) use shape::{defining_geometry, geometry_transform};
pub(crate) use text::{plain_text, text_layout, text_top};

use crate::{
    controls, data_grid, instruments,
    math::Rounding,
    reactive::Role,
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

/// Niveaux de parents qu'une taille changee peut remonter en une passe.
const MAX_DEPTH: u32 = 200;

/// Ce que la mise en page garde d'un element.
#[derive(Debug, Default)]
pub(crate) struct LayoutState {
    /// Taille offerte a la derniere mesure, et rectangle du dernier placement.
    available: Option<Size>,
    slot: Option<Rect>,
    /// Vrai pendant la mesure : ce que demande alors un enfant n'est pas une surprise.
    pub is_measuring: bool,
    /// Taille demandee, marge comprise.
    pub desired: Size,
    /// Place dans le parent visuel.
    pub bounds: Rect,
    grid: Option<Box<grid::Grid>>,
    /// Colonnes et lignes de meme taille d'une grille a l'autre, pour l'element qui delimite leur groupe (`Grid.IsSharedSizeScope`).
    shared_sizes: Vec<grid::SharedSize>,
    pub text: Option<LaidText>,
    /// Contenu et fenetre d'un `ScrollContentPresenter`.
    extent: Size,
    viewport: Size,
    virtual_stack: Option<virtual_stack::VirtualStack>,
    /// Echelle d'un `Viewbox`, posee sur son contenu.
    pub scale: Option<(f64, f64)>,
}

impl LayoutState {
    /// Rectangle que le parent a donne au dernier placement.
    pub fn slot(&self) -> Option<Rect> {
        self.slot
    }
}

impl Tree {
    /// Place l'arbre dans une fenetre, en ne refaisant que ce qui a change depuis la derniere fois.
    pub fn layout(&mut self, size: Size) {
        let Some(root) = self.root() else { return };
        self.size = Some(size);
        let mut queue = Queue {
            postponed: std::mem::take(&mut self.hidden_layout),
            ..Queue::default()
        };
        for _ in 0..MAX_PASSES {
            for _ in 0..MAX_PASSES {
                queue.collect(self);
                measure(self, root, size);
                self.measure_popups();
                queue.measure(self);
                // Sans reprendre ceux qui attendent : un element cache a mesurer et a placer ferait croire a chaque tour qu'il reste a faire.
                queue.sort(self.take_layout_queue());
                arrange(self, root, Rect::from_size(size));
                self.arrange_popups();
                queue.arrange(self);
                // Les lignes d'une grille sont creees pendant sa mesure ; une vue apprend sa taille une fois son contenu place, avant que les
                // listes n'apprennent ce qu'on voit d'elles.
                let resized = self.update_data_grids() || views::update_sizes(self);
                self.run_layout_code();
                if !queue.collect(self) && !resized {
                    break;
                }
            }
            if !virtual_stack::update_viewports(self) {
                break;
            }
        }
        // Rien ne se perd, meme au bout du dernier tour : un calcul oublie ici ne serait plus jamais refait.
        let left = queue.to_measure.into_iter().map(|id| (id, Role::Measure));
        let left = left.chain(queue.to_arrange.into_iter().map(|id| (id, Role::Arrange)));
        self.hidden_layout = left.chain(queue.postponed).collect();
    }

    /// `PopupRoot` : une fenetre surgie prend la taille de son contenu, dans les limites de l'ecran.
    fn measure_popups(&mut self) {
        let room = self.screen().work_area.size();
        for root in self.popup_windows() {
            measure(self, root, room);
        }
    }

    fn arrange_popups(&mut self) {
        for root in self.popup_windows() {
            let desired = self.desired(root);
            let size = self.place_popup(root, desired);
            arrange(self, root, Rect::from_size(size));
        }
    }

    /// Place d'un element dans son parent visuel.
    pub fn bounds(&self, id: ElementId) -> Rect {
        let element = self.element(id);
        element.signals.bounds.track();
        element.layout.bounds
    }

    /// Tailles du contenu et de la fenetre d'un `ScrollViewer`.
    pub fn scroll_sizes(&self, viewer: ElementId) -> (Size, Size) {
        let presenter = self.template_part(viewer, "PART_ContentPresenter");
        presenter.map_or_else(Default::default, |presenter| {
            let element = self.element(presenter);
            element.signals.scroll.track();
            (element.layout.extent, element.layout.viewport)
        })
    }

    /// Vrai si l'element occupe une place dans son parent.
    pub fn is_visible(&self, id: ElementId) -> bool {
        self.bool(id, p::IS_VISIBLE)
    }

    /// Arrondi a appliquer aux enfants et a la taille d'un element.
    pub(crate) fn rounding(&self, id: ElementId) -> Option<Rounding> {
        self.bool(id, p::USE_LAYOUT_ROUNDING).then_some(Rounding(self.scale()))
    }

    fn set_bounds(&mut self, id: ElementId, bounds: Rect) {
        let layout = &mut self.element_mut(id).layout;
        if layout.bounds != bounds {
            layout.bounds = bounds;
            self.element(id).signals.bounds.notify();
            self.invalidate(id, Role::Compose);
            self.invalidate(id, Role::Paint);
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

/// Elements dont la mesure ou le placement est a refaire.
#[derive(Debug, Default)]
struct Queue {
    to_measure: VecDeque<ElementId>,
    to_arrange: VecDeque<ElementId>,
    /// Ceux qu'un parent cache fait attendre.
    postponed: Vec<(ElementId, Role)>,
}

impl Queue {
    /// Range les calculs marques depuis la derniere fois. Rend vrai s'il reste a faire.
    fn collect(&mut self, tree: &mut Tree) -> bool {
        self.sort(tree.take_layout_queue());
        if self.to_measure.is_empty() && self.to_arrange.is_empty() {
            return false;
        }
        // Un element cache a pu etre montre entre-temps, et une mesure en attente a ete faite.
        let postponed = std::mem::take(&mut self.postponed);
        self.sort(postponed);
        true
    }

    fn sort(&mut self, marked: Vec<(ElementId, Role)>) {
        for (id, role) in marked {
            if role == Role::Measure {
                self.to_measure.push_back(id);
            } else {
                self.to_arrange.push_back(id);
            }
        }
    }

    /// `LayoutManager.ExecuteMeasurePass`.
    fn measure(&mut self, tree: &mut Tree) {
        for _ in 0..MAX_DEPTH {
            while let Some(target) = self.to_measure.pop_front() {
                self.measure_from_root(tree, target);
            }
            // Une taille qui change remonte au parent, qui se mesure a son tour.
            self.sort(tree.take_layout_queue());
            if self.to_measure.is_empty() {
                break;
            }
        }
    }

    fn measure_from_root(&mut self, tree: &mut Tree, target: ElementId) {
        for id in path_from_root(tree, target) {
            if tree.get(id).is_none() {
                break;
            }
            if !tree.is_fresh(id, Role::Measure)
                && let Some(available) = tree.element(id).layout.available
            {
                measure(tree, id, available);
            }
            if !tree.is_visible(id) {
                break;
            }
        }
        if tree.get(target).is_some() && !tree.is_fresh(target, Role::Measure) {
            self.postponed.push((target, Role::Measure));
        }
    }

    /// `LayoutManager.ExecuteArrangePass`.
    fn arrange(&mut self, tree: &mut Tree) {
        while let Some(target) = self.to_arrange.pop_front() {
            for id in path_from_root(tree, target) {
                // Une mesure est a refaire d'abord : ce placement reprendra au tour suivant.
                if !tree.is_visible(id) || !tree.is_fresh(id, Role::Measure) {
                    break;
                }
                if !tree.is_fresh(id, Role::Arrange)
                    && let Some(slot) = tree.element(id).layout.slot
                {
                    arrange(tree, id, slot);
                }
            }
            if tree.get(target).is_some() && !tree.is_fresh(target, Role::Arrange) {
                self.postponed.push((target, Role::Arrange));
            }
        }
    }
}

/// Un element et ses parents, en partant de la racine. Vide s'il n'est plus rattache a la fenetre.
fn path_from_root(tree: &Tree, id: ElementId) -> Vec<ElementId> {
    if tree.get(id).is_none() {
        return Vec::new();
    }
    let mut path: Vec<ElementId> = std::iter::once(id).chain(tree.visual_ancestors(id)).collect();
    if !path.last().is_some_and(|root| tree.is_window(*root)) {
        return Vec::new();
    }
    path.reverse();
    path
}

/// Mesure un element, et rend la taille qu'il demande, marge comprise (`Layoutable.Measure`).
pub(crate) fn measure(tree: &mut Tree, id: ElementId, available: Size) -> Size {
    if tree.element(id).layout.available == Some(available) && tree.is_fresh(id, Role::Measure) {
        return tree.element(id).layout.desired;
    }
    let old = tree.element(id).layout.desired;
    tree.element_mut(id).layout.is_measuring = true;
    let desired = tree.run(id, Role::Measure, |tree| measure_core(tree, id, available));
    let layout = &mut tree.element_mut(id).layout;
    layout.is_measuring = false;
    layout.available = Some(available);
    layout.desired = desired;
    tree.invalidate(id, Role::Arrange);
    if desired != old
        && let Some(parent) = tree.element(id).visual_parent
        && !tree.element(parent).layout.is_measuring
    {
        tree.invalidate(parent, Role::Measure);
    }
    desired
}

fn measure_core(tree: &mut Tree, id: ElementId, available: Size) -> Size {
    // Le contenu d'un `Popup` a sa propre fenetre : il ne demande aucune place ici, quelle que soit sa taille minimale.
    if !tree.is_visible(id) || tree.is_a(id, t::POPUP) {
        return Size::default();
    }
    views::ready(tree, id);
    controls::apply_template(tree, id);
    let rounding = tree.rounding(id);
    let margin = round_thickness(rounding, tree.thickness(id, p::MARGIN));
    let (min, max) = limits(tree, id);
    let measured = measure_override(tree, id, available.deflate(margin).constrain(max).max(min));
    let size = round_up(rounding, measured.constrain(max).max(min)).constrain(available);
    let size = size.inflate(margin);
    Size::new(size.width.max(0.0), size.height.max(0.0))
}

/// Place un element dans un rectangle de son parent (`Layoutable.Arrange`).
pub(crate) fn arrange(tree: &mut Tree, id: ElementId, slot: Rect) {
    // Les boutons d'une glissiere sont places sans avoir ete mesures.
    if !tree.is_fresh(id, Role::Measure) {
        let available = tree.element(id).layout.available.unwrap_or(slot.size());
        measure(tree, id, available);
    }
    if tree.element(id).layout.slot == Some(slot) && tree.is_fresh(id, Role::Arrange) {
        return;
    }
    tree.run(id, Role::Arrange, |tree| arrange_core(tree, id, slot));
    tree.element_mut(id).layout.slot = Some(slot);
}

fn arrange_core(tree: &mut Tree, id: ElementId, slot: Rect) {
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
    // Sur un ecran plus petit que sa taille minimale, une fenetre deborde a droite et en bas ; un autre element serait centre.
    let (horizontal, vertical) = if tree.is_window(id) {
        (HorizontalAlignment::Left, VerticalAlignment::Top)
    } else {
        (horizontal, vertical)
    };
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
    Adorners,
    Track,
    Decorator,
    Presenter,
    ScrollPresenter,
    Viewbox,
    Text,
    TextPresenter,
    Shape,
    GridHeaders,
    GridRows,
    GridRow,
    GridCells,
    DataGrid,
    /// Editeur fait d'ondes et d'une couche du dessus.
    Layered,
}

fn behaviour(tree: &Tree, id: ElementId) -> Behaviour {
    if instruments::is_layered(tree, id) {
        return Behaviour::Layered;
    }
    [
        (t::GRID, Behaviour::Grid),
        (t::STACK_PANEL, Behaviour::Stack),
        (t::VIRTUALIZING_STACK_PANEL, Behaviour::VirtualStack),
        (t::DOCK_PANEL, Behaviour::Dock),
        (t::WRAP_PANEL, Behaviour::Wrap),
        (t::UNIFORM_GRID, Behaviour::Uniform),
        (t::ADORNER_LAYER, Behaviour::Adorners),
        (t::CANVAS, Behaviour::Canvas),
        (t::TRACK, Behaviour::Track),
        (t::VIEWBOX, Behaviour::Viewbox),
        (t::DECORATOR, Behaviour::Decorator),
        (t::SCROLL_CONTENT_PRESENTER, Behaviour::ScrollPresenter),
        (t::CONTENT_PRESENTER, Behaviour::Presenter),
        (t::TEXT_BLOCK, Behaviour::Text),
        (t::TEXT_PRESENTER, Behaviour::TextPresenter),
        (t::SHAPE, Behaviour::Shape),
        (t::DATA_GRID, Behaviour::DataGrid),
        (t::DATA_GRID_COLUMN_HEADERS_PRESENTER, Behaviour::GridHeaders),
        (t::DATA_GRID_ROWS_PRESENTER, Behaviour::GridRows),
        (t::DATA_GRID_ROW, Behaviour::GridRow),
        (t::DATA_GRID_CELLS_PRESENTER, Behaviour::GridCells),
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
        Behaviour::Adorners => {
            for child in children {
                let room = adorned_size(tree, child).unwrap_or(available);
                measure(tree, child, room);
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
        Behaviour::GridHeaders => data_grid::measure_headers(tree, id, available),
        Behaviour::GridRows => data_grid::measure_rows(tree, id, available),
        Behaviour::GridCells => data_grid::measure_cells(tree, id),
        Behaviour::DataGrid => {
            data_grid::invalidate_parts(tree, id);
            measure_overlay(tree, &children, available)
        }
        Behaviour::Layered => {
            measure_overlay(tree, &children, available);
            instruments::desired(tree, id, available)
        }
        Behaviour::GridRow => {
            data_grid::invalidate_cells(tree, id);
            let desired = measure_overlay(tree, &children, available);
            data_grid::measure_row(tree, id, desired)
        }
    }
}

fn arrange_override(tree: &mut Tree, id: ElementId, size: Size) -> Size {
    let children = tree.element(id).visual_children.clone();
    let slot = Rect::from_size(size);
    match behaviour(tree, id) {
        Behaviour::Overlay | Behaviour::DataGrid => children.into_iter().for_each(|child| arrange(tree, child, slot)),
        Behaviour::Grid => grid::arrange(tree, id, size),
        Behaviour::Stack => panels::arrange_stack(tree, id, &children, size),
        Behaviour::VirtualStack => return virtual_stack::arrange_virtual(tree, id, size),
        Behaviour::Dock => panels::arrange_dock(tree, id, &children, size),
        Behaviour::Wrap => panels::arrange_wrap(tree, id, &children, size),
        Behaviour::Uniform => panels::arrange_uniform(tree, id, &children, size),
        Behaviour::Canvas => panels::arrange_canvas(tree, &children, size),
        Behaviour::Adorners => {
            for child in children {
                let slot = adorned_size(tree, child).map_or(slot, Rect::from_size);
                arrange(tree, child, slot);
            }
        }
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
            if tree.element_mut(id).layout.scale.replace((x, y)) != Some((x, y)) {
                tree.invalidate(child, Role::Compose);
            }
            return Size::new(wanted.width * x, wanted.height * y);
        }
        Behaviour::Text => text::arrange_block(tree, id, size),
        Behaviour::TextPresenter => return text::arrange_presenter(tree, id, size),
        // Une figure sans trace n'occupe rien.
        Behaviour::Shape if defining_geometry(tree, id).is_none() => return Size::default(),
        Behaviour::Shape => {}
        Behaviour::GridHeaders => data_grid::arrange_headers(tree, id, size),
        Behaviour::GridRows => return data_grid::arrange_rows(tree, id, size),
        Behaviour::GridCells => data_grid::arrange_cells(tree, id, size),
        Behaviour::Layered => {
            let lanes = instruments::lanes(tree, id, size);
            for (child, lane) in children.into_iter().zip(lanes.into_iter().chain([slot])) {
                arrange(tree, child, lane);
            }
        }
        Behaviour::GridRow => {
            children.into_iter().for_each(|child| arrange(tree, child, slot));
            data_grid::arrange_row(tree, id);
        }
    }
    size
}

/// Enfants superposes : la plus grande taille de chaque axe.
fn measure_overlay(tree: &mut Tree, children: &[ElementId], available: Size) -> Size {
    children
        .iter()
        .fold(Size::default(), |size, child| size.max(measure(tree, *child, available)))
}

/// Taille de l'element qu'un cadre entoure (`AdornerLayer`).
pub(crate) fn adorned_size(tree: &Tree, id: ElementId) -> Option<Size> {
    let adorned = tree.value(id, p::ADORNED_ELEMENT).as_element()?;
    tree.get(adorned).map(|_| tree.bounds(adorned).size())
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
        tree.element(id).signals.scroll.notify();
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
