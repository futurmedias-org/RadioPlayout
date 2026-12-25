//! Texte à la façon de .NET. Pas d'équivalent dans `src/` : ces fonctions tiennent lieu de celles de `string` que le contrat utilise.

use std::cmp::Ordering;

/// `ToUpperInvariant` : une majuscule par caractère, jamais « SS » pour « ß ».
pub fn upper(text: &str) -> String {
    text.chars().map(upper_char).collect()
}

pub fn upper_char(c: char) -> char {
    let mut all = c.to_uppercase();
    match (all.next(), all.next()) {
        // Le « ı » sans point garde sa forme.
        (Some(u), None) if c != 'ı' => u,
        _ => c,
    }
}

/// `StringComparison.OrdinalIgnoreCase`.
pub fn eq_ignore_case(a: &str, b: &str) -> bool {
    a.chars().map(upper_char).eq(b.chars().map(upper_char))
}

/// `StringComparer.Ordinal` : l'ordre des unités UTF-16.
pub fn cmp_ordinal(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// `string.Length` : en unités UTF-16.
pub fn len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// Début du texte, `max` unités UTF-16 au plus ; un caractère à cheval sur la limite n'est pas gardé.
pub fn truncate(text: &str, max: usize) -> &str {
    let mut units = 0;
    let end = text.char_indices().find(|(_, c)| {
        units += c.len_utf16();
        units > max
    });
    end.map_or(text, |(i, _)| &text[..i])
}

/// `int.TryParse` : espaces autour et signe acceptés.
pub fn parse_int(text: &str) -> Option<i32> {
    text.trim_matches(|c| matches!(c, ' ' | '\t'..='\r')).parse().ok()
}

/// `string.IsNullOrWhiteSpace`.
pub fn is_blank(text: Option<&str>) -> bool {
    text.is_none_or(|t| t.trim().is_empty())
}

/// Nombre à `decimals` décimales, avec un point : le format « 0.0 » de .NET, qui arrondit à partir de 15 chiffres significatifs, la moitié s'éloignant de zéro.
pub fn fixed(value: f64, decimals: usize) -> String {
    let scientific = format!("{:.14e}", value.abs());
    let (mantissa, exponent) = scientific.split_once('e').expect("notation scientifique");
    let mut digits: Vec<u8> = mantissa.bytes().filter(|b| *b != b'.').map(|b| b - b'0').collect();
    // Chiffres placés pour que la virgule tombe après `point` chiffres.
    let mut point = exponent.parse::<i32>().expect("exposant") + 1;
    while point < 1 {
        digits.insert(0, 0);
        point += 1;
    }
    let mut point = point as usize;
    digits.resize(digits.len().max(point + decimals + 1), 0);
    let up = digits[point + decimals] >= 5;
    digits.truncate(point + decimals);
    if up {
        let mut i = digits.len();
        loop {
            if i == 0 {
                digits.insert(0, 1);
                point += 1;
                break;
            }
            i -= 1;
            if digits[i] == 9 {
                digits[i] = 0;
            } else {
                digits[i] += 1;
                break;
            }
        }
    }
    let zero = digits.iter().all(|d| *d == 0);
    let mut text = String::from(if value < 0.0 && !zero { "-" } else { "" });
    for (i, d) in digits.iter().enumerate() {
        if i == point {
            text.push('.');
        }
        text.push(char::from(b'0' + d));
    }
    text
}
