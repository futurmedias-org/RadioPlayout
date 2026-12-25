//! Les stations de la barre de titre : combien il en tient, et les ranger a la souris.
//!
//! On attrape une station, on la glisse de cote, un trait vertical montre ou elle tombera, on lache. Un clic reste un clic : la souris n'est prise qu'apres un
//! seuil, et la piste la prend alors au bouton, qui ne clique plus. Échap annule.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
};

use radio_client_presentation::shell::{AntennaSwitcherViewModel, ShellViewModel, StationChip};
use radio_ui::{
    input::{Event, EventKind, Key, Modifiers, Phase, PointerButton},
    registry::{properties as p, types as t},
    text::Typeface,
    tree::{ElementId, Source, Tree},
    value::{CornerRadius, Point, Thickness, Value, enums::HorizontalAlignment},
};

use super::list_row_drag::{THRESHOLD, restore_cursor};
use crate::views::{brush, data, descendant, items, mark, model};

/// Au-dela de cette distance verticale de la piste, lacher ne range rien.
const VERTICAL_REACH: f64 = 40.0;

/// Place gardee au milieu pour le rappel de l'antenne, quand il est affiche ; a l'ecran Antenne, elle revient aux stations.
const RESERVE_COMPACT: f64 = 150.0;
const RESERVE: f64 = 210.0;
const MIN_GAP: f64 = 16.0;
/// Colonnes de la barre de titre : le logo, les stations, le rappel de l'antenne ; les autres prennent la taille de ce qu'elles montrent.
const LOGO_COLUMN: i64 = 0;
const LOGO_WIDTH: f64 = 84.0;
const SWITCHER_COLUMN: i64 = 2;
const STRIP_COLUMN: i64 = 4;

/// Le plus grand nombre de stations qui tiennent : les premieres de l'ordre, la station ouverte a la derniere place visible si elle est plus loin, plus « +N »
/// (`more`) quand toutes ne tiennent pas. Au moins une.
pub fn count(widths: &[f64], current: Option<usize>, room: f64, more: f64, spacing: f64) -> usize {
    let width = |count: usize| {
        let mut sum: f64 = widths[..count].iter().sum();
        if let Some(current) = current.filter(|current| *current >= count) {
            sum += widths[current] - widths[count - 1];
        }
        sum + spacing * (count - 1) as f64
    };
    match widths.len() {
        0 => 0,
        total if width(total) <= room => total,
        total => (1..total).rev().find(|count| width(*count) + spacing + more <= room).unwrap_or(1),
    }
}

/// Accorde le nombre de stations visibles a la place que laisse le reste de la barre.
pub(super) struct StripFit {
    view: ElementId,
    grid: ElementId,
    switcher: ElementId,
    chips: ElementId,
    more: ElementId,
    /// Largeur mesuree de chaque station : une estimation un peu juste ferait osciller la barre.
    widths: RefCell<HashMap<String, f64>>,
    /// Ce qu'une station ajoute a son code.
    chrome: Cell<f64>,
}

impl StripFit {
    pub(super) fn new(tree: &Tree, view: ElementId) -> Option<Self> {
        let named = |name| tree.find_name(view, name);
        Some(Self {
            view,
            grid: named("TitleGrid")?,
            switcher: named("StationSwitcher")?,
            chips: named("StationChips")?,
            more: named("StationMore")?,
            widths: RefCell::default(),
            chrome: Cell::new(33.0),
        })
    }

    pub(super) fn fit(&self, tree: &Tree) {
        let Some(shell) = model::<ShellViewModel>(tree, self.view) else {
            return;
        };
        let Some(antenna) = shell.antenna().filter(|antenna| antenna.has_choice()) else {
            return;
        };
        let grid = tree.bounds(self.grid).width;
        if grid <= 0.0 {
            return;
        }
        let around = [p::MARGIN, p::PADDING, p::BORDER_THICKNESS].map(|property| {
            let side = tree.thickness(self.switcher, property);
            side.left + side.right
        });
        let reserve = if !shell.show_on_air_strip() {
            MIN_GAP
        } else if tree.has_class(self.view, "compact") {
            RESERVE_COMPACT
        } else {
            RESERVE
        };
        let mut others = HashMap::from([(LOGO_COLUMN, LOGO_WIDTH)]);
        for child in tree
            .element(self.grid)
            .visual_children
            .iter()
            .filter(|child| tree.is_visible(**child))
        {
            let column = tree.value(*child, p::GRID_COLUMN).as_int().unwrap_or_default();
            if ![LOGO_COLUMN, SWITCHER_COLUMN, STRIP_COLUMN].contains(&column) {
                let margin = tree.thickness(*child, p::MARGIN);
                let width = tree.bounds(*child).width + margin.left + margin.right;
                let known = others.entry(column).or_default();
                *known = width.max(*known);
            }
        }
        let room = grid - others.values().sum::<f64>() - around.iter().sum::<f64>() - reserve;

        for (index, item) in items(tree, self.chips).iter().enumerate() {
            let Some((chip, container)) = data::<StationChip>(item).zip(tree.container_at(self.chips, index)) else {
                continue;
            };
            let width = tree.bounds(container).width;
            if tree.is_visible(container) && width > 0.0 {
                let code = chip.code().to_uppercase();
                self.chrome.set(width - self.text_width(tree, &code));
                self.widths.borrow_mut().insert(code, width);
            }
        }
        let known = self.widths.borrow();
        let all = antenna.all();
        let width_of = |chip: &Rc<StationChip>| {
            let code = chip.code().to_uppercase();
            known
                .get(&code)
                .copied()
                .unwrap_or_else(|| self.chrome.get() + self.text_width(tree, &code))
        };
        let widths: Vec<f64> = all.iter().map(width_of).collect();
        let more = Some(tree.bounds(self.more).width).filter(|width| tree.is_visible(self.more) && *width > 0.0);
        let current = all.iter().position(|chip| chip.is_current);
        let fit = count(&widths, current, room, more.unwrap_or(46.0), 2.0) as i32;
        antenna.visible_limit.set(fit);
    }

