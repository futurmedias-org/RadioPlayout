//! Porte de `MairListImporterTests.cs` et du test d'import de `MairListMappingTests.cs` (ADR-0032). Les photographies de bases mAirList sont dans `mairlist-import.json`, lu
//! aussi par le programme de reference : les rapports et le contenu de toutes les tables sont ceux du C#.

use std::sync::LazyLock;

use radio_contracts::{ClockSlotKind, DateTime, ItemKind, week_masks};
use radio_server_core::CoreError;
use radio_server_core::migration::{
    InMemoryMairListSource, MairListImportOptions, MairListImportReport, MairListImporter, MairListMapping, MairListSnapshot, MlAssignment,
    MlAttribute, MlCampaign, MlCampaignEntry, MlConfig, MlCue, MlFolder, MlFolderConfig, MlItem, MlItemFolder, MlPlayLog, MlRestriction,
    MlStorage, MlSubplaylist, MlTemplate,
};
use radio_server_core::scheduling::SchedulingService;
use radio_server_data::{AsRunEntry, Category, EventRow, MediaItem, MediaItemCategory, RadioDb, ScanRoot, Station, params};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::common::{TempDir, TestDatabase, assert_golden, clean_now, dump, golden, sql};

static DATA: LazyLock<Value> = LazyLock::new(|| serde_json::from_str(include_str!("mairlist-import.json")).unwrap());

/// Les lignes d'une famille, chacune un tableau de valeurs dans l'ordre des champs.
fn rows<R: DeserializeOwned, T>(data: &Value, family: &str, build: impl Fn(R) -> T) -> Vec<T> {
    let rows = data[family].as_array().into_iter().flatten();
    rows.map(|row| build(serde_json::from_value(row.clone()).unwrap())).collect()
}

fn template((idx, name, xml): (i64, String, String)) -> MlTemplate {
    MlTemplate { idx, name, xml }
}

fn assignment((subplaylist, condition, weekday, hour, template): (i64, String, i32, i32, i64)) -> MlAssignment {
    MlAssignment {
        subplaylist,
        condition,
        weekday,
        hour,
        template,
    }
}

type ItemRow = (
    i64,
    String,
    String,
    String,
    Option<f64>,
    Option<f64>,
    Option<f64>,
    Option<String>,
    Option<i64>,
    Option<String>,
    Option<String>,
    Option<DateTime>,
);

fn snapshot(name: &str) -> MairListSnapshot {
    let d = &DATA[name];
    MairListSnapshot {
        folders: rows(d, "folders", |(idx, parent, name)| MlFolder { idx, parent, name }),
        storages: rows(d, "storages", |(idx, name, default_location)| MlStorage {
            idx,
            name,
            default_location,
        }),
        items: rows(d, "items", |r: ItemRow| MlItem {
            idx: r.0,
            title: r.1,
            artist: r.2,
            kind: r.3,
            duration: r.4,
            total_duration: r.5,
            amplification: r.6,
            comment: r.7,
            storage: r.8,
            filename: r.9,
            xml_data: r.10,
            created: r.11,
        }),
        item_folders: rows(d, "itemFolders", |(item, folder)| MlItemFolder { item, folder }),
        cues: rows(d, "cues", |(item, kind, value)| MlCue { item, kind, value }),
        attributes: rows(d, "attributes", |(item, name, value)| MlAttribute { item, name, value }),
        restrictions: rows(d, "restrictions", |(item, hours, not_before, not_after)| MlRestriction {
            item,
            hours,
            not_before,
            not_after,
        }),
        config: rows(d, "config", |(name, value)| MlConfig { name, value }),
        folder_config: rows(d, "folderConfig", |(folder, name, value)| MlFolderConfig { folder, name, value }),
        subplaylists: rows(d, "subplaylists", |(idx, name, target_duration_sec)| MlSubplaylist {
            idx,
            name,
            target_duration_sec,
        }),
        templates: rows(d, "templates", template),
        music_templates: rows(d, "musicTemplates", template),
        template_assignments: rows(d, "templateAssignments", assignment),
        music_template_assignments: rows(d, "musicTemplateAssignments", assignment),
        campaigns: rows(
            d,
            "campaigns",
            |(item, campaign, description, priority, not_before, not_after, enabled)| MlCampaign {
                item,
                campaign,
                description,
                priority,
                not_before,
                not_after,
                enabled,
            },
        ),
        campaign_entries: rows(d, "campaignEntries", |(item, campaign, weekday, hour, block)| MlCampaignEntry {
            item,
            campaign,
            weekday,
            hour,
            block,
        }),
    }
}

