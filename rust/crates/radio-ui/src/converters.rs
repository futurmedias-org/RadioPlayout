//! Convertisseurs de liaison d'Avalonia et de Fluent, et ceux que l'application ajoute (couleur d'une gravite, texte d'une date).

use std::{fmt, rc::Rc};

use crate::{
    math::are_close,
    ui::Ui,
    value::{CornerRadius, Thickness, Value, enums::ScrollBarVisibility},
    xaml::{XamlObject, XamlValue},
};

type Convert = Rc<dyn Fn(&Ui, &Value, &Value) -> Option<Value>>;
type ConvertMany = Rc<dyn Fn(&Ui, &[Value]) -> Option<Value>>;

/// Un convertisseur de l'application, enregistre par `Ui::set_converter` sous le nom que les vues citent (`DesignConverters.HexBrush`). Il recoit la
/// valeur et le `ConverterParameter` ; `None` laisse la valeur de repli.
#[derive(Clone, Default)]
pub struct ValueConverter {
    convert: Option<Convert>,
    back: Option<Convert>,
    many: Option<ConvertMany>,
}

impl ValueConverter {
    /// `FuncValueConverter`.
    pub fn new(convert: impl Fn(&Ui, &Value, &Value) -> Option<Value> + 'static) -> Self {
        Self {
            convert: Some(Rc::new(convert)),
            ..Self::default()
        }
    }

    /// `FuncMultiValueConverter`.
    pub fn many(convert: impl Fn(&Ui, &[Value]) -> Option<Value> + 'static) -> Self {
        Self {
            many: Some(Rc::new(convert)),
            ..Self::default()
        }
    }

    /// `ConvertBack`, pour une liaison dans les deux sens.
    #[must_use]
    pub fn with_back(mut self, back: impl Fn(&Ui, &Value, &Value) -> Option<Value> + 'static) -> Self {
        self.back = Some(Rc::new(back));
        self
    }

    pub(crate) fn convert(&self, ui: &Ui, value: &Value, parameter: &Value) -> Option<Value> {
        self.convert.as_ref()?(ui, value, parameter)
    }

    pub(crate) fn convert_back(&self, ui: &Ui, value: &Value, parameter: &Value) -> Option<Value> {
        self.back.as_ref()?(ui, value, parameter)
    }

    pub(crate) fn convert_many(&self, ui: &Ui, values: &[Value]) -> Option<Value> {
        self.many.as_ref()?(ui, values)
    }
}

impl fmt::Debug for ValueConverter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ValueConverter")
    }
}

/// Convertisseur statique a une entree : `StringConverters.IsNotNullOrEmpty`. `None` s'il n'est pas connu ici.
pub fn convert(name: &str, value: &Value, parameter: &Value) -> Option<Value> {
    let empty = || value.is_null() || value.as_text() == Some("");
    Some(Value::Bool(match name {
        "StringConverters.IsNullOrEmpty" => empty(),
        "StringConverters.IsNotNullOrEmpty" => !empty(),
        "ObjectConverters.IsNull" => value.is_null(),
        "ObjectConverters.IsNotNull" => !value.is_null(),
        "ObjectConverters.Equal" => value == parameter,
        "ObjectConverters.NotEqual" => value != parameter,
        "BoolConverters.Not" => !value.as_bool()?,
        _ => return None,
    }))
}

/// Convertisseur a plusieurs entrees.
pub fn convert_many(name: &str, values: &[Value], parameter: &Value) -> Option<Value> {
    match name {
        "BoolConverters.And" => Some(Value::Bool(values.iter().all(|v| v.as_bool() == Some(true)))),
        "BoolConverters.Or" => Some(Value::Bool(values.iter().any(|v| v.as_bool() == Some(true)))),
        "MenuScrollingVisibilityConverter.Instance" => menu_scrolls(values, parameter),
        "StringFormatConverter" => {
            let (first, arguments) = values.split_first()?;
            Some(Value::text(&format_many(first.as_text()?, arguments)))
        }
        _ => None,
    }
}

/// Un menu montre une fleche tant qu'il reste a defiler de ce cote : `parameter` est la part, en pour cent, ou il n'y a plus rien.
fn menu_scrolls(values: &[Value], parameter: &Value) -> Option<Value> {
    let [Value::Enum(visibility), offset, extent, viewport] = values else {
        return None;
    };
    let (offset, extent, viewport) = (offset.as_double()?, extent.as_double()?, viewport.as_double()?);
    if *visibility != ScrollBarVisibility::Auto as i32 {
        return Some(Value::Bool(*visibility == ScrollBarVisibility::Visible as i32));
    }
    let end: f64 = match parameter {
        Value::Text(text) => text.parse().ok()?,
        value => value.as_double()?,
    };
    let scrolled = (offset * 100.0 / (extent - viewport)).clamp(0.0, 100.0);
    Some(Value::Bool(!are_close(extent, viewport) && !are_close(scrolled, end)))
}