    /// Largeur du code d'une station au gabarit de la barre, bornee comme son texte.
    fn text_width(&self, tree: &Tree, code: &str) -> f64 {
        let family = tree.find_resource(self.view, "Font.UI");
        let size = tree.find_resource(self.view, "FontSize.Small").and_then(|size| size.as_double());
        let typeface = Typeface {
            family: family.as_ref().and_then(Value::as_text).unwrap_or_default().into(),
            weight: 600,
            italic: false,
        };
        let face = tree.ui().fonts().face(&typeface);
        let width = face.map_or(0.0, |face| face.shape(code, size.unwrap_or(12.0), 0.0).width);
        (width + code.chars().count() as f64 * 0.3).min(104.0)
    }
}

#[derive(Default)]
struct State {
    item: Option<Rc<StationChip>>,
    source: Option<ElementId>,
    press: Point,
    is_dragging: bool,
    mark: Option<Mark>,
    cursor: Option<Value>,
}

#[derive(Clone, Copy)]
struct Mark {
    container: ElementId,
    after: bool,
    line: ElementId,
}

struct Target {
    container: ElementId,
    item: Rc<StationChip>,
    after: bool,
}

/// Glisser une station de la barre de titre pour la ranger.
pub struct StationStripDrag {
    view: ElementId,
    strip: ElementId,
    state: RefCell<State>,
}

impl StationStripDrag {
    pub(super) fn attach(tree: &mut Tree, view: ElementId, strip: ElementId) -> Rc<Self> {
        let drag = Rc::new(Self {
            view,
            strip,
            state: RefCell::default(),
        });
        type Step = fn(&StationStripDrag, &mut Tree, &mut Event);
        let steps: [(EventKind, bool, Step); 4] = [
            (EventKind::PointerPressed, true, Self::pressed),
            (EventKind::PointerMoved, true, Self::moved),
            (EventKind::PointerReleased, true, Self::released),
            (EventKind::KeyDown, false, Self::key_down),
        ];
        for (kind, even_handled, step) in steps {
            let drag = drag.clone();
            tree.add_handler(strip, kind, Phase::Tunnel, even_handled, move |tree, _, event| {
                step(&drag, tree, event)
            });
        }
        let lost = drag.clone();
        tree.on(strip, EventKind::PointerCaptureLost, move |tree, _, _| {
            if lost.state.borrow().is_dragging {
                lost.reset(tree);
            }
        });
        drag
    }

    fn antenna(&self, tree: &Tree) -> Option<Rc<AntennaSwitcherViewModel>> {
        model::<ShellViewModel>(tree, self.view)?.antenna()
    }

    fn containers(&self, tree: &Tree) -> Vec<ElementId> {
        let count = items(tree, self.strip).len();
        (0..count)
            .filter_map(|index| tree.container_at(self.strip, index))
            .filter(|container| tree.is_visible(*container))
            .collect()
    }

    fn pressed(&self, tree: &mut Tree, event: &mut Event) {
        self.reset(tree);
        if !event.is_down(PointerButton::Left) || event.modifiers != Modifiers::NONE {
            return;
        }
        let container = self
            .containers(tree)
            .into_iter()
            .find(|container| tree.contains(*container, event.source));
        let Some((container, item)) = container.and_then(|container| Some((container, model(tree, container)?))) else {
            return;
        };
        let mut state = self.state.borrow_mut();
        state.item = Some(item);
        state.source = Some(container);
        state.press = event.position;
    }

    fn moved(&self, tree: &mut Tree, event: &mut Event) {
        let (press, is_dragging) = {
            let state = self.state.borrow();
            if state.item.is_none() {
                return;
            }
            (state.press, state.is_dragging)
        };
        if !event.is_down(PointerButton::Left) {
            self.reset(tree);
            return;
        }
        if !is_dragging {
            if (event.position.x - press.x).abs() < THRESHOLD && (event.position.y - press.y).abs() < THRESHOLD {
                return;
            }
            let cursor = tree.value(self.strip, p::CURSOR);
            {
                let mut state = self.state.borrow_mut();
                state.is_dragging = true;
                state.cursor = Some(cursor);
            }
            // La piste prend la souris : le bouton presse perd son appui.
            tree.capture(Some(self.strip));
            tree.set_value(self.strip, p::CURSOR, Source::Value(Value::text("DragMove")));
            self.set_dragging(tree, true);
        }
        event.handled = true;
        let target = self.target_at(tree, event.position);
        self.show_mark(tree, target);
    }

