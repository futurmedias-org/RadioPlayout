//! Champ de nombre : portage de `NumericUpDown` et de `ButtonSpinner`, avec l'ecriture francaise du poste.

use std::collections::HashMap;

use crate::{
    converters,
    input::{Event, EventKind, FocusMethod, Key, Modifiers, PointerButton},
    reactive::Role,
    registry::{properties as p, types as t},
    tree::{ElementId, Tree},
    value::Value,
};

/// Sens dans lesquels la valeur peut encore aller (`ValidSpinDirections`).
const INCREASE: i32 = 1;
const DECREASE: i32 = 2;

/// Champs de nombre, et ce que chacun montrait au dernier passage.
#[derive(Default)]
pub(crate) struct Numbers(HashMap<ElementId, Shown>);

#[derive(Default, Clone, PartialEq)]
struct Shown {
    value: Value,
    text: Value,
    format: Value,
    /// Vrai quand l'operateur a tape autre chose qu'un nombre permis.
    is_invalid: bool,
    has_focus: bool,
    is_started: bool,
}

/// Lit un nombre comme `decimal.TryParse` avec `NumberStyles.Any`, en francais : virgule, espaces entre les milliers, signe devant ou derriere, parentheses, exposant.
fn parse(text: &str) -> Option<f64> {
    let mut text = text.trim();
    let mut is_negative = false;
    if let Some(inner) = text.strip_prefix('(').and_then(|rest| rest.strip_suffix(')')) {
        is_negative = true;
        text = inner.trim();
    }
    let text = text.replacen('€', "", 1);
    let mut text = text.trim();
    for sign in ['-', '\u{2212}', '+'] {
        let rest = text.strip_prefix(sign).or_else(|| text.strip_suffix(sign));
        if let Some(rest) = rest {
            if is_negative {
                return None;
            }
            is_negative = sign != '+';
            text = rest.trim();
            break;
        }
    }
    let (number, exponent) = match text.split_once(['e', 'E']) {
        Some((number, exponent)) => (number, Some(exponent)),
        None => (text, None),
    };
    let (whole, decimals) = number.split_once(',').unwrap_or((number, ""));
    let whole: String = whole.chars().filter(|c| !matches!(c, ' ' | '\u{a0}' | '\u{202f}')).collect();
    let is_digits = |text: &str| text.chars().all(|c| c.is_ascii_digit());
    if (whole.is_empty() && decimals.is_empty()) || !is_digits(&whole) || !is_digits(decimals) {
        return None;
    }
    if exponent.is_some_and(|exponent| exponent.parse::<i32>().is_err()) {
        return None;
    }
    let sign = if is_negative { "-" } else { "" };
    format!("{sign}0{whole}.{decimals}0e{}", exponent.unwrap_or("0")).parse().ok()
}

/// Vrai si le format montre un pourcentage (`P`, hors des apostrophes).
fn is_percent(format: &str) -> bool {
    format
        .find('P')
        .is_some_and(|at| !(format[..at].contains('\'') && format[at..].contains('\'')))
}

/// `NumericUpDown.ConvertTextToValueCore`. `shown` est la valeur ecrite dans le format du champ.
fn read(text: &str, shown: Option<&str>, format: &str) -> Option<f64> {
    if is_percent(format) {
        return parse(&text.replace('%', "")).map(|value| decimal(value / 100.0));
    }
    if let Some(value) = parse(text) {
        return Some(value);
    }
    // Un format comme `0°` ne se relit pas : ses signes sont otes s'ils sont tous la.
    let shown = shown.filter(|shown| !shown.is_empty() && parse(shown).is_none())?;
    let is_sign = |c: &char| !c.is_numeric();
    if shown.chars().filter(is_sign).any(|c| !text.contains(c)) {
        return None;
    }
    parse(&text.chars().filter(|c| c.is_numeric()).collect::<String>())
}

/// Les valeurs sont des `decimal` en C# : une somme n'y laisse pas d'erreur d'arrondi.
fn decimal(value: f64) -> f64 {
    if value.abs() < 1e15 {
        format!("{value:.12}").parse().unwrap_or(value)
    } else {
        value
    }
}

