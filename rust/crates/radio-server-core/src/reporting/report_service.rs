//! Porte de `Reporting/ReportService.cs`.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::fmt::Write;

use indexmap::IndexMap;
use radio_contracts::time::TICKS_PER_SECOND;
use radio_contracts::{AsRunExportFormat, AsRunReportLineDto, DateTime, ItemKind, ReportSummaryDto, TimeZone, TopArtistDto, TopTitleDto};
use radio_server_data::{AsRunEntry, MediaItem, RadioDb, Station, list, normalize_search_text, params};

use crate::error::{CoreError, Result};
use crate::grid_time::find_time_zone;

/// Journal de diffusion (as-run) enrichi de la mediatheque et exporte pour les societes de droits d'auteur. Les formats SACEM / SABAM / SUISA sont des CSV
/// a colonnes fixes (point-virgule, UTF-8 avec BOM, dates locales de la station) documentes dans docs/reporting.md ; les colonnes manquantes (auteur,
/// compositeur, ISRC) sont laissees vides et comptees dans le resume (`missing_rights_data`) pour que l'exploitant complete la mediatheque.
#[derive(Clone)]
pub struct ReportService {
    db: RadioDb,
}

/// Fiches lues en une requete.
const CHUNK: usize = 1000;

impl ReportService {
    pub fn new(db: &RadioDb) -> Self {
        ReportService { db: db.clone() }
    }

    /// Les diffusions d'une periode (fin exclue), et le fuseau de la station. `kinds` : `None` = toutes.
    pub async fn query(
        &self,
        station_id: i32,
        from_utc: DateTime,
        to_utc: DateTime,
        kinds: Option<&[ItemKind]>,
    ) -> Result<(TimeZone, Vec<AsRunReportLineDto>)> {
        let mut db = self.db.context();
        let station = db.query::<Station>().filter("`Id` = ?", params![station_id]).first().await?;
        let station = station.ok_or_else(|| CoreError::argument(format!("Station #{station_id} inconnue")))?;
        let zone = find_time_zone(Some(&station.time_zone));
        let mut rows = db
            .query::<AsRunEntry>()
            .filter(
                "`StationId` = ? AND `StartedAtUtc` >= ? AND `StartedAtUtc` < ?",
                params![station_id, from_utc, to_utc],
            )
            .order_by("`StartedAtUtc`")
            .to_list()
            .await?;
        rows.retain(|r| kinds.is_none_or(|kinds| kinds.contains(&r.kind)));
        let ids: std::collections::BTreeSet<i64> = rows.iter().filter_map(|r| r.media_item_id).collect();
        let ids: Vec<i64> = ids.into_iter().collect();
        let mut items: HashMap<i64, MediaItem> = HashMap::new();
        for chunk in ids.chunks(CHUNK) {
            let found = db.query::<MediaItem>().filter("`Id` IN ?", params![list(chunk)]).to_list().await?;
            items.extend(found.into_iter().map(|m| (m.id, m)));
        }
        let lines = rows.into_iter().map(|a| {
            let item = a.media_item_id.and_then(|id| items.get(&id));
            line(a, item, zone)
        });
        Ok((zone, lines.collect()))
    }