fn source(name: &str) -> InMemoryMairListSource {
    let log = rows(
        &DATA[name],
        "playLog",
        |(start_local, studio, item, unique_id, duration, start, stop)| MlPlayLog {
            start_local,
            studio,
            item,
            unique_id,
            duration,
            listeners_start: start,
            listeners_stop: stop,
        },
    );
    InMemoryMairListSource::new(snapshot(name), log)
}

async fn station(db: &RadioDb, code: &str) -> i32 {
    let mut station = Station {
        code: code.into(),
        name: code.into(),
        time_zone: "Europe/Paris".into(),
        ..Default::default()
    };
    db.context().add(&mut station).await.unwrap();
    station.id
}

struct Fixture {
    database: TestDatabase,
    root: TempDir,
    station: i32,
}

impl Fixture {
    async fn new() -> Self {
        let database = TestDatabase::new().await;
        let station = station(&database.db, "RADIO").await;
        let root = TempDir::new("mairlist");
        for (folder, file) in [("Musique", "Angele - Bruxelles.mp3"), ("Habillage", "jingle court.wav")] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
            root.write(&format!("{folder}/{file}"), [0; 10]);
        }
        Fixture { database, root, station }
    }

    fn db(&self) -> &RadioDb {
        &self.database.db
    }

    fn options(&self) -> MairListImportOptions {
        MairListImportOptions::new(self.station, self.root.text())
    }

    async fn import(&self, name: &str, options: &MairListImportOptions) -> MairListImportReport {
        self.import_snapshot(source(name), options).await
    }

    async fn import_snapshot(&self, source: InMemoryMairListSource, options: &MairListImportOptions) -> MairListImportReport {
        MairListImporter::new(self.db()).import(&source, options).await.unwrap()
    }

    async fn category(&self, code: &str) -> Category {
        let mut db = self.db().context();
        let category = db.query::<Category>().filter("`Code` = ?", params![code]).first().await.unwrap();
        category.unwrap_or_else(|| panic!("categorie {code}"))
    }

    async fn item(&self, title: &str) -> MediaItem {
        let mut db = self.db().context();
        let item = db.query::<MediaItem>().filter("`Title` = ?", params![title]).first().await.unwrap();
        item.unwrap_or_else(|| panic!("element {title}"))
    }

    /// Modifie une fiche a la main, et la laisse aussi dans d'autres categories.
    async fn edit(&self, item: &MediaItem, column: &str, value: i32, secondary: &[i32]) {
        let update = format!("UPDATE `MediaItems` SET `{column}` = {value} WHERE `Id` = {}", item.id);
        sql(self.db(), &update).await;
        for category_id in secondary {
            let mut link = MediaItemCategory {
                media_item_id: item.id,
                category_id: *category_id,
                ..Default::default()
            };
            self.db().context().add(&mut link).await.unwrap();
        }
    }

    async fn secondary(&self) -> Vec<i32> {
        let mut db = self.db().context();
        let links = db.query::<MediaItemCategory>().order_by("`CategoryId`").to_list().await.unwrap();
        links.iter().map(|l| l.category_id).collect()
    }
}

fn warned(report: &MairListImportReport, parts: &[&str]) -> bool {
    report.warnings.iter().any(|w| parts.iter().all(|p| w.contains(p)))
}