/// Texte d'une valeur dans le format du champ (`ConvertValueToText`).
pub(crate) fn number_text(value: &Value, format: &Value) -> Option<Value> {
    let number = value.as_double()?;
    let format = format.as_text().unwrap_or_default();
    Some(Value::text(&converters::format_decimal(format, number)))
}

impl Tree {
    pub(super) fn add_number(&mut self, id: ElementId) {
        self.behaviours.numbers.0.insert(id, Shown::default());
        self.follow_later(id);
    }

    pub(super) fn forget_number(&mut self, id: ElementId) {
        self.behaviours.numbers.0.remove(&id);
    }

    /// Le champ ou ses fleches viennent d'etre construits : leur etat est a refaire.
    pub(crate) fn number_template_changed(&mut self, id: ElementId) {
        let owner = if self.is_a(id, t::NUMERIC_UP_DOWN) {
            Some(id)
        } else {
            self.element(id).templated_parent
        };
        if let Some(owner) = owner.filter(|owner| self.is_a(*owner, t::NUMERIC_UP_DOWN)) {
            self.number(owner).is_started = false;
            self.invalidate(owner, Role::Watch);
        }
    }

    fn number(&mut self, id: ElementId) -> &mut Shown {
        self.behaviours.numbers.0.entry(id).or_default()
    }

    /// Texte et valeur du champ se suivent. Rend vrai si l'un d'eux a change.
    pub(super) fn follow_number(&mut self, id: ElementId) -> bool {
        if self.is_fresh(id, Role::Watch) {
            return false;
        }
        let (value, text, format) = self.run(id, Role::Watch, |tree| {
            for property in [p::NUMBER_MINIMUM, p::NUMBER_MAXIMUM, p::NUMBER_INCREMENT, p::NUMBER_IS_READ_ONLY] {
                tree.value(id, property);
            }
            if let Some(spinner) = tree.template_part(id, "PART_Spinner") {
                tree.value(spinner, p::ALLOW_SPIN);
            }
            let field = tree.template_part(id, "PART_TextBox");
            let text = field.map_or_else(|| tree.value(id, p::NUMBER_TEXT), |field| tree.value(field, p::TEXT));
            (tree.value(id, p::NUMBER_VALUE), text, tree.value(id, p::NUMBER_FORMAT))
        });
        let shown = self.number(id).clone();
        let mut changed = false;
        if !shown.is_started || shown.value != value || shown.format != format {
            changed = true;
            // Une valeur du ViewModel : le texte la montre, a la place de ce que l'operateur tapait.
            if !shown.is_started && !self.is_set(id, p::NUMBER_TEXT) {
                self.set_value(id, p::NUMBER_TEXT, crate::tree::Source::Value(text.clone()));
            }
            self.write_number(id);
        } else if shown.text != text {
            changed = true;
            // Le gabarit ne lie le champ que dans un sens : ce qui y est tape revient ici.
            self.set_current(id, p::NUMBER_TEXT, text);
            let is_valid = self.read_number(id);
            self.number(id).is_invalid = !is_valid;
        }
        self.allow_spinning(id);
        changed
    }

    /// Ecrit la valeur dans le champ, dans son format.
    fn write_number(&mut self, id: ElementId) {
        let (value, format) = (self.value(id, p::NUMBER_VALUE), self.value(id, p::NUMBER_FORMAT));
        let text = number_text(&value, &format).unwrap_or(Value::Null);
        self.set_current(id, p::NUMBER_TEXT, text.clone());
        if let Some(field) = self.template_part(id, "PART_TextBox") {
            self.set_current(field, p::TEXT, text.clone());
        }
        let shown = self.number(id);
        shown.value = value;
        shown.format = format;
        shown.text = text;
        shown.is_invalid = false;
        shown.is_started = true;
    }

