//! Temps de l'editeur de cue et de l'editeur de mix (regle T2) : la precision de [`time_text::precise`] au centieme.

use crate::{numbers, view_models::time_text};

/// Decimales des temps du cue et du mix.
pub const DECIMALS: usize = 2;

/// « 0:00.18 », « 3:04.57 » ; un temps negatif vaut zero.
pub fn format(ms: i32) -> String {
    time_text::precise_ms(i64::from(ms.max(0)), DECIMALS)
}

/// Duree courte, unite ecrite : « 12,5 s », « 1:05 » au-dela d'une minute.
pub fn format_short(ms: i32) -> String {
    let ms = i64::from(ms.max(0));
    if ms >= 60_000 {
        time_text::duration_ms(ms)
    } else {
        time_text::seconds_ms(ms, 2)
    }
}

/// Lit une saisie : « 2:35.120 », « 2:35 », « 35,5 », « 95 » (secondes), « 1:02:35.120 ». `None` si ce n'est pas un temps.
pub fn parse(text: &str) -> Option<i32> {
    let mut t = text.trim().replace(',', ".").replace(' ', "");
    if t.ends_with(['s', 'S']) && !t.contains(':') {
        t.pop();
    }
    let parts: Vec<&str> = t.split(':').collect();
    let (last, before) = parts.split_last()?;
    if before.len() > 2 {
        return None;
    }
    let seconds = numbers::parse_plain(last)?;
    if !before.is_empty() && ((!last.contains('.') && !matches!(last.len(), 1 | 2)) || seconds >= 60.0) {
        return None;
    }
    let whole = |part: &str| -> Option<i64> {
        let is_plain = !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
        is_plain.then(|| part.parse::<i32>().ok().map(i64::from)).flatten()
    };
    let mut total = (seconds * 1000.0).round_ties_even() as i64;
    if let Some(minutes) = before.last() {
        let minutes = whole(minutes)?;
        if before.len() == 2 && minutes >= 60 {
            return None;
        }
        total += minutes * 60_000;
    }
    if before.len() == 2 {
        total += whole(before[0])? * 3_600_000;
    }
    i32::try_from(total).ok()
}
