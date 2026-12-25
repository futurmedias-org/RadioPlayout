//! Porte de `LogHourExchange.cs` : import et export d'une heure de log. XML Radio (version 1, reimportable sans perte utile) et M3U etendu (chemins et titres, pour
//! echanger avec un autre logiciel). Pur : aucune base.

use std::fmt::Write as _;

use radio_automation::EntryTiming;
use radio_contracts::{ArgumentError, DateTime, ItemKind, LogEntryDto, LogHourDto, text};

use crate::support::{file_stem, round_trip};

pub const XML_VERSION: i32 = 1;

/// Ligne lue d'un fichier importe ; les heures fixes sont relatives au debut de l'heure cible (portable d'un jour a l'autre).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedEntry {
    pub media_item_id: Option<i64>,
    pub kind: ItemKind,
    pub title: String,
    pub artist: String,
    pub file_path: String,
    pub duration_ms: i32,
    pub timing: EntryTiming,
    pub offset_ms: i32,
    pub source_label: Option<String>,
}

pub fn export(hour: &LogHourDto, format: &str) -> Result<String, ArgumentError> {
    if text::eq_ignore_case(format, "m3u") {
        Ok(to_m3u(hour))
    } else if text::eq_ignore_case(format, "xml") {
        to_xml(hour)
    } else {
        Err(ArgumentError(format!("Format d'export inconnu : {format} (xml ou m3u)")))
    }
}

fn entries(hour: &LogHourDto) -> Vec<&LogEntryDto> {
    let mut entries: Vec<&LogEntryDto> = hour.entries.iter().collect();
    entries.sort_by_key(|e| e.position);
    entries
}

/// Ecart de l'heure fixe ou souple d'une ligne au debut de son heure.
fn offset_ms(e: &LogEntryDto, hour: &LogHourDto) -> Option<i64> {
    e.fixed_time_utc
        .filter(|_| e.timing != 0)
        .map(|f| (f - hour.hour_start_utc).num_milliseconds())
}

pub fn to_xml(hour: &LogHourDto) -> Result<String, ArgumentError> {
    let mut xml = String::from("<LogHour");
    let version = XML_VERSION.to_string();
    let station = hour.station_id.to_string();
    let start = round_trip(hour.hour_start_utc);
    let start = start.trim_end_matches('Z').to_owned(); // telle que lue en base, sans fuseau
    let list = hour.log_list_id.to_string();
    for (name, value) in [
        ("version", &version),
        ("stationId", &station),
        ("hourStartUtc", &start),
        ("logListId", &list),
    ] {
        attribute(&mut xml, name, value)?;
    }
    if let Some(clock) = &hour.clock_name {
        attribute(&mut xml, "clock", clock)?;
    }
    let entries = entries(hour);
    if entries.is_empty() {
        xml.push_str(" />");
        return Ok(xml);
    }
    xml.push('>');
    for e in entries {
        xml.push_str("\n  <Entry");
        attribute(&mut xml, "kind", &e.kind.to_string())?;
        attribute(&mut xml, "title", &e.title)?;
        attribute(&mut xml, "artist", &e.artist)?;
        attribute(&mut xml, "filePath", &e.file_path)?;
        attribute(&mut xml, "durationMs", &e.duration_ms.to_string())?;
        attribute(&mut xml, "timing", &EntryTiming::from_value(e.timing).to_string())?;
        if let Some(id) = e.media_item_id {
            attribute(&mut xml, "mediaItemId", &id.to_string())?;
        }
        if let Some(offset) = offset_ms(e, hour) {
            attribute(&mut xml, "offsetMs", &offset.to_string())?;
        }
        if let Some(source) = &e.source_label {
            attribute(&mut xml, "source", source)?;
        }
        if let Some(note) = &e.note {
            attribute(&mut xml, "note", note)?;
        }
        xml.push_str(" />");
    }
    xml.push_str("\n</LogHour>");
    Ok(xml)
}

/// Attribut echappe comme l'ecrit .NET ; un caractere que XML n'admet pas est refuse.
fn attribute(out: &mut String, name: &str, value: &str) -> Result<(), ArgumentError> {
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
                let shown = if c == '\0' { '.' } else { c }; // le C# ecrit un point pour le caractere nul
                return Err(ArgumentError(format!(
                    "'{shown}', hexadecimal value 0x{:02X}, is an invalid character.",
                    u32::from(c)
                )));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    Ok(())
}

pub fn to_m3u(hour: &LogHourDto) -> String {
    let mut m3u = format!(
        "#EXTM3U\n#PLAYLIST:{} UTC {}\n",
        hour.hour_start_utc.naive().format("%Y-%m-%d %H:%M"),
        hour.clock_name.as_deref().unwrap_or_default()
    );
    for e in entries(hour) {
        let label = if e.artist.is_empty() {
            e.title.clone()
        } else {
            format!("{} - {}", e.artist, e.title)
        };
        let _ = writeln!(m3u, "#EXTINF:{},{label}", e.duration_ms.max(0) / 1000);
        if let Some(offset) = offset_ms(e, hour) {
            let _ = writeln!(m3u, "#EXT-X-RADIO-TIMING:{},{offset}", EntryTiming::from_value(e.timing));
        }
        m3u.push_str(&e.file_path);
        m3u.push('\n');
    }
    m3u
}