    /// Prend le texte du champ comme valeur, sans le reecrire. Rend faux si ce n'est pas un nombre permis.
    fn read_number(&mut self, id: ElementId) -> bool {
        let (value, format) = (self.value(id, p::NUMBER_VALUE), self.value(id, p::NUMBER_FORMAT));
        let text = self.value(id, p::NUMBER_TEXT);
        let (minimum, maximum) = (self.double(id, p::NUMBER_MINIMUM), self.double(id, p::NUMBER_MAXIMUM));
        let shown = number_text(&value, &format);
        let read = match text.as_text().unwrap_or_default() {
            "" => Some(Value::Null),
            text if shown.as_ref().and_then(Value::as_text) == Some(text) => Some(value.clone()),
            typed => read(typed, shown.as_ref().and_then(Value::as_text), format.as_text().unwrap_or_default())
                .filter(|number| (minimum..=maximum).contains(number))
                .map(Value::Double),
        };
        let is_valid = read.is_some();
        if let Some(read) = read
            && read != value
        {
            self.set_current(id, p::NUMBER_VALUE, read);
        }
        // Le ViewModel a pu arrondir ce qu'il a recu : le champ garde ce qui est tape.
        let value = self.value(id, p::NUMBER_VALUE);
        let shown = self.number(id);
        shown.value = value;
        shown.text = text;
        shown.is_invalid = false;
        is_valid
    }

    /// `SetValidSpinDirection` : les fleches ne servent que dans un sens encore permis.
    fn allow_spinning(&mut self, id: ElementId) {
        let Some(spinner) = self.template_part(id, "PART_Spinner") else {
            return;
        };
        let mut directions = 0;
        let can_change = self.double(id, p::NUMBER_INCREMENT) != 0.0 && !self.bool(id, p::NUMBER_IS_READ_ONLY);
        if can_change && !self.number(id).is_invalid {
            let value = self.value(id, p::NUMBER_VALUE).as_double();
            if value.is_none_or(|value| value < self.double(id, p::NUMBER_MAXIMUM)) {
                directions |= INCREASE;
            }
            if value.is_none_or(|value| value > self.double(id, p::NUMBER_MINIMUM)) {
                directions |= DECREASE;
            }
        }
        self.set_current(spinner, p::VALID_SPIN_DIRECTION, Value::Enum(directions));
        let can_spin = self.bool(spinner, p::ALLOW_SPIN);
        for (name, direction) in [("PART_IncreaseButton", INCREASE), ("PART_DecreaseButton", DECREASE)] {
            if let Some(button) = self.template_part(spinner, name) {
                self.set_current(button, p::IS_ENABLED, Value::Bool(can_spin && directions & direction != 0));
            }
        }
    }

    /// Un cran dans un sens, sur les fleches, au clavier ou a la molette.
    fn spin(&mut self, spinner: ElementId, direction: i32, is_wheel: bool) {
        let number = self
            .element(spinner)
            .templated_parent
            .filter(|id| self.is_a(*id, t::NUMERIC_UP_DOWN));
        let Some(id) = number else { return };
        if !self.bool(id, p::ALLOW_SPIN) || self.bool(id, p::NUMBER_IS_READ_ONLY) {
            return;
        }
        let field = self.template_part(id, "PART_TextBox");
        if is_wheel && (field.is_none() || self.focused() != field) {
            return;
        }
        if self.enumeration(spinner, p::VALID_SPIN_DIRECTION) & direction == 0 {
            return;
        }
        let (minimum, maximum) = (self.double(id, p::NUMBER_MINIMUM), self.double(id, p::NUMBER_MAXIMUM));
        let is_up = direction == INCREASE;
        let next = match self.value(id, p::NUMBER_VALUE).as_double() {
            Some(value) => {
                let step = self.double(id, p::NUMBER_INCREMENT);
                decimal(if is_up { value + step } else { value - step })
            }
            None if is_up && self.is_set(id, p::NUMBER_MINIMUM) => minimum,
            None if !is_up && self.is_set(id, p::NUMBER_MAXIMUM) => maximum,
            None => 0.0,
        };
        self.set_current(id, p::NUMBER_VALUE, Value::Double(next.min(maximum).max(minimum)));
    }

