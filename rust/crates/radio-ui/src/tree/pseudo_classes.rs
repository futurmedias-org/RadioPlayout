//! Pseudo-classes que l'etat d'un controle suffit a deduire. Celles de la souris, du clavier et du focus sont posees par l'etage `input`.

use super::{ElementId, Tree};
use crate::{
    controls,
    registry::{properties as p, types as t},
    value::{Value, enums::ExpandDirection},
};

/// Tons d'une pastille (`DesignControls.cs`).
const TONES: &[&str] = &[
    "ok", "info", "warning", "error", "onair", "ready", "cue", "auto", "assist", "live", "neutral",
];

pub(super) fn is_active(tree: &Tree, id: ElementId, class: &str) -> bool {
    let is = |base| tree.is_a(id, base);
    let text = |property| tree.value(id, property);
    match &class[1..] {
        "disabled" => !controls::is_effectively_enabled(tree, id),
        "checked" if is(t::TOGGLE_BUTTON) => tree.value(id, p::IS_CHECKED) == Value::Bool(true),
        "unchecked" if is(t::TOGGLE_BUTTON) => tree.value(id, p::IS_CHECKED) == Value::Bool(false),
        "indeterminate" if is(t::TOGGLE_BUTTON) => tree.value(id, p::IS_CHECKED).is_null(),
        "indeterminate" if is(t::PROGRESS_BAR) => tree.bool(id, p::IS_INDETERMINATE),
        "vertical" => orientation(tree, id) == Some(1),
        "horizontal" => orientation(tree, id) == Some(0),
        "selected" => controls::is_selected(tree, id),
        "empty" if is(t::CONTENT_PRESENTER) => tree.value(id, p::CONTENT).is_null(),
        "empty" if is(t::TEXT_BOX) => text(p::TEXT).as_text().unwrap_or_default().is_empty(),
        "empty" if is(t::ITEMS_CONTROL) => controls::items(tree, id).is_empty(),
        "singleitem" if is(t::ITEMS_CONTROL) => controls::items(tree, id).len() == 1,
        "dropdownopen" if is(t::COMBO_BOX) => tree.bool(id, p::IS_DROP_DOWN_OPEN),
        "expanded" if is(t::EXPANDER) => tree.bool(id, p::IS_EXPANDED),
        direction @ ("up" | "down" | "left" | "right") if is(t::EXPANDER) => {
            let name = ExpandDirection::INFO.name_of(tree.enumeration(id, p::EXPAND_DIRECTION));
            name.is_some_and(|name| name.eq_ignore_ascii_case(direction))
        }
        // Le bouton des fleches est a droite, sauf reglage contraire dont l'application ne se sert pas.
        "right" if is(t::BUTTON_SPINNER) => true,
        "normal" if is(t::TITLE_BAR) => true,
        "solid" if is(t::PILL) => tree.bool(id, p::PILL_SOLID),
        tone if is(t::PILL) && TONES.contains(&tone) => {
            let chosen = text(p::PILL_TONE);
            chosen.as_text().unwrap_or("neutral").to_lowercase() == tone
        }
        "warning" if is(t::BIG_TIME) => text(p::BIG_TIME_TONE).as_text() == Some("Warning"),
        "critical" if is(t::BIG_TIME) => text(p::BIG_TIME_TONE).as_text() == Some("Critical"),
        _ => false,
    }
}

/// Orientation des controles qui la montrent en pseudo-classe.
fn orientation(tree: &Tree, id: ElementId) -> Option<i32> {
    let property = if tree.is_a(id, t::PROGRESS_BAR) {
        p::PROGRESS_ORIENTATION
    } else if [t::SCROLL_BAR, t::SLIDER, t::TRACK].iter().any(|kind| tree.is_a(id, *kind)) {
        p::RANGE_ORIENTATION
    } else {
        return None;
    };
    Some(tree.enumeration(id, property))
}
