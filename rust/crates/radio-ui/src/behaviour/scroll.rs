//! Defilement : portage de `ScrollViewer`, `ScrollContentPresenter` et `ScrollBar`.

use crate::{
    input::{Event, EventKind, Key, Modifiers},
    registry::{properties as p, types as t},
    tree::{ElementId, Tree},
    value::{Point, Rect, Size, Value},
};

/// Longueur que defile un cran de molette.
const WHEEL_STEP: f64 = 50.0;

/// Longueur que defile une fleche d'une barre.
const SMALL_STEP: f64 = 16.0;

impl Tree {
    /// Decalage du contenu d'un `ScrollViewer`.
    pub fn scroll_offset(&self, viewer: ElementId) -> Point {
        match self.value(viewer, p::OFFSET) {
            Value::Point(offset) => offset,
            _ => Point::default(),
        }
    }

    /// Fait defiler un `ScrollViewer`, dans les limites de son contenu.
    pub fn set_scroll_offset(&mut self, viewer: ElementId, offset: Point) {
        let offset = self.coerced_offset(viewer, offset);
        self.set_current(viewer, p::OFFSET, Value::Point(offset));
        if offset != Point::default() && !self.behaviours.ranges.scrolled.contains(&viewer) {
            self.behaviours.ranges.scrolled.push(viewer);
        }
    }

    /// `ScrollViewer.LineUp` et `LineDown`.
    pub(super) fn scroll_line(&mut self, viewer: ElementId, up: bool) {
        let offset = self.scroll_offset(viewer);
        let step = if up { -SMALL_STEP } else { SMALL_STEP };
        self.set_scroll_offset(viewer, Point::new(offset.x, offset.y + step));
    }

    fn coerced_offset(&self, viewer: ElementId, offset: Point) -> Point {
        let (extent, viewport) = self.scroll_sizes(viewer);
        Point::new(
            offset.x.min(extent.width - viewport.width).max(0.0),
            offset.y.min(extent.height - viewport.height).max(0.0),
        )
    }

    /// Demande que tout ou partie d'un element soit visible (`BringIntoView`).
    pub fn bring_into_view(&mut self, id: ElementId, area: Option<Rect>) {
        self.settle();
        if self.get(id).is_none() || !self.is_effectively_visible(id) {
            return;
        }
        let mut event = Event::new(EventKind::RequestBringIntoView, id);
        event.area = Some(area.unwrap_or_else(|| Rect::from_size(self.bounds(id).size())));
        self.raise(&mut event);
    }

    pub(super) fn scroll_presenter_event(&mut self, id: ElementId, event: &mut Event) {
        let Some(viewer) = self
            .element(id)
            .templated_parent
            .filter(|viewer| self.is_a(*viewer, t::SCROLL_VIEWER))
        else {
            return;
        };
        match event.kind {
            EventKind::PointerWheelChanged => event.handled = self.wheel(viewer, event),
            EventKind::RequestBringIntoView => {
                if let Some(area) = event.area {
                    event.handled = self.reveal(viewer, id, event.source, area);
                }
            }
            _ => {}
        }
    }

    fn wheel(&mut self, viewer: ElementId, event: &Event) -> bool {
        let (extent, viewport) = self.scroll_sizes(viewer);
        let old = self.scroll_offset(viewer);
        let mut delta = event.delta;
        if event.modifiers == Modifiers::SHIFT && crate::math::is_zero(delta.x) {
            delta = Point::new(delta.y, delta.x);
        }
        let mut offset = old;
        if extent.height > viewport.height {
            offset.y = (old.y - delta.y * WHEEL_STEP).max(0.0).min(extent.height - viewport.height);
        }
        if extent.width > viewport.width {
            offset.x = (old.x - delta.x * WHEEL_STEP).max(0.0).min(extent.width - viewport.width);
        }
        if offset == old {
            return false;
        }
        self.set_scroll_offset(viewer, offset);
        true
    }