#[tokio::test]
async fn every_import_reports_and_writes_like_the_reference() {
    let database = TestDatabase::new().await;
    for code in DATA["stations"].as_array().unwrap() {
        station(&database.db, code.as_str().unwrap()).await;
    }
    let importer = MairListImporter::new(&database.db);
    let mut got = Vec::new();
    let mut add = |key: String, value: String| got.push((key, Some(value)));
    for (case, n) in DATA["cases"].as_array().unwrap().iter().zip(1..) {
        let o = &case["options"];
        let text = |key: &str| o[key].as_str().map(str::to_owned);
        let flag = |key: &str, fallback| o[key].as_bool().unwrap_or(fallback);
        let options = MairListImportOptions {
            source_prefix: text("prefix"),
            dry_run: flag("dryRun", false),
            import_as_run: flag("importAsRun", true),
            as_run_from_local: serde_json::from_value(o["asRunFrom"].clone()).unwrap(),
            check_files: flag("checkFiles", true),
            mapping: text("mapping").map(|m| MairListMapping::parse(&m, None).unwrap()),
            ..MairListImportOptions::new(case["station"].as_i64().unwrap() as i32, text("root").unwrap())
        };
        let done = match importer.import(&source(case["data"].as_str().unwrap()), &options).await {
            Ok(report) => {
                for (counter, count) in &report.counts {
                    add(format!("import {n} compte {counter}"), count.to_string());
                }
                for warning in report.warnings {
                    add(format!("import {n} avertissement"), warning);
                }
                for line in report.mapping {
                    add(format!("import {n} correspondance"), line);
                }
                if report.dry_run { "simulation".into() } else { "fait".into() }
            }
            Err(CoreError::Argument(text)) => format!("ERREUR {text}"),
            Err(error) => panic!("{error}"),
        };
        add(format!("import {n}"), done);
    }
    got.extend(dump(&database.db, clean_now).await);

    // Le texte de l'erreur XML est celui de la bibliotheque.
    let same_xml_error = |lines: Vec<(String, Option<String>)>| -> Vec<_> {
        let mask = |v: String| match v.split_once("XML illisible (") {
            Some((before, _)) => format!("{before}XML illisible (…)"),
            None => v,
        };
        lines.into_iter().map(|(k, v)| (k, v.map(mask))).collect()
    };
    assert_golden(&same_xml_error(golden("mairlist-import.txt")), &same_xml_error(got));
}

#[tokio::test]
async fn reimport_keeps_secondary_categories_and_drops_the_one_that_becomes_primary_again() {
    // L'import ne cree pas de categorie secondaire et ne les efface pas ; il retire seulement celle qui redevient la principale.
    let fixture = Fixture::new().await;
    fixture.import("radio", &fixture.options()).await;
    let (new, classics, hit) = (
        fixture.category("NOUVEAUTE").await.id,
        fixture.category("CLASSIQUES").await.id,
        fixture.category("HIT").await.id,
    );
    let item = fixture.item("Bruxelles").await;
    assert_eq!(item.category_id, Some(new));
    assert!(fixture.secondary().await.is_empty());
    // L'exploitant l'a range ailleurs et l'a laisse aussi dans NOUVEAUTE et HIT.
    fixture.edit(&item, "CategoryId", classics, &[new, hit]).await;

    fixture.import("radio", &fixture.options()).await;
    let item = fixture.item("Bruxelles").await;
    assert_eq!(
        item.category_id,
        Some(new),
        "la re-importation remet le dossier de rotation de mAirList"
    );
    assert_eq!(fixture.secondary().await, [hit], "jamais la principale en secondaire ; HIT reste");
}

#[tokio::test]
async fn reimport_drops_the_secondary_categories_that_the_nature_from_mairlist_no_longer_admits() {
    let fixture = Fixture::new().await;
    fixture.import("radio", &fixture.options()).await;
    let (jingles, hit) = (fixture.category("JINGLE_COURTS").await.id, fixture.category("HIT").await.id);
    // Fiche passee en jingle a la main et rangee aussi dans les jingles ; mAirList la redonne en musique.
    let item = fixture.item("Bruxelles").await;
    fixture.edit(&item, "Kind", ItemKind::Jingle.value(), &[jingles, hit]).await;

    let report = fixture.import("radio", &fixture.options()).await;
    assert_eq!(fixture.item("Bruxelles").await.kind, ItemKind::Music);
    assert_eq!(
        fixture.secondary().await,
        [hit],
        "une musique ne reste pas dans les jingles ; HIT reste"
    );
    assert_eq!(report.counts["categories secondaires retirees (nature)"], 1);
}