    pub async fn summary(&self, station_id: i32, from_utc: DateTime, to_utc: DateTime) -> Result<ReportSummaryDto> {
        let (_, lines) = self.query(station_id, from_utc, to_utc, None).await?;
        let music: Vec<&AsRunReportLineDto> = lines.iter().filter(|l| l.kind == ItemKind::Music).collect();
        let mut by_kind: IndexMap<ItemKind, i32> = IndexMap::new();
        for l in &lines {
            *by_kind.entry(l.kind).or_default() += 1;
        }
        let total = |lines: &mut dyn Iterator<Item = &AsRunReportLineDto>| lines.map(|l| i64::from(l.played_ms)).sum();
        let missing = |l: &&&AsRunReportLineDto| {
            [&l.author, &l.composer, &l.isrc]
                .iter()
                .any(|v| v.as_deref().unwrap_or_default().is_empty())
        };
        let top_titles = top(music.iter().map(|l| (l.artist.as_str(), l.title.as_str())), |key| key.0);
        let top_artists = top(music.iter().map(|l| l.artist.as_str()), |artist| artist);
        Ok(ReportSummaryDto {
            from_utc,
            to_utc,
            entries: lines.len() as i32,
            music_entries: music.len() as i32,
            music_ms: total(&mut music.iter().copied()),
            total_ms: total(&mut lines.iter()),
            by_kind,
            top_titles: top_titles
                .into_iter()
                .map(|((artist, title), plays)| TopTitleDto {
                    artist: artist.to_owned(),
                    title: title.to_owned(),
                    plays,
                })
                .collect(),
            top_artists: top_artists
                .into_iter()
                .map(|(artist, plays)| TopArtistDto {
                    artist: artist.to_owned(),
                    plays,
                })
                .collect(),
            missing_rights_data: music.iter().filter(missing).count() as i32,
        })
    }

    pub async fn export(
        &self,
        station_id: i32,
        from_utc: DateTime,
        to_utc: DateTime,
        format: AsRunExportFormat,
        station_code: &str,
    ) -> Result<String> {
        // Les releves de droits ne portent que la musique ; le CSV et le XML generiques portent tout.
        let rights = matches!(
            format,
            AsRunExportFormat::Sacem | AsRunExportFormat::Sabam | AsRunExportFormat::Suisa
        );
        let kinds: Option<&[ItemKind]> = if rights { Some(&[ItemKind::Music]) } else { None };
        let (zone, lines) = self.query(station_id, from_utc, to_utc, kinds).await?;
        Ok(Self::render(&lines, format, station_code, from_utc, to_utc, zone))
    }

    /// Rendu pur (testable sans base).
    pub fn render(
        lines: &[AsRunReportLineDto],
        format: AsRunExportFormat,
        station_code: &str,
        from_utc: DateTime,
        to_utc: DateTime,
        zone: TimeZone,
    ) -> String {
        let text = |value: &Option<String>| value.clone().unwrap_or_default();
        let at = |value: DateTime, format: &str| value.naive().format(format).to_string();
        match format {
            AsRunExportFormat::Xml => xml(lines, station_code, from_utc, to_utc, zone),
            AsRunExportFormat::Sacem => csv(
                lines,
                "Date;Heure;Titre;Interprete;Auteur;Compositeur;Editeur;Duree;ISRC;Label",
                |l| {
                    vec![
                        at(l.started_at_local, "%d/%m/%Y"),
                        at(l.started_at_local, "%H:%M:%S"),
                        l.title.clone(),
                        l.artist.clone(),
                        text(&l.author),
                        text(&l.composer),
                        text(&l.publisher),
                        Self::hms(l.played_ms),
                        text(&l.isrc),
                        text(&l.label),
                    ]
                },
            ),
            AsRunExportFormat::Sabam => csv(
                lines,
                "Datum/Date;Uur/Heure;Titel/Titre;Uitvoerder/Interprete;Auteur;Componist/Compositeur;Uitgever/Editeur;Duur/Duree (s);ISRC;Label;Radio",
                |l| {
                    vec![
                        at(l.started_at_local, "%Y-%m-%d"),
                        at(l.started_at_local, "%H:%M:%S"),
                        l.title.clone(),
                        l.artist.clone(),
                        text(&l.author),
                        text(&l.composer),
                        text(&l.publisher),
                        (l.played_ms.wrapping_add(500) / 1000).to_string(),
                        text(&l.isrc),
                        text(&l.label),
                        station_code.to_owned(),
                    ]
                },
            ),
            AsRunExportFormat::Suisa => csv(
                lines,
                "Sendedatum;Sendezeit;Titel;Interpret;Autor;Komponist;Verlag;Dauer;ISRC;Label;Sender",
                |l| {
                    vec![
                        at(l.started_at_local, "%d.%m.%Y"),
                        at(l.started_at_local, "%H:%M:%S"),
                        l.title.clone(),
                        l.artist.clone(),
                        text(&l.author),
                        text(&l.composer),
                        text(&l.publisher),
                        Self::hms(l.played_ms),
                        text(&l.isrc),
                        text(&l.label),
                        station_code.to_owned(),
                    ]
                },
            ),
            _ => csv(
                lines,
                "DebutUTC;DebutLocal;Type;Titre;Artiste;Auteur;Compositeur;Editeur;Label;ISRC;DureeJouee;DureeElement;Source;Note;AuditeursDebut;AuditeursFin",
                |l| {
                    let count = |value: Option<i32>| value.map(|v| v.to_string()).unwrap_or_default();
                    vec![
                        at(l.started_at_utc, "%Y-%m-%d %H:%M:%S"),
                        at(l.started_at_local, "%Y-%m-%d %H:%M:%S"),
                        kind_name(l.kind),
                        l.title.clone(),
                        l.artist.clone(),
                        text(&l.author),
                        text(&l.composer),
                        text(&l.publisher),
                        text(&l.label),
                        text(&l.isrc),
                        Self::hms(l.played_ms),
                        Self::hms(l.duration_ms),
                        l.source.clone(),
                        text(&l.note),
                        count(l.listeners_start),
                        count(l.listeners_end),
                    ]
                },
            ),
        }
    }