    /// `ScrollContentPresenter.BringDescendantIntoView`. Rend vrai si le contenu a defile.
    fn reveal(&mut self, viewer: ElementId, presenter: ElementId, target: ElementId, area: Rect) -> bool {
        if target == presenter || !self.contains(presenter, target) {
            return false;
        }
        let Some(from_window) = self.to_window(presenter).inverted() else {
            return false;
        };
        let offset = self.scroll_offset(viewer);
        let place = self.to_window(target).then(from_window).bounds(area).translate(offset.x, offset.y);
        let (_, viewport) = self.scroll_sizes(viewer);
        let new = Point::new(
            smallest_scroll((offset.x, offset.x + viewport.width), (place.x, place.right())),
            smallest_scroll((offset.y, offset.y + viewport.height), (place.y, place.bottom())),
        );
        if (new.x - offset.x).abs() < 1e-3 && (new.y - offset.y).abs() < 1e-3 {
            return false;
        }
        self.set_scroll_offset(viewer, new);
        self.scroll_offset(viewer) != offset
    }

    pub(super) fn scroll_viewer_event(&mut self, id: ElementId, event: &mut Event) {
        match event.kind {
            EventKind::GotFocus if event.source != id && self.bool(id, p::BRING_INTO_VIEW_ON_FOCUS_CHANGE) => {
                self.bring_into_view(event.source, None);
            }
            EventKind::KeyDown if matches!(event.key, Key::PageUp | Key::PageDown) => {
                let (_, viewport) = self.scroll_sizes(id);
                let offset = self.scroll_offset(id);
                let step = if event.key == Key::PageUp {
                    -viewport.height
                } else {
                    viewport.height
                };
                self.set_scroll_offset(id, Point::new(offset.x, offset.y + step));
                event.handled = true;
            }
            _ => {}
        }
    }

    /// Un contenu devenu plus court ramene le decalage dans ses limites. Rend vrai si l'un d'eux a change.
    pub(super) fn follow_scrolling(&mut self) -> bool {
        let mut scrolled = std::mem::take(&mut self.behaviours.ranges.scrolled);
        scrolled.retain(|viewer| self.get(*viewer).is_some() && self.scroll_offset(*viewer) != Point::default());
        let mut changed = false;
        for viewer in &scrolled {
            let offset = self.scroll_offset(*viewer);
            let (_, viewport) = self.scroll_sizes(*viewer);
            let limited = self.coerced_offset(*viewer, offset);
            if viewport != Size::default() && limited != offset {
                self.set_current(*viewer, p::OFFSET, Value::Point(limited));
                changed = true;
            }
        }
        self.behaviours.ranges.scrolled = scrolled;
        changed
    }

    fn scroll_owner(&self, bar: ElementId) -> Option<ElementId> {
        self.element(bar)
            .templated_parent
            .filter(|viewer| self.is_a(*viewer, t::SCROLL_VIEWER))
    }

    /// Change la valeur d'une glissiere : une barre de defilement fait defiler son contenu.
    pub(super) fn set_range(&mut self, id: ElementId, value: f64) {
        let value = value.min(self.double(id, p::MAXIMUM)).max(self.double(id, p::MINIMUM));
        if let Some(grid) = self.grid_of_bar(id) {
            self.scroll_grid_bar(grid, id, value);
            return;
        }
        match self.scroll_owner(id).filter(|_| self.is_a(id, t::SCROLL_BAR)) {
            Some(viewer) => {
                let mut offset = self.scroll_offset(viewer);
                if self.enumeration(id, p::RANGE_ORIENTATION) == 0 {
                    offset.x = value;
                } else {
                    offset.y = value;
                }
                self.set_scroll_offset(viewer, offset);
            }
            None => self.set_current(id, p::RANGE_VALUE, Value::Double(value)),
        }
    }

