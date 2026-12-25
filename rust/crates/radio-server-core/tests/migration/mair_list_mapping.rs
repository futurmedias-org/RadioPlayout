//! Porte de `MairListMappingTests.cs`, moins le test de l'import complet (programmation). Correspondance mAirList (complement ADR-0032 du
//! 2026-10-30) : regles par nom par defaut, fichier de correspondance (familles imposees par identifiant ou par nom, stockages, dossiers de rotation,
//! listes d'ecran), erreurs lisibles, --print-mapping relisible.

use radio_contracts::ItemKind;
use radio_server_core::migration::{
    MairListMapping, MairListSnapshot, MlFolder, MlItem, MlItemFolder, MlStorage, MlSubplaylist, MlTemplate, slug,
};

use crate::common::{TempDir, golden, invalid};

pub fn folder(idx: i64, parent: Option<i64>, name: &str) -> MlFolder {
    let name = name.to_owned();
    MlFolder { idx, parent, name }
}

pub fn subplaylist(idx: i64, name: &str, target_duration_sec: i32) -> MlSubplaylist {
    let name = name.to_owned();
    MlSubplaylist {
        idx,
        name,
        target_duration_sec,
    }
}

fn storage(idx: i64, name: &str, location: &str) -> MlStorage {
    MlStorage {
        idx,
        name: name.to_owned(),
        default_location: location.to_owned(),
    }
}

/// Une autre station que celle des tests d'import : noms anglais, identifiants quelconques, ecrans « :20 » et « Break 40 ».
fn snapshot() -> MairListSnapshot {
    let song = |idx, title: &str, file: &str| MlItem {
        idx,
        title: title.into(),
        artist: "Artist".into(),
        kind: "Music".into(),
        duration: Some(180.0),
        total_duration: Some(180.0),
        storage: Some(1),
        filename: Some(file.into()),
        ..Default::default()
    };
    MairListSnapshot {
        folders: vec![
            folder(10, None, "Music library"),
            folder(11, Some(10), "Power"),
            folder(12, Some(10), "Recurrents"),
            folder(13, Some(10), "Trash"),
            folder(20, None, "Station imaging"),
            folder(21, Some(20), "Sweepers night"),
            folder(22, Some(20), "Top horaire"),
            folder(30, None, "Advertising"),
            folder(40, None, "Divers"),
            folder(41, Some(40), "Concerts"),
        ],
        storages: vec![
            storage(1, "Songs", r"\\nas\audio\songs"),
            storage(2, "Jingles", r"\\nas\audio\jingles"),
            storage(3, "Spots", r"\\nas\audio\spots"),
        ],
        items: vec![song(1, "Song A", "a.mp3"), song(2, "Song B", "b.mp3")],
        item_folders: [(1, 11), (1, 12), (2, 12), (2, 13)]
            .map(|(item, folder)| MlItemFolder { item, folder })
            .to_vec(),
        subplaylists: vec![
            subplaylist(1, "Break :20", 90),
            subplaylist(2, "Commercial break H40", 120),
            subplaylist(3, "Specials", 0),
        ],
        music_templates: vec![MlTemplate {
            idx: 1,
            name: "DAY".into(),
            xml:
                "<TDBMusicTemplate><BlockConfig Block=\"1\"><BlockConfigItem Folder=\"12\"/><BlockConfigItem Folder=\"11\"/></BlockConfig>\
                  </TDBMusicTemplate>"
                    .into(),
        }],
        ..Default::default()
    }
}

fn parse(text: &str) -> MairListMapping {
    MairListMapping::parse(text, None).unwrap()
}

fn screen(code: &str, minute: Option<i32>, imposed: bool) -> (String, Option<i32>, bool) {
    (code.to_owned(), minute, imposed)
}

#[test]
fn default_rules_read_names_not_identifiers() {
    let m = MairListMapping::default();
    let s = snapshot();
    let d = m.resolve_folders(&s.folders);
    let kinds: Vec<_> = d.iter().map(|(idx, d)| (*idx, d.kind)).collect();
    use ItemKind::*;
    assert_eq!(
        kinds,
        [
            (10, Music),
            (11, Music), // herite de la racine
            (12, Music),
            (13, Music),
            (20, Jingle),  // « imaging »
            (21, Sweeper), // regle de sous-dossier « sweeper »
            (22, Id),
            (30, Ad),
            (40, Other),
            (41, Other),
        ]
    );
    assert!(d[&40].reason.contains("à préciser"));

    assert_eq!(
        s.storages.iter().map(|x| m.storage_kind(x)).collect::<Vec<_>>(),
        [Music, Jingle, Ad]
    );
    let screens: Vec<_> = s.subplaylists.iter().map(|x| m.screen_for(x)).collect();
    let expected = [
        screen("ECRAN20", Some(20), false),
        screen("ECRAN40", Some(40), false),
        screen("SPECIALS", None, false),
    ];
    assert_eq!(screens, expected);
    assert_eq!(m.rotation_ranks(&s), [12, 11]);
}

