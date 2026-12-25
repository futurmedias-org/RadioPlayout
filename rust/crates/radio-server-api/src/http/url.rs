//! Adresses et formulaires, lus comme Kestrel et ASP.NET Core.

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use radio_contracts::{DateTime, text};

/// `Uri.EscapeDataString`.
pub fn escape(value: &str) -> String {
    const SET: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_').remove(b'~');
    utf8_percent_encode(value, SET).to_string()
}

/// Chemin decode, sans « . » ni « .. ». « %2F » reste tel quel : une barre codee n'est pas un separateur. `None` : chemin refuse (octet nul).
pub fn decode_path(raw: &str) -> Option<String> {
    let mut decoded = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find('%') {
        decoded.push_str(&rest[..start]);
        rest = &rest[start..];
        // Une suite d'octets codes forme un ou plusieurs caracteres.
        let mut bytes = Vec::new();
        while let Some(byte) = coded_byte(&rest[3 * bytes.len()..]) {
            if byte == 0 {
                return None;
            }
            if byte == b'/' {
                break;
            }
            bytes.push(byte);
        }
        let coded = &rest[..3 * bytes.len()];
        match std::str::from_utf8(&bytes) {
            Ok(text) => decoded.push_str(text),
            Err(_) => decoded.push_str(coded),
        }
        rest = &rest[coded.len()..];
        // « %2F », ou un « % » isole.
        if bytes.is_empty() || coded_byte(rest) == Some(b'/') {
            let keep = if coded_byte(rest).is_some() { 3 } else { 1 };
            let keep = keep.min(rest.len());
            decoded.push_str(&rest[..keep]);
            rest = &rest[keep..];
        }
    }
    decoded.push_str(rest);
    Some(remove_dot_segments(&decoded))
}

fn coded_byte(text: &str) -> Option<u8> {
    let bytes = text.as_bytes();
    if bytes.first() != Some(&b'%') {
        return None;
    }
    let digit = |b: Option<&u8>| char::from(*b?).to_digit(16);
    Some((digit(bytes.get(1))? * 16 + digit(bytes.get(2))?) as u8)
}

fn remove_dot_segments(path: &str) -> String {
    if !path.contains("/.") {
        return path.to_owned();
    }
    let mut kept: Vec<&str> = Vec::new();
    let mut parts = path.split('/').skip(1).peekable();
    while let Some(part) = parts.next() {
        let last = parts.peek().is_none();
        match part {
            "." | ".." => {
                if part == ".." {
                    kept.pop();
                }
                if last {
                    kept.push("");
                }
            }
            part => kept.push(part),
        }
    }
    format!("/{}", kept.join("/"))
}

/// Hote acceptable, comme Kestrel : un nom ou une adresse IPv4, ou une adresse IPv6 entre crochets, puis un port ; vide aussi.
pub(super) fn is_host(host: &[u8]) -> bool {
    let (name, port) = match host.iter().position(|b| *b == b']') {
        Some(end) => (&host[..=end], &host[end + 1..]),
        None => host.split_at(host.iter().position(|b| *b == b':').unwrap_or(host.len())),
    };
    let named = match name {
        [b'[', inside @ .., b']'] => inside.len() >= 2 && inside.iter().all(|b| b.is_ascii_hexdigit() || b":.".contains(b)),
        name => name.iter().all(|b| b.is_ascii_alphanumeric() || b"!$&'()-._~".contains(b)),
    };
    named && matches!(port, [] | [b':', ..]) && port.len() <= 6 && port.iter().skip(1).all(u8::is_ascii_digit)
}

/// `PathString.StartsWithSegments` : casse ignoree, sur des segments entiers.
pub fn starts_with_segments(path: &str, base: &str) -> bool {
    let mut path = path.chars();
    base.chars()
        .all(|b| path.next().is_some_and(|p| text::upper_char(p) == text::upper_char(b)))
        && matches!(path.next(), None | Some('/'))
}

/// Champs d'une adresse ou d'un formulaire : noms sans casse, valeurs repetees gardees dans l'ordre.
#[derive(Clone, Debug, Default)]
pub struct Fields(Vec<(String, String)>);

impl Fields {
    pub fn parse(encoded: &str) -> Self {
        Fields(url::form_urlencoded::parse(encoded.as_bytes()).into_owned().collect())
    }

    pub fn push(&mut self, name: String, value: String) {
        self.0.push((name, value));
    }

    /// Premiere valeur.
    pub fn first(&self, name: &str) -> Option<&str> {
        self.all(name).next()
    }

    pub fn all(&self, name: &str) -> impl Iterator<Item = &str> {
        self.0
            .iter()
            .filter(move |(n, _)| text::eq_ignore_case(n, name))
            .map(|(_, value)| value.as_str())
    }

    /// `StringValues.ToString()` : les valeurs separees par des virgules ; vide si le champ manque.
    pub fn joined(&self, name: &str) -> String {
        self.all(name).collect::<Vec<_>>().join(",")
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0.iter().map(|(n, v)| (n.as_str(), v.as_str()))
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Parametre facultatif : `None` s'il manque, erreur s'il est illisible (400).
pub fn optional<T>(value: Option<&str>, read: impl Fn(&str) -> Option<T>) -> Result<Option<T>, super::reply::Failure> {
    match value {
        None => Ok(None),
        Some(value) => match read(value) {
            Some(value) => Ok(Some(value)),
            None => Err(super::reply::empty(axum::http::StatusCode::BAD_REQUEST).into()),
        },
    }
}

/// Date d'une adresse ; sans fuseau, elle est en UTC.
pub fn date(value: &str) -> Option<DateTime> {
    let value = value.trim();
    let date = DateTime::parse(value)
        .or_else(|| DateTime::parse(&value.replacen(' ', "T", 1)))
        .or_else(|| {
            // La culture du C# lit aussi le mois en premier.
            let day = chrono::NaiveDate::parse_from_str(value, "%m/%d/%Y").ok()?;
            Some(day.and_time(chrono::NaiveTime::MIN).and_utc().into())
        })?;
    Some(date.with_kind(radio_contracts::DateTimeKind::Utc))
}
