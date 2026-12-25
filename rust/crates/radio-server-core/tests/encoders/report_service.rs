//! Releves de diffusion : jointure avec la mediatheque, heure locale, CSV des societes d'auteurs, CSV et XML generiques.

use chrono::TimeDelta;
use radio_contracts::{AsRunExportFormat, DateTime, ItemKind};
use radio_server_core::reporting::ReportService;
use radio_server_data::{AsRunEntry, MediaItem, Station};
use roxmltree::{Document, Node};

use crate::common::{TestDatabase, item};

fn t0() -> DateTime {
    DateTime::utc(2026, 9, 21, 10, 0, 0)
}

fn day_after() -> DateTime {
    t0() + TimeDelta::days(1)
}

struct Bench {
    _base: TestDatabase,
    station: i32,
    service: ReportService,
}

impl Bench {
    async fn new() -> Self {
        let base = TestDatabase::new().await;
        let mut db = base.db.context();
        let mut radio = Station {
            code: "RADIO".into(),
            name: "Ma radio".into(),
            time_zone: "Europe/Paris".into(),
            ..Default::default()
        };
        db.add(&mut radio).await.unwrap();
        let station = radio.id;
        let mut a = MediaItem {
            author: Some("Angèle Van Laeken".into()),
            composer: Some("Angèle Van Laeken; Tristan Salvati".into()),
            publisher: Some("Angèle VL Records".into()),
            label: Some("Universal".into()),
            isrc: Some("BEUM72000123".into()),
            duration_ms: 203_000,
            ..item(station, "Angèle", "Bruxelles je t'aime", "/m/a.flac")
        };
        let mut b = MediaItem {
            duration_ms: 207_000,
            ..item(station, "Stromae", "Alors on danse; remix", "/m/b.flac")
        };
        let mut jingle = MediaItem {
            kind: ItemKind::Jingle,
            duration_ms: 8000,
            ..item(station, "", "Jingle", "/j/1.wav")
        };
        for media in [&mut a, &mut b, &mut jingle] {
            db.add(media).await.unwrap();
        }
        let hours = TimeDelta::hours;
        for (key, media, after, played_ms) in [
            (1, Some(&jingle), TimeDelta::zero(), 8000),
            (2, Some(&a), TimeDelta::seconds(8), 200_000),
            (3, Some(&b), TimeDelta::seconds(208), 150_000),
            (4, Some(&a), hours(3), 203_000),
            (5, None, hours(4), 100_000),
            (6, Some(&a), hours(48), 203_000),
        ] {
            let mut row = AsRunEntry {
                station_id: station,
                media_item_id: media.map(|m| m.id),
                kind: media.map_or(ItemKind::Music, |m| m.kind),
                title: media.map_or("Hors médiathèque", |m| &m.title).to_owned(),
                artist: media.map_or("Inconnu", |m| &m.artist).to_owned(),
                started_at_utc: t0() + after,
                played_ms,
                client_key: key.to_string(),
                holder_name: if key == 4 { "studio" } else { "srv" }.into(),
                ..Default::default()
            };
            match key {
                2 => (row.listeners_start, row.listeners_end) = (Some(120), Some(118)),
                3 => row.note = Some("coupe".into()),
                4 => row.source = "client".into(),
                _ => {}
            }
            db.add(&mut row).await.unwrap();
        }
        drop(db);
        let service = ReportService::new(&base.db);
        Bench {
            _base: base,
            station,
            service,
        }
    }

    async fn export(&self, format: AsRunExportFormat) -> String {
        self.service.export(self.station, t0(), day_after(), format, "RADIO").await.unwrap()
    }
}

#[tokio::test]
async fn query_joins_the_library_converts_to_local_time_and_summary_counts_missing_rights_data() {
    let b = Bench::new().await;
    let (zone, lines) = b.service.query(b.station, t0(), day_after(), None).await.unwrap();
    assert_eq!(zone.name(), "Europe/Paris");
    assert_eq!(lines.len(), 5, "la ligne a J+2 est hors periode");
    let expected = t0() + TimeDelta::seconds(8) + TimeDelta::hours(2);
    assert_eq!(lines[1].started_at_local.naive(), expected.naive(), "Paris = UTC+2 en septembre");
    assert!(lines[1].composer.as_deref().unwrap().contains("Salvati"));
    assert_eq!(lines[1].isrc.as_deref(), Some("BEUM72000123"));
    assert_eq!(lines[2].author, None, "Stromae sans donnees de droits");
    assert_eq!(lines[4].title, "Hors médiathèque");
    assert_eq!(lines[4].duration_ms, 100_000, "sans media : la duree jouee sert de duree");

    let s = b.service.summary(b.station, t0(), day_after()).await.unwrap();
    assert_eq!((s.entries, s.music_entries, s.by_kind[&ItemKind::Jingle]), (5, 4, 1));
    assert_eq!(s.music_ms, 200_000 + 150_000 + 203_000 + 100_000);
    let top = &s.top_titles[0];
    assert_eq!(
        (top.artist.as_str(), top.title.as_str(), top.plays),
        ("Angèle", "Bruxelles je t'aime", 2)
    );
    assert_eq!(s.missing_rights_data, 2, "Stromae et l'inconnu n'ont ni auteur ni ISRC");
}