#[test]
fn screen_minutes_are_read_from_names() {
    for (name, minute) in [
        ("Ecran pub H15", Some(15)),
        ("PUB - H45", Some(45)),
        ("Écran de 14h30", Some(30)),
        ("Break :20", Some(20)),
        ("h05 matin", Some(5)),
        ("Hebdo spécial", None),
        ("Écran H75", None),
        ("Spécial 2 h", None),
    ] {
        assert_eq!(MairListMapping::minute_from_name(name), minute, "{name}");
    }
}

#[test]
fn storage_prefix_is_the_common_folder() {
    for (locations, expected) in [
        (r"Z:\medias\Musique|Z:\medias\Pub", r"Z:\medias"),
        (r"D:\mairlist\Musique", r"D:\mairlist"),
        (r"\\nas\audio\songs|\\nas\audio\jingles", r"\\nas\audio"),
        (r"C:\a\b|D:\c", ""),
        (r"E:\radio|E:\radio\pub", "E:"),
    ] {
        let storages: Vec<_> = locations.split('|').map(|l| storage(0, "s", l)).collect();
        assert_eq!(MairListMapping::common_storage_prefix(&storages), expected);
    }
}

const MAPPING: &str = r#"{
  // commentaires et virgules finales admis
  "folders": { "40": "News", "concerts": "Music", "Trash": "Other", },
  "storages": { "spots": "Jingle" },
  "rootRules": [ { "match": "divers|misc", "kind": "Bed" } ],
  "subfolderRules": [ { "match": "power", "kind": "Id" } ],
  "rotationFolders": [ "11", "Recurrents" ],
  "screenCodePrefix": "pub",
  "screens": { "Specials": { "code": "spec", "minute": 50 }, "2": { "minute": 41 } }
}"#;