    pub fn hms(ms: i32) -> String {
        let seconds = ms.max(0) / 1000;
        format!("{:02}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
    }

    /// Nom de fichier conventionnel : `<station>-<format>-<aaaammjj>-<aaaammjj>.csv|xml`
    pub fn file_name_for(station_code: &str, format: AsRunExportFormat, from_local: DateTime, to_local: DateTime) -> String {
        let name = format.name().map_or_else(|| format.value().to_string(), str::to_ascii_lowercase);
        let last = DateTime::from_ticks(to_local.ticks() - TICKS_PER_SECOND, to_local.kind());
        let extension = if format == AsRunExportFormat::Xml { "xml" } else { "csv" };
        format!(
            "{station_code}-{name}-{}-{}.{extension}",
            from_local.naive().format("%Y%m%d"),
            last.naive().format("%Y%m%d")
        )
    }
}

fn line(a: AsRunEntry, item: Option<&MediaItem>, zone: TimeZone) -> AsRunReportLineDto {
    // Element supprime de la mediatheque (complement ADR-0035 du 2026-11-07) : titre et artiste viennent toujours de l'as-run, les droits de la copie faite
    // a la suppression.
    let right = |of_item: fn(&MediaItem) -> &Option<String>, kept: Option<String>| item.and_then(|m| of_item(m).clone()).or(kept);
    AsRunReportLineDto {
        started_at_utc: a.started_at_utc,
        started_at_local: a.started_at_utc.in_zone(zone),
        kind: a.kind,
        title: a.title,
        artist: a.artist,
        author: right(|m| &m.author, a.author),
        composer: right(|m| &m.composer, a.composer),
        publisher: right(|m| &m.publisher, a.publisher),
        label: right(|m| &m.label, a.label),
        isrc: right(|m| &m.isrc, a.isrc),
        played_ms: a.played_ms,
        duration_ms: item.map(|m| m.duration_ms).or(a.item_duration_ms).unwrap_or(a.played_ms),
        source: a.source,
        note: a.note,
        listeners_start: a.listeners_start,
        listeners_end: a.listeners_end,
    }
}

/// Les 20 cles les plus diffusees ; a egalite, dans l'ordre alphabetique de l'artiste, sans tenir compte des accents ni de la casse.
fn top<'l, K: Copy + Eq + std::hash::Hash>(keys: impl Iterator<Item = K>, artist: impl Fn(K) -> &'l str) -> Vec<(K, i32)> {
    let mut plays: IndexMap<K, i32> = IndexMap::new();
    for key in keys {
        *plays.entry(key).or_default() += 1;
    }
    let mut ranked: Vec<(K, i32)> = plays.into_iter().collect();
    ranked.sort_by_cached_key(|(key, plays)| (Reverse(*plays), normalize_search_text(&[Some(artist(*key))])));
    ranked.truncate(20);
    ranked
}