    fn released(&self, tree: &mut Tree, event: &mut Event) {
        let (item, is_dragging) = {
            let state = self.state.borrow();
            let Some(item) = state.item.clone() else { return };
            (item, state.is_dragging)
        };
        let target = if is_dragging { self.target_at(tree, event.position) } else { None };
        self.reset(tree);
        if is_dragging {
            event.handled = true;
            tree.capture(None);
        }
        if let Some((target, antenna)) = target.zip(self.antenna(tree)) {
            antenna.move_beside(&item, &target.item, target.after);
        }
    }

    fn key_down(&self, tree: &mut Tree, event: &mut Event) {
        if self.state.borrow().is_dragging && event.key == Key::Escape {
            event.handled = true;
            self.reset(tree);
        }
    }

    /// Station visee : sa moitie gauche = avant, sa moitie droite = apres ; au-dela des bords, la premiere ou la derniere. `None` si le depot est refuse.
    fn target_at(&self, tree: &Tree, at: Point) -> Option<Target> {
        let item = self.state.borrow().item.clone()?;
        let strip = tree.window_bounds(self.strip);
        if at.y < strip.y - VERTICAL_REACH || at.y > strip.y + strip.height + VERTICAL_REACH {
            return None;
        }
        let mut spans: Vec<_> = (self.containers(tree).into_iter())
            .map(|container| (container, tree.window_bounds(container)))
            .collect();
        spans.sort_by(|a, b| a.1.x.total_cmp(&b.1.x));
        let (container, bounds) = *spans.iter().rev().find(|(_, bounds)| at.x >= bounds.x).or(spans.first())?;
        let after = at.x > bounds.x + bounds.width / 2.0;
        let target = model::<StationChip>(tree, container)?;
        (target != item && self.antenna(tree)?.would_move(&item, &target, after)).then_some(Target {
            container,
            item: target,
            after,
        })
    }

    fn set_dragging(&self, tree: &mut Tree, is_dragging: bool) {
        let source = self.state.borrow().source.filter(|source| tree.get(*source).is_some());
        if let Some(button) = source.and_then(|source| descendant(tree, source, t::BUTTON)) {
            tree.set_class(button, "dragging", is_dragging);
        }
    }

    fn show_mark(&self, tree: &mut Tree, target: Option<Target>) {
        let shown = self.state.borrow().mark;
        if let (Some(mark), Some(target)) = (&shown, &target)
            && mark.container == target.container
            && mark.after == target.after
        {
            return;
        }
        self.clear_mark(tree);
        let Some(Target { container, after, .. }) = target else { return };
        // Le trait se pose dans l'intervalle entre deux stations, sans les decaler.
        let (side, margin) = if after {
            (HorizontalAlignment::Right, Thickness::new(0.0, -2.0, -2.0, -2.0))
        } else {
            (HorizontalAlignment::Left, Thickness::new(-2.0, -2.0, 0.0, -2.0))
        };
        let line = [
            (p::WIDTH, Value::Double(2.0)),
            (p::CORNER_RADIUS, Value::CornerRadius(CornerRadius::new(1.0, 1.0, 1.0, 1.0))),
            (p::BACKGROUND, brush(tree, self.strip, "Brush.Cue", 0xFF1E_90FF)),
            (p::HORIZONTAL_ALIGNMENT, Value::Enum(side as i32)),
            (p::MARGIN, Value::Thickness(margin)),
        ];
        let line = mark(tree, line);
        if !tree.adorn(container, line) {
            tree.remove(line);
            return;
        }
        tree.set_class(container, if after { "dropafter" } else { "dropbefore" }, true);
        self.state.borrow_mut().mark = Some(Mark { container, after, line });
    }

    fn clear_mark(&self, tree: &mut Tree) {
        let mark = self.state.borrow_mut().mark.take();
        let Some(mark) = mark else { return };
        tree.remove(mark.line);
        if tree.get(mark.container).is_some() {
            tree.set_class(mark.container, "dropbefore", false);
            tree.set_class(mark.container, "dropafter", false);
        }
    }

    /// La station visee et le cote ou se pose le trait.
    pub fn shown_mark(&self, tree: &Tree) -> Option<(Rc<StationChip>, bool)> {
        let mark = self.state.borrow().mark?;
        Some((model(tree, mark.container)?, mark.after))
    }

    fn reset(&self, tree: &mut Tree) {
        self.clear_mark(tree);
        self.set_dragging(tree, false);
        let state = self.state.take();
        if state.is_dragging {
            restore_cursor(tree, self.strip, state.cursor);
        }
    }
}