#[test]
fn mapping_file_overrides_rules_by_id_or_name() {
    let m = parse(MAPPING);
    let s = snapshot();
    let d = m.resolve_folders(&s.folders);
    assert_eq!(d[&40].kind, ItemKind::News, "impose par identifiant, avant les regles de racine");
    assert!(d[&40].explicit);
    assert_eq!(d[&41].kind, ItemKind::Music, "impose par nom, insensible a la casse");
    assert_eq!(d[&11].kind, ItemKind::Id, "regle de sous-dossier ajoutee");
    assert_eq!(d[&13].kind, ItemKind::Other);
    assert_eq!(d[&12].kind, ItemKind::Music);
    assert_eq!(m.storage_kind(&s.storages[2]), ItemKind::Jingle);

    let screens: Vec<_> = s.subplaylists.iter().map(|x| m.screen_for(x)).collect();
    let expected = [
        screen("PUB20", Some(20), false), // prefixe du fichier, mis en majuscules
        screen("PUB41", Some(41), true),  // minute imposee, code deduit
        screen("SPEC", Some(50), true),
    ];
    assert_eq!(screens, expected);
    assert_eq!(m.rotation_ranks(&s), [11, 12], "dossiers imposes seulement");

    let bare = parse(r#"{ "builtInRules": false, "folders": { "Music library": "Music" } }"#);
    let d = bare.resolve_folders(&s.folders);
    assert_eq!(d[&11].kind, ItemKind::Music);
    assert_eq!(d[&20].kind, ItemKind::Other, "regles integrees desactivees");
    assert_eq!(d[&21].kind, ItemKind::Other);
}

#[test]
fn bad_mapping_files_are_rejected_with_a_readable_message() {
    for (json, mention) in [
        (r#"{ "folder": { "1": "Music" } }"#, "folder"),
        (r#"{ "folders": { "1": "Musique" } }"#, "familles admises"),
        (r#"{ "folders": { "1": 0 } }"#, "folders"),
        (r#"{ "screens": { "x": { "minute": 75 } } }"#, "75"),
        (r#"{ "screens": { "x": { "code": "MAIN" } } }"#, "MAIN"),
        (r#"{ "screenCodePrefix": "É-CRAN" }"#, "screenCodePrefix"),
        (r#"{ "folders": { "Pub": "Ad", "PUB": "Ad" } }"#, "deux fois"),
        (r#"{ "rootRules": [ { "match": " ", "kind": "Ad" } ] }"#, "match"),
    ] {
        let error = invalid(MairListMapping::parse(json, None));
        assert!(error.contains(mention), "{json} : {error}");
    }
}

/// Une liste d'ecran « null » faisait tomber la commande : elle se lit comme une liste sans reglage.
#[test]
fn a_null_screen_is_read_as_an_empty_one() {
    let m = parse(r#"{ "screens": { "1": null } }"#);
    let (code, minute, _) = m.screen_for(&snapshot().subplaylists[0]);
    assert_eq!((code.as_str(), minute), ("ECRAN20", Some(20)));
}

#[test]
fn a_mapping_file_is_read_with_its_byte_order_mark_and_a_missing_one_is_named() {
    let dir = TempDir::new("mapping");
    let path = dir
        .write("map.json", "\u{feff}{ \"screenCodePrefix\": \"PUB\" }")
        .to_string_lossy()
        .into_owned();
    assert_eq!(MairListMapping::load(&path).unwrap().screen_code_prefix, "PUB");
    let absent = dir.join("absent.json").to_string_lossy().into_owned();
    assert_eq!(
        invalid(MairListMapping::load(&absent)),
        format!("Fichier de correspondance introuvable : {absent}")
    );
}

#[test]
fn printed_mapping_reads_back_to_the_same_decisions() {
    let s = snapshot();
    let deduced = MairListMapping::default();
    let text = deduced.describe(&s);
    for part in ["\"10\": \"Music\"", "Music library", "\"21\": \"Sweeper\"", "\"ECRAN20\""] {
        assert!(text.contains(part), "{text}");
    }
    assert!(
        !text.contains("\"11\": \"Music\""),
        "un sous-dossier qui herite simplement n'est pas liste"
    );
    let reread = parse(&text);
    let kinds = |m: &MairListMapping| {
        m.resolve_folders(&s.folders)
            .into_iter()
            .map(|(i, d)| (i, d.kind))
            .collect::<Vec<_>>()
    };
    assert_eq!(kinds(&reread), kinds(&deduced));
    let screens = |m: &MairListMapping| {
        let of = |x| {
            let (code, minute, _) = m.screen_for(x);
            (code, minute)
        };
        s.subplaylists.iter().map(of).collect::<Vec<_>>()
    };
    assert_eq!(screens(&reread), screens(&deduced));
    assert_eq!(reread.rotation_ranks(&s), deduced.rotation_ranks(&s));
}

/// Les textes, les codes et le fichier affiche sont ceux du C# (`tools/reference-server-core`).
#[test]
fn describe_and_codes_match_the_reference() {
    let s = snapshot();
    for (key, expected) in golden("mairlist.txt") {
        let (what, argument) = key.split_once(' ').unwrap();
        let got = match what {
            "decrire" => match argument {
                "deduite" => MairListMapping::default(),
                "fichier" => parse(MAPPING),
                other => panic!("{other}"),
            }
            .describe(&s),
            "raisons" => {
                let m = if argument == "deduite" {
                    MairListMapping::default()
                } else {
                    parse(MAPPING)
                };
                let d = m.resolve_folders(&s.folders);
                d.values()
                    .map(|d| format!("{}:{}:{}", d.folder.idx, d.reason, d.explicit))
                    .collect::<Vec<_>>()
                    .join("|")
            }
            "code" => slug(argument, 32),
            "court" => slug(argument, 8),
            "minute" => MairListMapping::minute_from_name(argument).map_or("aucune".to_owned(), |m| m.to_string()),
            other => panic!("{other}"),
        };
        assert_eq!(Some(got), expected, "{key}");
    }
}

/// De `MairListImporterTests.cs`.
#[test]
fn slugs_are_short_readable_and_accent_free() {
    for (name, code) in [
        ("1 Nouveauté", "NOUVEAUTE"),
        ("1-1 MUSIQUE  ELECTRO", "MUSIQUE_ELECTRO"),
        ("Z HORS DIFFUSION COMBLAGE", "Z_HORS_DIFFUSION_COMBLAGE"),
        ("ELECTRO / HARD TECHNO- HARD DANCE", "ELECTRO_HARD_TECHNO_HARD_DANCE"),
        (">CORBEILLE", "CORBEILLE"),
    ] {
        assert_eq!(slug(name, 32), code);
    }
    assert!(slug("SPECIAL  3H REC PIGES SECOURS", 32).len() <= 32);
}
