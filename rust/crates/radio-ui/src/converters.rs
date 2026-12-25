//! Convertisseurs de liaison d'Avalonia et de Fluent. Ceux de l'application (couleur d'une gravite, texte d'une date) sont fournis par l'etage
//! `binding`, avec le ViewModel qu'ils lisent.

use crate::{
    value::{CornerRadius, Thickness, Value},
    xaml::{XamlObject, XamlValue},
};

/// Convertisseur statique a une entree : `StringConverters.IsNotNullOrEmpty`. `None` s'il n'est pas connu ici.
pub fn convert(name: &str, value: &Value, parameter: Option<&Value>) -> Option<Value> {
    let empty = || value.is_null() || value.as_text() == Some("");
    Some(Value::Bool(match name {
        "StringConverters.IsNullOrEmpty" => empty(),
        "StringConverters.IsNotNullOrEmpty" => !empty(),
        "ObjectConverters.IsNull" => value.is_null(),
        "ObjectConverters.IsNotNull" => !value.is_null(),
        "ObjectConverters.Equal" => value == parameter.unwrap_or(&Value::Null),
        "ObjectConverters.NotEqual" => value != parameter.unwrap_or(&Value::Null),
        "BoolConverters.Not" => !value.as_bool()?,
        _ => return None,
    }))
}

/// Convertisseur a plusieurs entrees.
pub fn convert_many(name: &str, values: &[Value]) -> Option<Value> {
    match name {
        "BoolConverters.And" => Some(Value::Bool(values.iter().all(|v| v.as_bool() == Some(true)))),
        "BoolConverters.Or" => Some(Value::Bool(values.iter().any(|v| v.as_bool() == Some(true)))),
        "StringFormatConverter" => {
            let (first, arguments) = values.split_first()?;
            Some(Value::text(&format_many(first.as_text()?, arguments)))
        }
        _ => None,
    }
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
            convert("StringConverters.IsNotNullOrEmpty", &Value::text(""), None),
            Some(Value::Bool(false))
        );
        assert_eq!(convert("DesignConverters.HexBrush", &Value::Null, None), None);
        assert_eq!(
            convert_many("BoolConverters.And", &[Value::Bool(true), Value::Null]),
            Some(Value::Bool(false))
        );
    }
}