    pub(super) fn spinner_event(&mut self, id: ElementId, event: &mut Event) {
        let button = |tree: &Self, name| tree.template_part(id, name);
        match event.kind {
            EventKind::Click if self.bool(id, p::ALLOW_SPIN) => {
                if button(self, "PART_IncreaseButton") == Some(event.source) {
                    self.spin(id, INCREASE, false);
                } else if button(self, "PART_DecreaseButton") == Some(event.source) {
                    self.spin(id, DECREASE, false);
                }
            }
            EventKind::KeyDown if matches!(event.key, Key::Up | Key::Down) && self.bool(id, p::ALLOW_SPIN) => {
                self.spin(id, if event.key == Key::Up { INCREASE } else { DECREASE }, false);
                event.handled = true;
            }
            EventKind::KeyDown if event.key == Key::Enter => {
                let focused = self.focused();
                let on_arrow = |name| focused.is_some() && button(self, name) == focused;
                event.handled = on_arrow("PART_IncreaseButton") || on_arrow("PART_DecreaseButton");
            }
            EventKind::PointerWheelChanged if self.bool(id, p::ALLOW_SPIN) && self.is_focus_within(id) && event.delta.y != 0.0 => {
                self.spin(id, if event.delta.y < 0.0 { DECREASE } else { INCREASE }, true);
                event.handled = true;
            }
            _ => {}
        }
    }

    pub(super) fn number_event(&mut self, id: ElementId, event: &mut Event) {
        match event.kind {
            EventKind::KeyDown if event.key == Key::Enter => {
                event.handled = !self.read_number(id);
                self.allow_spinning(id);
            }
            EventKind::GotFocus => self.number_focus_changed(id),
            // En quittant le champ, un texte qui n'est pas un nombre rend sa place a la valeur.
            EventKind::LostFocus => {
                self.read_number(id);
                self.write_number(id);
                self.allow_spinning(id);
                self.number_focus_changed(id);
            }
            _ => {}
        }
    }

    /// Le premier focus choisit tout le texte.
    fn number_focus_changed(&mut self, id: ElementId) {
        let has_focus = self.is_focus_within(id);
        let had_focus = std::mem::replace(&mut self.number(id).has_focus, has_focus);
        if has_focus
            && !had_focus
            && let Some(field) = self.template_part(id, "PART_TextBox")
        {
            self.focus(field, FocusMethod::Unspecified, Modifiers::NONE);
            self.select_all(field);
        }
    }

    /// Un clic dans le texte donne ensuite la souris aux fleches : tirer n'y choisit pas de texte (`TextBoxOnPointerPressed`).
    pub(super) fn number_field_pressed(&mut self, field: ElementId, event: &Event) {
        let owner = self.element(field).templated_parent.filter(|id| self.is_a(*id, t::NUMERIC_UP_DOWN));
        let spinner = owner.and_then(|id| self.template_part(id, "PART_Spinner"));
        if event.kind == EventKind::PointerPressed
            && event.button == Some(PointerButton::Left)
            && let Some(spinner) = spinner
        {
            self.post(move |tree| {
                if tree.get(spinner).is_some() {
                    tree.capture(Some(spinner));
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_read_in_french() {
        for (text, value) in [
            ("12", 12.0),
            (" 1 234,5 ", 1234.5),
            ("1\u{202f}000", 1000.0),
            ("-3", -3.0),
            ("3-", -3.0),
            ("(4)", -4.0),
            (",5", 0.5),
            ("5,", 5.0),
            ("1e3", 1000.0),
        ] {
            assert_eq!(parse(text), Some(value), "{text}");
        }
        for text in ["", "-", "1.5", "1,2,3", "abc", "1e", "--1"] {
            assert_eq!(parse(text), None, "{text}");
        }
    }

    #[test]
    fn signs_of_the_format_do_not_prevent_reading() {
        assert_eq!(read("90°", Some("45°"), "{0:0}°"), Some(90.0));
        assert_eq!(read("90x", Some("45°"), "{0:0}°"), None);
        assert_eq!(read("35 %", None, "P0"), Some(0.35));
        assert_eq!(decimal(0.1 + 0.2), 0.3);
    }
}