#[tokio::test]
async fn sacem_export_is_music_only_semicolon_csv_with_bom_local_dates_and_quoted_fields() {
    let b = Bench::new().await;
    let csv = b.export(AsRunExportFormat::Sacem).await;
    let header = "\u{feff}Date;Heure;Titre;Interprete;Auteur;Compositeur;Editeur;Duree;ISRC;Label\r\n";
    let rows: Vec<_> = csv.strip_prefix(header).unwrap().split_terminator("\r\n").collect();
    assert_eq!(rows.len(), 4, "4 titres musicaux, pas le jingle");
    assert_eq!(
        rows[0],
        "21/09/2026;12:00:08;Bruxelles je t'aime;Angèle;Angèle Van Laeken;\"Angèle Van Laeken; Tristan Salvati\";Angèle VL Records;00:03:20;BEUM72000123;Universal"
    );
    assert!(rows[1].starts_with("21/09/2026;12:03:28;\"Alors on danse; remix\";Stromae;;;;00:02:30;;"));
    let sabam = b.export(AsRunExportFormat::Sabam).await;
    assert!(sabam.contains("Uitvoerder/Interprete") && sabam.contains(";200;") && sabam.contains(";RADIO\r\n"));
    let suisa = b.export(AsRunExportFormat::Suisa).await;
    assert!(suisa.contains("Sendedatum;") && suisa.contains("21.09.2026;12:00:08"));
}

#[tokio::test]
async fn generic_csv_and_xml_carry_every_kind_and_the_xml_is_well_formed() {
    let b = Bench::new().await;
    let csv = b.export(AsRunExportFormat::Csv).await;
    assert_eq!(csv.split_terminator("\r\n").count(), 6, "en-tete + 5 lignes dont le jingle");
    assert!(csv.contains(";Jingle;") && csv.contains(";coupe;;\r\n"));
    assert!(
        csv.contains("AuditeursDebut;AuditeursFin") && csv.contains(";120;118\r\n"),
        "auditeurs au debut et a la fin (ADR-0031)"
    );
    let xml = b.export(AsRunExportFormat::Xml).await;
    let doc = Document::parse(xml.trim_start_matches('\u{feff}')).unwrap();
    let root = doc.root_element();
    assert_eq!((root.tag_name().name(), root.attribute("station")), ("asrun", Some("RADIO")));
    let entries: Vec<_> = root.children().filter(|n| n.has_tag_name("entry")).collect();
    assert_eq!(entries.len(), 5);
    let text = |entry: &Node<'_, '_>, name: &str| {
        let child = entry.children().find(|n| n.has_tag_name(name))?;
        Some(child.text().unwrap_or_default().to_owned())
    };
    let heard = entries.iter().find(|e| text(e, "listenersStart").is_some()).unwrap();
    assert_eq!(text(heard, "listenersEnd").as_deref(), Some("118"));
    let known = entries.iter().find(|e| text(e, "isrc").is_some()).unwrap();
    assert!(text(known, "composer").unwrap().contains("Salvati"));
    let day = |y, m, d| DateTime::utc(y, m, d, 0, 0, 0);
    let name = ReportService::file_name_for("RADIO", AsRunExportFormat::Sacem, day(2026, 9, 1), day(2026, 10, 1));
    assert_eq!(name, "RADIO-sacem-20260901-20260930.csv");
}

/// Correctif Rust : un caractere de controle dans un titre (etiquette de fichier abimee) empechait tout le releve XML.
#[tokio::test]
async fn a_control_character_in_a_title_does_not_prevent_the_xml_export() {
    let b = Bench::new().await;
    let (zone, mut lines) = b.service.query(b.station, t0(), day_after(), None).await.unwrap();
    lines[0].title = "Avant\u{1}Après\u{fffe}".into();
    let xml = ReportService::render(&lines, AsRunExportFormat::Xml, "RADIO", t0(), day_after(), zone);
    let doc = Document::parse(xml.trim_start_matches('\u{feff}')).unwrap();
    let title = doc.descendants().find(|n| n.has_tag_name("title")).unwrap();
    assert_eq!(title.text(), Some("AvantAprès"));
}