fn kind_name(kind: ItemKind) -> String {
    kind.name().map_or_else(|| kind.value().to_string(), str::to_owned)
}

fn csv(lines: &[AsRunReportLineDto], header: &str, row: impl Fn(&AsRunReportLineDto) -> Vec<String>) -> String {
    let mut out = String::from('\u{FEFF}'); // BOM : Excel FR ouvre l'UTF-8 correctement
    out.push_str(header);
    out.push_str("\r\n");
    for l in lines {
        let cells: Vec<String> = row(l).into_iter().map(quote).collect();
        out.push_str(&cells.join(";"));
        out.push_str("\r\n");
    }
    out
}

fn quote(cell: String) -> String {
    if cell.contains([';', '"', '\n', '\r']) {
        format!("\"{}\"", cell.replace('"', "\"\""))
    } else {
        cell
    }
}

// ------------------------------------------------------------------ XML, ecrit comme le fait XDocument.ToString

fn xml(lines: &[AsRunReportLineDto], station_code: &str, from_utc: DateTime, to_utc: DateTime, zone: TimeZone) -> String {
    let utc = |value: DateTime| value.naive().format("%Y-%m-%d %H:%M:%SZ").to_string();
    let mut out = format!(
        r#"<asrun version="1" station="{}" fromUtc="{}" toUtc="{}" timeZone="{}""#,
        attribute(station_code),
        utc(from_utc),
        utc(to_utc),
        zone.name()
    );
    if lines.is_empty() {
        return out + " />";
    }
    out.push('>');
    for l in lines {
        write!(
            out,
            "\n  <entry startedUtc=\"{}\" startedLocal=\"{}\" kind=\"{}\">",
            utc(l.started_at_utc),
            l.started_at_local.naive().format("%Y-%m-%dT%H:%M:%S"),
            kind_name(l.kind)
        )
        .expect("texte");
        let mut element = |name: &str, value: &str| write!(out, "\n    <{name}>{}</{name}>", content(value)).expect("texte");
        element("title", &l.title);
        element("artist", &l.artist);
        let rights = [
            ("author", &l.author),
            ("composer", &l.composer),
            ("publisher", &l.publisher),
            ("label", &l.label),
            ("isrc", &l.isrc),
        ];
        for (name, value) in rights {
            if let Some(value) = value {
                element(name, value);
            }
        }
        element("playedMs", &l.played_ms.to_string());
        element("durationMs", &l.duration_ms.to_string());
        element("source", &l.source);
        if let Some(note) = &l.note {
            element("note", note);
        }
        for (name, value) in [("listenersStart", l.listeners_start), ("listenersEnd", l.listeners_end)] {
            if let Some(value) = value {
                element(name, &value.to_string());
            }
        }
        out.push_str("\n  </entry>");
    }
    out + "\n</asrun>"
}

/// Caracteres que XML 1.0 admet. Un tag de fichier en porte parfois d'autres : la version C# refusait alors tout l'export, ils sont retires ici.
fn allowed(c: &char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | ' '..='\u{FFFD}' | '\u{10000}'..)
}

fn content(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.replace("\r\n", "\n").chars().filter(allowed) {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\r' => out.push('\n'),
            c => out.push(c),
        }
    }
    out
}

fn attribute(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars().filter(allowed) {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' => out.push_str("&#x9;"),
            '\n' => out.push_str("&#xA;"),
            '\r' => out.push_str("&#xD;"),
            c => out.push(c),
        }
    }
    out
}