    pub(super) fn scroll_bar_event(&mut self, id: ElementId, event: &mut Event) {
        if let Some(grid) = self.grid_of_bar(id)
            && event.kind == EventKind::Click
        {
            self.grid_bar_event(grid, id, event);
            return;
        }
        let (small, large) = match self.scroll_owner(id) {
            // Une page est la fenetre du `ScrollViewer`.
            Some(_) => (SMALL_STEP, self.double(id, p::VIEWPORT_SIZE)),
            None => (self.double(id, p::SMALL_CHANGE), self.double(id, p::LARGE_CHANGE)),
        };
        let step = match event.kind {
            EventKind::KeyDown if event.key == Key::PageUp => -large,
            EventKind::KeyDown if event.key == Key::PageDown => large,
            EventKind::Click => match self.get(event.source).and_then(|button| button.name.as_deref()) {
                Some("PART_LineUpButton") => -small,
                Some("PART_LineDownButton") => small,
                Some("PART_PageUpButton") => -large,
                Some("PART_PageDownButton") => large,
                _ => return,
            },
            EventKind::PointerWheelChanged => {
                if let Some(viewer) = self.scroll_owner(id) {
                    self.wheel(viewer, event);
                    event.handled = true;
                }
                return;
            }
            EventKind::PointerEntered | EventKind::PointerExited => {
                self.expand_scroll_bar(id, event.kind == EventKind::PointerEntered);
                return;
            }
            _ => return,
        };
        self.set_range(id, self.double(id, p::RANGE_VALUE) + step);
        event.handled = true;
    }

    /// Une barre qui se cache s'elargit sous la souris, apres un temps.
    fn expand_scroll_bar(&mut self, id: ElementId, is_over: bool) {
        if !self.bool(id, p::SCROLL_BAR_ALLOW_AUTO_HIDE) || !is_over && self.behaviours.ranges.is_dragging() {
            return;
        }
        let delay = if is_over {
            p::SCROLL_BAR_SHOW_DELAY
        } else {
            p::SCROLL_BAR_HIDE_DELAY
        };
        let delay = match self.value(id, delay) {
            Value::Time(delay) => std::time::Duration::from_secs_f64(delay.max(0.0)),
            _ => std::time::Duration::ZERO,
        };
        if let Some(timer) = self.behaviours.ranges.expanding.remove(&id) {
            self.cancel(timer);
        }
        let timer = self.after(delay, move |tree| {
            tree.behaviours.ranges.expanding.remove(&id);
            if tree.get(id).is_some() {
                tree.set_current(id, p::SCROLL_BAR_IS_EXPANDED, Value::Bool(is_over));
                if let Some(viewer) = tree.scroll_owner(id) {
                    tree.update_expanded(viewer);
                }
            }
        });
        self.behaviours.ranges.expanding.insert(id, timer);
    }

    /// Un `ScrollViewer` est elargi des qu'une de ses barres l'est.
    fn update_expanded(&mut self, viewer: ElementId) {
        let is_expanded = ["PART_HorizontalScrollBar", "PART_VerticalScrollBar"]
            .iter()
            .filter_map(|name| self.template_part(viewer, name))
            .any(|bar| self.bool(bar, p::SCROLL_BAR_IS_EXPANDED));
        self.set_current(viewer, p::SCROLL_BAR_IS_EXPANDED, Value::Bool(is_expanded));
    }
}

/// `ComputeScrollOffsetWithMinimalScroll` : plus petit defilement qui montre un intervalle.
fn smallest_scroll((start, end): (f64, f64), (child_start, child_end): (f64, f64)) -> f64 {
    let is_above = child_start < start && child_end < end;
    let is_below = child_end > end && child_start > start;
    let is_larger = child_end - child_start > end - start;
    if is_above && !is_larger || is_below && is_larger {
        child_start
    } else if is_above || is_below {
        child_end - (end - start)
    } else {
        start
    }
}

#[cfg(test)]
mod tests {
    use super::smallest_scroll;

    #[test]
    fn scrolling_stops_as_soon_as_the_target_is_visible() {
        assert_eq!(smallest_scroll((100.0, 200.0), (120.0, 140.0)), 100.0);
        assert_eq!(smallest_scroll((100.0, 200.0), (50.0, 70.0)), 50.0);
        assert_eq!(smallest_scroll((100.0, 200.0), (190.0, 230.0)), 130.0);
        assert_eq!(smallest_scroll((100.0, 200.0), (150.0, 400.0)), 150.0);
    }
}
