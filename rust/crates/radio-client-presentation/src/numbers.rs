//! Arrondis et ecritures de nombres comme .NET.

use radio_contracts::text;

/// `Math.Round(value, digits)` : la moitie va au chiffre pair.
pub fn round(value: f64, digits: i32) -> f64 {
    let power = 10f64.powi(digits);
    if value.abs() < 1e16 {
        (value * power).round_ties_even() / power
    } else {
        value
    }
}

/// `Math.Round(value, digits, MidpointRounding.AwayFromZero)`.
pub fn round_away(value: f64, digits: i32) -> f64 {
    let power = 10f64.powi(digits);
    if value.abs() < 1e16 {
        (value * power).round() / power
    } else {
        value
    }
}

/// `value.ToString("0.###", fr-FR)` : virgule, `decimals` decimales au plus, sans zeros a la fin.
pub fn french(value: f64, decimals: usize) -> String {
    let fixed = text::fixed(value, decimals);
    let short = if fixed.contains('.') {
        fixed.trim_end_matches('0').trim_end_matches('.')
    } else {
        &fixed
    };
    short.replace('.', ",")
}

/// `value.ToString("0.0", fr-FR)` : autant de decimales que demande.
pub fn french_fixed(value: f64, decimals: usize) -> String {
    text::fixed(value, decimals).replace('.', ",")
}

/// `double.TryParse(text, NumberStyles.AllowDecimalPoint, InvariantCulture)` : des chiffres et un point.
pub fn parse_plain(text: &str) -> Option<f64> {
    let is_plain = text.bytes().all(|b| b.is_ascii_digit() || b == b'.') && text.bytes().any(|b| b.is_ascii_digit());
    if is_plain { text.parse().ok() } else { None }
}

/// `double.TryParse(text, NumberStyles.Float, InvariantCulture)`, sans l'infini ni « NaN » : signe, point et exposant.
pub fn parse_float(text: &str) -> Option<f64> {
    let text = text.trim();
    let is_number = text
        .bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'+' | b'-' | b'e' | b'E'));
    if is_number { text.parse().ok() } else { None }
}

/// `value.ToString("N0", fr-FR)` : milliers separes par une espace fine insecable.
pub fn french_integer(value: i64) -> String {
    let digits = value.unsigned_abs().to_string();
    let mut text = String::from(if value < 0 { "-" } else { "" });
    for (i, digit) in digits.char_indices() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            text.push('\u{202f}');
        }
        text.push(digit);
    }
    text
}

/// Decibels avec signe et virgule : « +4,2 dB », « −1,5 dB », « 0,0 dB ».
pub fn decibels(db: f64) -> String {
    let rounded = round_away(db, 1);
    let sign = if rounded > 0.0 {
        "+"
    } else if rounded < 0.0 {
        "−"
    } else {
        ""
    };
    format!("{sign}{} dB", french_fixed(rounded.abs(), 1))
}