/// Detecte le format (XML Radio ou M3U) et lit les lignes.
pub fn import(content: &str) -> Result<Vec<ImportedEntry>, ArgumentError> {
    let trimmed = content.trim_start_matches(['\u{FEFF}', ' ', '\t', '\r', '\n']);
    if trimmed.starts_with('<') {
        from_xml(trimmed)
    } else if starts_with(trimmed, "#EXTM3U") {
        Ok(from_m3u(trimmed))
    } else {
        Err(ArgumentError(
            "Fichier non reconnu : XML Radio (<LogHour>) ou M3U (#EXTM3U) attendu".into(),
        ))
    }
}

fn starts_with(line: &str, prefix: &str) -> bool {
    line.get(..prefix.len()).is_some_and(|head| text::eq_ignore_case(head, prefix))
}

pub fn from_xml(xml: &str) -> Result<Vec<ImportedEntry>, ArgumentError> {
    let options = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    let document = roxmltree::Document::parse_with_options(xml, options).map_err(|e| ArgumentError(e.to_string()))?;
    let root = document.root_element();
    let name = root.tag_name().name();
    if name != "LogHour" {
        return Err(ArgumentError(format!("Racine attendue : LogHour, trouvé : {name}")));
    }
    let version = number(root.attribute("version"))?.unwrap_or(1);
    if version > XML_VERSION {
        return Err(ArgumentError(format!("Version {version} non prise en charge (max {XML_VERSION})")));
    }
    let mut list = Vec::new();
    for x in root.children().filter(|x| x.has_tag_name("Entry")) {
        let text = |name: &str| x.attribute(name).unwrap_or_default().to_owned();
        list.push(ImportedEntry {
            media_item_id: number(x.attribute("mediaItemId"))?,
            kind: x
                .attribute("kind")
                .and_then(|k| ItemKind::parse(k.trim()))
                .unwrap_or(ItemKind::Other),
            title: text("title"),
            artist: text("artist"),
            file_path: text("filePath"),
            duration_ms: number(x.attribute("durationMs"))?.unwrap_or(0),
            timing: x.attribute("timing").and_then(|t| EntryTiming::parse(t.trim())).unwrap_or_default(),
            offset_ms: number(x.attribute("offsetMs"))?.unwrap_or(0),
            source_label: x.attribute("source").map(str::to_owned),
        });
    }
    Ok(list)
}

fn number<T: std::str::FromStr>(value: Option<&str>) -> Result<Option<T>, ArgumentError> {
    let read = |v: &str| {
        v.trim()
            .parse()
            .map_err(|_| ArgumentError(format!("The input string '{v}' was not in a correct format.")))
    };
    value.map(read).transpose()
}

pub fn from_m3u(content: &str) -> Vec<ImportedEntry> {
    /// Ce que les lignes « # » disent du fichier qui suit.
    #[derive(Default)]
    struct Pending {
        label: Option<(String, String)>,
        duration_ms: i32,
        timing: EntryTiming,
        offset_ms: i32,
    }
    let mut list = Vec::new();
    let mut next = Pending::default();
    for line in content.split('\n').map(str::trim).filter(|l| !l.is_empty()) {
        if starts_with(line, "#EXTINF:") {
            let (seconds, label) = line[8..].split_once(',').unwrap_or((&line[8..], ""));
            next.duration_ms = seconds
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|d| *d > 0.0)
                .map_or(0, |d| (d * 1000.0) as i32);
            let label = label.trim();
            next.label = Some(match label.find(" - ") {
                Some(dash) if dash > 0 => (label[..dash].trim().to_owned(), label[dash + 3..].trim().to_owned()),
                _ => (String::new(), label.to_owned()),
            });
        } else if starts_with(line, "#EXT-X-RADIO-TIMING:") {
            let mut parts = line[20..].split(',');
            if let Some(timing) = parts.next().and_then(|t| EntryTiming::parse(t.trim())) {
                next.timing = timing;
            }
            if let Some(offset) = parts.next().and_then(text::parse_int) {
                next.offset_ms = offset;
            }
        } else if !line.starts_with('#') {
            let Pending {
                label,
                duration_ms,
                timing,
                offset_ms,
            } = std::mem::take(&mut next);
            let (artist, title) = label.unwrap_or_else(|| (String::new(), file_stem(line).to_owned()));
            list.push(ImportedEntry {
                media_item_id: None,
                kind: ItemKind::Music,
                title,
                artist,
                file_path: line.to_owned(),
                duration_ms,
                timing,
                offset_ms,
                source_label: Some("m3u".into()),
            });
        }
    }
    list
}

/// Instant d'une heure fixe importee dans l'heure cible.
pub fn fixed_time(e: &ImportedEntry, hour_start_utc: DateTime) -> Option<DateTime> {
    (e.timing != EntryTiming::Normal).then(|| hour_start_utc.add_ms(e.offset_ms.into()))
}