/// Convertisseur declare en ressource, avec ses reglages.
pub fn convert_with(converter: &XamlObject, value: &Value) -> Option<Value> {
    let setting = |name: &str| match converter.attribute(name) {
        Some(XamlValue::Text(text)) => Some(text.as_str()),
        _ => None,
    };
    let number = |name: &str, default: f64| setting(name).and_then(|text| text.trim().parse().ok()).unwrap_or(default);
    match converter.name.local.as_str() {
        "CornerRadiusFilterConverter" => {
            let Value::CornerRadius(radius) = value else {
                return Some(value.clone());
            };
            let filter = setting("Filter").unwrap_or_default();
            let scale = number("Scale", 1.0);
            let keep = |corner: &str, radius: f64| {
                let kept = filter.split(',').any(|name| name.trim().eq_ignore_ascii_case(corner));
                if kept { radius * scale } else { 0.0 }
            };
            Some(Value::CornerRadius(CornerRadius::new(
                keep("TopLeft", radius.top_left),
                keep("TopRight", radius.top_right),
                keep("BottomRight", radius.bottom_right),
                keep("BottomLeft", radius.bottom_left),
            )))
        }
        "MarginMultiplierConverter" => {
            let indent = number("Indent", 0.0);
            let thickness = match value {
                Value::Int(depth) => Thickness::uniform(*depth as f64),
                Value::Thickness(thickness) => *thickness,
                _ => return Some(Value::Thickness(Thickness::uniform(0.0))),
            };
            let side = |name: &str, size: f64| {
                let kept = setting(name).is_some_and(|text| text.trim().eq_ignore_ascii_case("true"));
                if kept { indent * size } else { 0.0 }
            };
            Some(Value::Thickness(Thickness::new(
                side("Left", thickness.left),
                side("Top", thickness.top),
                side("Right", thickness.right),
                side("Bottom", thickness.bottom),
            )))
        }
        _ => None,
    }
}

/// `StringFormat` d'une liaison : `{0} min`, ou un format seul (`F1`), qu'Avalonia entoure lui-meme.
pub fn format(pattern: &str, value: &Value) -> String {
    let pattern = pattern.strip_prefix("{}").unwrap_or(pattern);
    if pattern.contains('{') {
        format_many(pattern, std::slice::from_ref(value))
    } else {
        format_one(value, pattern)
    }
}

/// `string.Format` : chaque `{n}` ou `{n:format}` est remplace, `{{` et `}}` sont des accolades.
fn format_many(pattern: &str, values: &[Value]) -> String {
    let mut result = String::with_capacity(pattern.len());
    let mut rest = pattern;
    while let Some(position) = rest.find(['{', '}']) {
        result.push_str(&rest[..position]);
        let after = &rest[position + 1..];
        let brace = if rest[position..].starts_with('{') { '{' } else { '}' };
        if let Some(next) = after.strip_prefix(brace) {
            result.push(brace);
            rest = next;
            continue;
        }
        let Some((inside, next)) = after.split_once('}').filter(|_| brace == '{') else {
            result.push(brace);
            rest = after;
            continue;
        };
        let (index, format) = inside.split_once(':').unwrap_or((inside, ""));
        let index = index.split(',').next().unwrap_or(index).trim();
        if let Some(value) = index.parse::<usize>().ok().and_then(|index| values.get(index)) {
            result.push_str(&format_one(value, format));
        }
        rest = next;
    }
    result.push_str(rest);
    result
}

/// Un nombre selon un format .NET simple (`0`, `F1`, `N2`, `P0`, `0.0`), sous la culture francaise ; autrement, le texte de la valeur.
/// Comme `format`, pour un `decimal` : les chiffres arrondis sont ceux qui s'affichent, pas ceux de la valeur binaire.
pub fn format_decimal(format: &str, number: f64) -> String {
    // Quinze chiffres, comme la conversion d'un `double` en `decimal`, puis un rien vers l'exterieur pour que les moities montent.
    let nudged = number + number.abs() * 1e-15 * number.signum();
    let is_plain = format.is_empty() || format.contains("G");
    self::format(format, &Value::Double(if is_plain { number } else { nudged }))
}

fn format_one(value: &Value, format: &str) -> String {
    let Some(number) = value.as_double().filter(|_| !format.is_empty()) else {
        return value.display();
    };
    let digits = |text: &str| text.parse::<usize>().ok();
    let decimals = match format.split_at(1) {
        ("F" | "f" | "N" | "n", rest) => digits(rest).or(Some(2)),
        ("P" | "p", rest) => {
            let text = fixed(number * 100.0, digits(rest).unwrap_or(2));
            return format!("{text} %");
        }
        ("0", rest) => match rest.strip_prefix('.') {
            Some(zeros) if zeros.chars().all(|c| c == '0') => Some(zeros.len()),
            None if rest.is_empty() => Some(0),
            _ => None,
        },
        _ => None,
    };
    decimals.map_or_else(|| value.display(), |decimals| fixed(number, decimals))
}

/// Arrondi au plus loin de zero, comme .NET pour les formats a decimales fixes.
fn fixed(number: f64, decimals: usize) -> String {
    let scale = 10f64.powi(decimals as i32);
    let rounded = (number.abs() * scale + 0.5).floor() / scale;
    format!("{:.decimals$}", rounded.copysign(number)).replace('.', ",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_follow_dotnet() {
        assert_eq!(format("à {0}", &Value::text("08:00")), "à 08:00");
        assert_eq!(format("{}{0:F1} dB", &Value::Double(-3.25)), "-3,3 dB");
        assert_eq!(format("{0} {{x}}", &Value::Int(3)), "3 {x}");
        assert_eq!(format("0", &Value::Double(2.5)), "3");
        assert_eq!(format_many("{1:0}%", &[Value::Null, Value::Double(35.0)]), "35%");
        assert_eq!(format("{0", &Value::Int(3)), "{0");
    }

    #[test]
    fn known_converters_answer_and_others_abstain() {
        assert_eq!(
            convert("StringConverters.IsNotNullOrEmpty", &Value::text(""), &Value::Null),
            Some(Value::Bool(false))
        );
        assert_eq!(convert("DesignConverters.HexBrush", &Value::Null, &Value::Null), None);
        assert_eq!(
            convert_many("BoolConverters.And", &[Value::Bool(true), Value::Null], &Value::Null),
            Some(Value::Bool(false))
        );
    }
}