/// Le contenu exact des tables est dans la reference ; ici, ce qui depend des fichiers, et le sens de chaque famille.
#[tokio::test]
async fn full_import_maps_every_family_and_reruns_without_duplicates() {
    let fixture = Fixture::new().await;
    let report = fixture.import("radio", &fixture.options()).await;
    let expected = [
        ("CLASSIQUES", ItemKind::Music),
        ("CORBEILLE", ItemKind::Jingle),
        ("CORBEILLE_2", ItemKind::Ad),
        ("JINGLE_COURTS", ItemKind::Jingle),
        ("SWEEPERS", ItemKind::Sweeper),
        ("TOP_HORAIRE_AUTO", ItemKind::Id),
        ("SPOTS_COMBLAGE", ItemKind::Ad),
    ];
    for (code, kind) in expected {
        assert_eq!(fixture.category(code).await.kind, kind, "{code}");
    }
    assert_eq!(fixture.category("HIT").await.parent_id, Some(fixture.category("MUSIQUE").await.id));
    assert_eq!(report.counts["categories creees"], 13);
    assert_eq!(report.counts["elements en doublon de fichier"], 1);
    assert_eq!(report.counts["fichiers absents"], 2, "le titre et le spot");

    let a = fixture.item("Bruxelles").await;
    assert_eq!(a.file_path, format!("{}/Musique/Angele - Bruxelles.mp3", fixture.root.text()));
    assert_eq!((a.is_missing, a.file_size), (false, 10));
    // Premier dossier tire par la sequence JOURNEE, avant Classiques.
    assert_eq!(a.category_id, Some(fixture.category("NOUVEAUTE").await.id));
    let mask = a.week_mask.as_deref();
    assert!(week_masks::is_allowed(mask, 1, 3), "lundi 0-5 h chez mAirList : lundi chez nous");
    assert!(!week_masks::is_allowed(mask, 0, 3) && !week_masks::is_allowed(mask, 1, 12));
    let b = fixture.item("Absent").await;
    assert!(b.is_missing && b.file_path.ends_with("Musique/sub/Stromae - Absent.mp3"));
    assert_eq!(b.hook_in_ms, None, "extrait sans fin : paire abandonnee");
    let command = fixture.item("ECRAN").await;
    assert!(!command.is_enabled && !command.is_missing, "script mAirList non convertible");
    assert!(command.file_path.starts_with("command:") && command.file_path.contains("ecran.mls"));

    let scheduling = SchedulingService::new(fixture.db().clone());
    let clocks = scheduling.clocks(fixture.station).await.unwrap();
    let flux = clocks.iter().find(|c| c.code == "FLUX_GENERAL_SANS_INFO").unwrap();
    use ClockSlotKind::{AutoHook, Fill, ListInsert, Marker, Pick};
    let kinds: Vec<_> = flux.slots.iter().map(|s| s.kind).collect();
    assert_eq!(kinds, [Marker, Pick, Fill, ListInsert, Pick, Fill, AutoHook, Fill, Marker]);
    let as_run = fixture
        .db()
        .context()
        .query::<AsRunEntry>()
        .order_by("`StartedAtUtc`")
        .to_list()
        .await
        .unwrap();
    assert_eq!(as_run.len(), 4);
    assert_eq!(
        as_run[0].started_at_utc,
        DateTime::utc(2026, 9, 21, 10, 0, 0),
        "12 h a Paris en septembre"
    );
    assert_eq!(a.play_count, 2);

    // Relance : rien ne double, l'as-run n'est pas reimporte.
    let again = fixture.import("radio", &fixture.options()).await;
    let mut db = fixture.db().context();
    assert_eq!(db.query::<MediaItem>().count().await.unwrap(), 5);
    assert_eq!(db.query::<Category>().count().await.unwrap(), 13);
    assert_eq!(db.query::<AsRunEntry>().count().await.unwrap(), 4);
    assert_eq!(db.query::<EventRow>().count().await.unwrap(), 2);
    assert_eq!(db.query::<ScanRoot>().count().await.unwrap(), 3);
    assert_eq!(scheduling.clocks(fixture.station).await.unwrap().len(), 2);
    assert_eq!(scheduling.campaigns(fixture.station, true).await.unwrap().len(), 1);
    assert_eq!(again.counts["elements mis a jour"], 5);
    assert!(!again.counts.contains_key("elements crees"));
    assert!(warned(&again, &["as-run", "déjà"]));
}

#[tokio::test]
async fn dry_run_writes_nothing() {
    let fixture = Fixture::new().await;
    let options = MairListImportOptions {
        dry_run: true,
        ..fixture.options()
    };
    let report = fixture.import("radio", &options).await;
    assert!(report.dry_run);
    assert_eq!((report.counts["categories creees"], report.counts["elements crees"]), (13, 5));
    let mut db = fixture.db().context();
    assert_eq!(db.query::<Category>().count().await.unwrap(), 0);
    assert_eq!(db.query::<MediaItem>().count().await.unwrap(), 0);
}

