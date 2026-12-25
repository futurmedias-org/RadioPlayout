//! Porte de `AlertText` (`Alerts/DiscordAlertMessage.cs`).
//!
//! Tout texte qui quitte le serveur passe ici (ADR-0053) : adresses (avec leurs identifiants eventuels) et adresses IP masquees, chemins de fichiers
//! reduits au nom du fichier, mentions Discord neutralisees, caracteres de controle retires, longueur bornee.

use std::sync::LazyLock;

use chrono::TimeDelta;
use radio_contracts::text;
use radio_contracts::time::{TICKS_PER_SECOND, span_ticks};
use regex::Regex;

const HIDDEN: &str = "[adresse masquée]";

struct Patterns {
    urls: Regex,
    windows_path: Regex,
    unix_path: Regex,
    ip: Regex,
    port: Regex,
    word: Regex,
}

// Fin d'un chemin : fin de ligne, parenthese fermante, guillemets, point-virgule, deux-points (les espaces en font partie :
// « /srv/audio/Mes titres/a b.mp3 »). Les motifs qui commencent par \A sont essayes a chaque position, voir replace_at.
static PATTERNS: LazyLock<Patterns> = LazyLock::new(|| {
    let regex = |source| Regex::new(source).expect("motif");
    Patterns {
        urls: regex(r#"\b[a-zA-Z][a-zA-Z0-9+.\-]*://[^\s)»"]+"#),
        windows_path: regex(r#"\A(?:[A-Za-z]:[\\/]|\\\\)(?:[^\\/\r\n)»";:]+[\\/])*(?<name>[^\\/\r\n)»";:]*)"#),
        unix_path: regex(r#"\A/(?:[^/\r\n)»";:]+/)+(?<name>[^/\r\n)»";:]*)"#),
        ip: regex(r"\A(?:\d{1,3}\.){3}\d{1,3}"),
        port: regex(r"\A:\d+"),
        word: regex(r"\A\w\z"),
    }
});

/// Longueur par defaut d'un texte.
pub const DEFAULT_LENGTH: usize = 900;

/// Le texte sans rien qui designe une machine ou une personne, `max` caracteres au plus.
pub fn clean(text: Option<&str>, max: usize) -> String {
    let Some(text) = text.filter(|t| !t.trim().is_empty()) else {
        return String::new();
    };
    let p = &*PATTERNS;
    let s = p.urls.replace_all(text, HIDDEN);
    let s = replace_at(&s, |c| !is_word(c), |rest| path(&p.windows_path, rest));
    let s = replace_at(
        &s,
        |c| !is_word(c) && !matches!(c, '.' | '-' | '/'),
        |rest| path(&p.unix_path, rest),
    );
    let s = replace_at(&s, |c| !is_word(c) && c != '.', ip);
    let mut clean = String::with_capacity(s.len() + 4);
    for c in s.chars() {
        match c {
            '\n' => clean.push(c),
            '@' => clean.push_str("@\u{200B}"), // jamais une mention, en plus de allowed_mentions
            c if !c.is_control() => clean.push(c),
            _ => {}
        }
    }
    shorten(clean.trim(), max)
}

/// Le texte, coupe avec « … » s'il depasse `max` caracteres.
pub(super) fn shorten(text: &str, max: usize) -> String {
    if text::len(text) <= max {
        return text.to_owned();
    }
    text::truncate(text, max - 1).trim_end().to_owned() + "…"
}

fn is_word(c: char) -> bool {
    PATTERNS.word.is_match(c.encode_utf8(&mut [0; 4]))
}

/// Remplace chaque passage que `find` reconnait au debut du reste du texte (sa longueur et son remplacement), si `after` accepte le caractere qui
/// precede. C'est le « (?<!…) » des motifs de la version C#, que `regex` ne connait pas.
fn replace_at(text: &str, after: impl Fn(char) -> bool, find: impl Fn(&str) -> Option<(usize, String)>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut previous = None;
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let found = if previous.is_none_or(&after) { find(rest) } else { None };
        let length = match found {
            Some((length, replacement)) => {
                out.push_str(&replacement);
                length
            }
            None => {
                out.push(c);
                c.len_utf8()
            }
        };
        previous = rest[..length].chars().next_back();
        rest = &rest[length..];
    }
    out
}

fn path(pattern: &Regex, rest: &str) -> Option<(usize, String)> {
    if !rest.starts_with(|c: char| c == '/' || c == '\\' || c.is_ascii_alphabetic()) {
        return None;
    }
    let m = pattern.captures(rest)?;
    let name = m["name"].trim();
    let name = if name.is_empty() { "[dossier]" } else { name };
    Some((m[0].len(), name.to_owned()))
}

/// Adresse IP, avec son port si elle en a un ; ce qui la suit ne doit pas la prolonger.
fn ip(rest: &str) -> Option<(usize, String)> {
    let ends = |at: usize| rest[at..].chars().next().is_none_or(|c| !is_word(c) && c != '.');
    let address = PATTERNS.ip.find(rest)?.end();
    let with_port = PATTERNS.port.find(&rest[address..]).map(|m| address + m.end());
    let end = with_port
        .filter(|end| ends(*end))
        .or_else(|| Some(address).filter(|end| ends(*end)))?;
    Some((end, HIDDEN.to_owned()))
}

/// « 45 s », « 2 min 10 », « 1 h 05 min », « 2 j 3 h ».
pub fn duration(t: TimeDelta) -> String {
    let t = t.max(TimeDelta::zero());
    if t.num_days() >= 1 {
        return format!("{} j {} h", t.num_days(), t.num_hours() % 24);
    }
    if t.num_hours() >= 1 {
        return format!("{} h {:02} min", t.num_hours(), t.num_minutes() % 60);
    }
    if t.num_minutes() >= 1 {
        return format!("{} min {:02}", t.num_minutes(), t.num_seconds() % 60);
    }
    format!("{} s", (span_ticks(t) as f64 / TICKS_PER_SECOND as f64).round_ties_even())
}
