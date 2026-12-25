use std::io;
use std::path::{Component, Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use radio_audio::TimeSpan;
use radio_contracts::time::TICKS_PER_SECOND;
use radio_contracts::{ArgumentError, DateTime, DateTimeKind};

/// `ex.Message` d'une erreur du systeme : le texte du systeme seul, sans le « (os error N) » de Rust.
pub(crate) fn io_message(error: &io::Error) -> String {
    let text = error.to_string();
    match error.raw_os_error() {
        Some(code) => text.strip_suffix(&format!(" (os error {code})")).map(str::to_owned).unwrap_or(text),
        None => text,
    }
}

/// Texte d'une erreur de resolution, sans le prefixe de Rust. .NET ne distingue pas un nom inconnu d'un nom sans adresse.
pub(crate) fn lookup_message(text: &str) -> Option<&str> {
    let detail = text.strip_prefix("failed to lookup address information: ")?;
    Some(match detail {
        "No address associated with hostname" => "Name or service not known",
        _ => detail,
    })
}

/// `Convert.FromBase64String` : espaces et fins de ligne sautes, remplissage obligatoire.
pub(crate) fn convert_from_base64(text: &str) -> Option<Vec<u8>> {
    let compact: String = text.chars().filter(|c| !matches!(c, ' ' | '\t' | '\r' | '\n')).collect();
    STANDARD.decode(compact).ok()
}

/// `File.ReadAllText`.
pub(crate) fn read_text(path: &Path) -> io::Result<String> {
    Ok(decode_text(&std::fs::read(path)?))
}

/// Texte UTF-8, ou UTF-16 annonce par sa marque ; la marque est retiree.
pub(crate) fn decode_text(bytes: &[u8]) -> String {
    let wide = |bytes: &[u8], read: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = bytes.as_chunks().0.iter().map(|unit| read(*unit)).collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        [0xFF, 0xFE, rest @ ..] => wide(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => wide(rest, u16::from_be_bytes),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// `ex.Message` d'une operation sur un fichier ou un dossier, chemin compris, comme .NET sous Linux.
pub(crate) fn file_message(path: &Path, error: &io::Error) -> String {
    let path = path.display();
    match error.kind() {
        io::ErrorKind::NotFound => format!("Could not find a part of the path '{path}'."),
        io::ErrorKind::AlreadyExists => format!("The file '{path}' already exists."),
        // Ouvrir un dossier comme un fichier : .NET parle d'un refus.
        io::ErrorKind::PermissionDenied | io::ErrorKind::IsADirectory => format!("Access to the path '{path}' is denied."),
        io::ErrorKind::InvalidFilename => format!("The path '{path}' is too long, or a component of the specified path is too long."),
        _ => format!("{} : '{path}'", io_message(error)),
    }
}

/// Pose le message de [`file_message`] sur l'erreur d'une operation.
pub(crate) fn with_path<T>(path: &Path, result: io::Result<T>) -> io::Result<T> {
    result.map_err(|e| io::Error::new(e.kind(), file_message(path, &e)))
}

/// `File.GetLastWriteTimeUtc` d'un fichier present.
pub(crate) fn modified_utc(path: &Path) -> io::Result<DateTime> {
    // 1er janvier 1970, en ticks.
    const EPOCH: i64 = 621_355_968_000_000_000;
    let modified = std::fs::metadata(path)?.modified()?;
    let ticks = |d: std::time::Duration| (d.as_nanos() / 100) as i64;
    let since = match modified.duration_since(std::time::UNIX_EPOCH) {
        Ok(after) => ticks(after),
        Err(before) => -ticks(before.duration()),
    };
    Ok(DateTime::from_ticks(EPOCH + since, DateTimeKind::Utc))
}

/// `Path.GetFullPath` : absolu, sans « . » ni « .. » ; les liens ne sont pas suivis.
pub(crate) fn full_path(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    let mut full = PathBuf::new();
    for part in absolute.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                full.pop();
            }
            part => full.push(part),
        }
    }
    full
}

/// Un chemin en texte, comme .NET les garde ; ce qui n'est pas de l'UTF-8 est remplace.
pub(crate) fn full_text_path(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn file_name(path: &str) -> &str {
    path.rsplit(std::path::is_separator).next().unwrap_or_default()
}

/// `Path.GetExtension` : du dernier point du nom a sa fin, point compris ; vide sans point ou si le nom finit par un point.
pub(crate) fn extension(path: &str) -> &str {
    let name = file_name(path);
    name.rfind('.')
        .map(|dot| &name[dot..])
        .filter(|ext| ext.len() > 1)
        .unwrap_or_default()
}

/// `Path.GetFileNameWithoutExtension`.
pub(crate) fn file_stem(path: &str) -> &str {
    let name = file_name(path);
    name.rfind('.').map_or(name, |dot| &name[..dot])
}

/// Forme « O » d'un instant UTC : toujours sept decimales.
pub(crate) fn round_trip(utc: DateTime) -> String {
    let ticks = utc.ticks().rem_euclid(TICKS_PER_SECOND);
    format!("{}.{ticks:07}Z", utc.naive().format("%Y-%m-%dT%H:%M:%S"))
}

/// Hexadecimal en minuscules.
pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// `string.Replace` sans tenir compte de la casse (ASCII, assez pour un nom d'hote).
pub(crate) fn replace_ignore_case(text: &str, old: &str, new: &str) -> String {
    if old.is_empty() {
        return text.to_owned();
    }
    let lower = text.to_ascii_lowercase();
    let old = old.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    for (at, found) in lower.match_indices(&old) {
        out.push_str(&text[from..at]);
        out.push_str(new);
        from = at + found.len();
    }
    out + &text[from..]
}

/// Un attribut XML ecrit comme `XDocument`. Refuse un caractere interdit en XML.
pub(crate) fn xml_attribute(out: &mut String, name: &str, value: &str) -> Result<(), ArgumentError> {
    out.push(' ');
    out.push_str(name);
    out.push_str("=\"");
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' => out.push_str("&#x9;"),
            '\n' => out.push_str("&#xA;"),
            '\r' => out.push_str("&#xD;"),
            '\0'..='\x1F' | '\u{FFFE}' | '\u{FFFF}' => {
                let shown = if c == '\0' { '.' } else { c };
                let code = u32::from(c);
                return Err(ArgumentError(format!(
                    "'{shown}', hexadecimal value 0x{code:02X}, is an invalid character."
                )));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    Ok(())
}

/// Une duree au format « mm:ss » de .NET : sans les heures ni le signe.
pub(crate) fn minutes_seconds(span: TimeSpan) -> String {
    let seconds = span.ticks().unsigned_abs() / TICKS_PER_SECOND.unsigned_abs();
    format!("{:02}:{:02}", seconds / 60 % 60, seconds % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_without_address_reads_like_an_unknown_name() {
        let lookup = |detail: &str| lookup_message(&format!("failed to lookup address information: {detail}")).map(str::to_owned);
        let unknown = Some("Name or service not known".to_owned());
        assert_eq!(lookup("No address associated with hostname"), unknown);
        assert_eq!(lookup("Name or service not known"), unknown);
        assert_eq!(
            lookup("Temporary failure in name resolution").as_deref(),
            Some("Temporary failure in name resolution")
        );
        assert_eq!(lookup_message("Connection refused"), None);
    }
}