#[tokio::test]
async fn import_applies_the_mapping_and_reports_it() {
    let fixture = Fixture::new().await;
    let mapping = r#"{ "folders": { "Divers": "News" }, "rotationFolders": [ "Power" ], "screenCodePrefix": "PUB" }"#;
    let options = MairListImportOptions {
        check_files: false,
        mapping: Some(MairListMapping::parse(mapping, None).unwrap()),
        ..fixture.options()
    };
    let report = fixture.import("english", &options).await;
    assert_eq!(fixture.category("DIVERS").await.kind, ItemKind::News);
    assert_eq!(fixture.category("CONCERTS").await.kind, ItemKind::News, "herite du dossier impose");
    let a = fixture.item("Song A").await;
    assert_eq!(
        a.category_id,
        Some(fixture.category("POWER").await.id),
        "Power est impose comme premier dossier de rotation"
    );
    let b = fixture.item("Song B").await;
    assert_eq!(
        b.category_id,
        Some(fixture.category("RECURRENTS").await.id),
        "Trash passe en dernier"
    );
    assert_eq!(
        a.file_path,
        format!("{}/songs/a.mp3", fixture.root.text()),
        r"prefixe commun \\nas\audio deduit"
    );
    let lists = SchedulingService::new(fixture.db().clone()).lists(fixture.station).await.unwrap();
    let screens: Vec<_> = lists.iter().skip(1).map(|l| (l.code.as_str(), l.insert_offset_min)).collect();
    assert_eq!(screens, [("PUB20", Some(20)), ("PUB40", Some(40)), ("SPECIALS", None)]);

    let says = |parts: &[&str]| report.mapping.iter().any(|l| parts.iter().all(|p| l.contains(p)));
    assert!(says(&["« Divers »", "News", "imposé"]));
    assert!(says(&["préfixe des stockages", r"\\nas\audio", "déduit"]));
    assert!(says(&["dossiers de rotation (imposés)", "« Power »"]));
    assert!(says(&["« Commercial break H40 »", "PUB40"]));
    assert!(
        !says(&["dossier #", "« Power »"]),
        "les sous-dossiers qui heritent ne sont pas detailles"
    );
    assert!(!warned(&report, &["sans famille reconnue"]), "Divers est impose");

    let plain = MairListImportOptions {
        dry_run: true,
        check_files: false,
        ..fixture.options()
    };
    let report = fixture.import("english", &plain).await;
    assert!(warned(&report, &["« Divers »", "sans famille reconnue"]));
}

/// Trois defauts du C# : sans « MaxPenalty » dans mAirList, le reglage de la station etait multiplie par 10 a chaque import ; un identifiant en double arretait l'import ;
/// deux campagnes de meme nom, a la casse pres, arretaient le suivant.
#[tokio::test]
async fn a_missing_penalty_or_a_duplicate_does_no_harm() {
    let fixture = Fixture::new().await;
    let options = MairListImportOptions {
        check_files: false,
        ..fixture.options()
    };
    let import = async || {
        let mut data = snapshot("radio");
        data.config.retain(|c| c.name != "MaxPenalty");
        data.folders.push(data.folders[1].clone());
        data.items.push(MlItem {
            title: "Doublon".into(),
            ..data.items[1].clone()
        });
        for (campaign, description) in [(7, "Rentrée"), (8, "RENTRÉE")] {
            data.campaigns.push(MlCampaign {
                campaign,
                description: Some(description.into()),
                ..data.campaigns[0].clone()
            });
        }
        fixture
            .import_snapshot(InMemoryMairListSource::new(data, Vec::new()), &options)
            .await
    };
    let scheduling = SchedulingService::new(fixture.db().clone());
    let mut rules = scheduling.rules(fixture.station).await.unwrap();
    rules.max_penalty = 40;
    scheduling.save_rules(fixture.station, &rules).await.unwrap();
    import().await;
    import().await;
    assert_eq!(scheduling.rules(fixture.station).await.unwrap().max_penalty, 40);
    assert_eq!(fixture.item("Absent").await.duration_ms, 182_000);
}

#[tokio::test]
async fn an_unknown_station_is_refused() {
    let fixture = Fixture::new().await;
    let options = MairListImportOptions::new(99, "/x");
    let error = MairListImporter::new(fixture.db())
        .import(&source("english"), &options)
        .await
        .unwrap_err();
    assert!(
        matches!(&error, CoreError::Argument(text) if text == "Station #99 inconnue"),
        "{error}"
    );
}
