//! Fichiers du poste comparés à ceux du C#, octet pour octet : `golden/settings.json` (des client.json anciens, abîmés ou récents, ce qui en est lu et récrit) et `golden/files.json`
//! (coffre, file de diffusion hors ligne, cartwall).

use std::collections::BTreeMap;
use std::fs;

use radio_automation::cartwall::CartwallLayout;
use radio_client_core::ClientConfig;
use radio_client_core::offline_as_run_queue::OfflineAsRunQueue;
use radio_client_core::session_vault::{RememberedSession, SessionVault};
use radio_contracts::{AsRunDto, DateTime, ItemKind};
use serde::Deserialize;

use super::round_trip;
use super::scratch::Scratch;

/// Les références viennent de Linux ; sous Windows, .NET termine ses lignes par CR LF, et la version Rust aussi.
fn native_lines(text: &str) -> String {
    if cfg!(windows) {
        text.replace('\n', "\r\n")
    } else {
        text.to_owned()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct SettingsFile {
    name: String,
    input: String,
    saved: String,
    legacy: Option<String>,
    problems: Vec<String>,
    update_url: Option<String>,
    encrypted: bool,
    has_server: bool,
    shortcut: Option<String>,
}

fn unhex(text: &str) -> Vec<u8> {
    text.as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

#[test]
fn every_settings_file_is_read_and_written_like_the_reference() {
    let cases: Vec<SettingsFile> = serde_json::from_str(include_str!("../golden/settings.json")).unwrap();
    let tmp = Scratch::new();
    let path = tmp.at("client.json");
    let mut failures = Vec::new();
    for case in cases {
        let input = unhex(&case.input);
        fs::write(&path, &input).unwrap();
        let mut config = ClientConfig::load(Some(&path));
        let mut check = |what: &str, csharp: &str, rust: &str| {
            if csharp != rust {
                failures.push(format!("{} : {what}\n  C#   {csharp}\n  Rust {rust}", case.name));
            }
        };
        check(
            "jeton",
            &format!("{:?}", case.legacy),
            &format!("{:?}", config.take_legacy_session_token()),
        );
        if !String::from_utf8_lossy(&input).contains("clientName") {
            "POSTE".clone_into(&mut config.client_name); // le nom de la machine
        }
        config.save(None).unwrap();
        check(
            "fichier",
            &native_lines(&String::from_utf8(unhex(&case.saved)).unwrap()),
            &tmp.text("client.json"),
        );
        check("problèmes", &case.problems.join("\n"), &config.validate().join("\n"));
        check(
            "mise à jour",
            &format!("{:?}", case.update_url),
            &format!("{:?}", config.effective_update_url()),
        );
        check(
            "serveur",
            &format!("{} {}", case.encrypted, case.has_server),
            &format!("{} {}", config.is_server_encrypted(), config.has_server()),
        );
        check(
            "raccourci",
            &format!("{:?}", case.shortcut.as_deref()),
            &format!("{:?}", config.shortcut("PLAYNEXT")),
        );
        // Récrit une seconde fois, le fichier ne bouge plus.
        let mut again = ClientConfig::load(Some(&path));
        again.storage_path = Some(path.clone());
        let before = tmp.text("client.json");
        again.save(None).unwrap();
        check("seconde écriture", &before, &tmp.text("client.json"));
    }
    assert!(failures.is_empty(), "{} écarts\n{}", failures.len(), failures.join("\n"));
}

const VAULT_FILES: [(&str, &str); 7] = [
    (
        "complet",
        r#"{"serverUrl":"http://a","username":"é","renewalToken":"r","bearerToken":"b","savedUtc":"2026-12-24T18:00:00Z"}"#,
    ),
    ("casse", r#"{"ServerUrl":"http://a","USERNAME":"u","bearertoken":"b"}"#),
    ("sans_adresse", r#"{"serverUrl":"","username":"u","renewalToken":"r"}"#),
    ("sans_jeton", r#"{"serverUrl":"http://a","username":"u"}"#),
    ("nul", "null"),
    ("abime", "{\"serverUrl\":\"htt"),
    ("vide", ""),
];

/// Hors Windows, le coffre est en clair : son contenu se compare. Sous Windows il est chiffré par le compte (DPAPI), et ne se relit que par le programme de référence.
#[cfg(unix)]
#[test]
fn the_vault_is_read_and_written_like_the_reference() {
    let golden: BTreeMap<String, Option<String>> = serde_json::from_str(include_str!("../golden/files.json")).unwrap();
    let tmp = Scratch::new();
    let vault = SessionVault::new(tmp.at("session.dat"));
    let mut session = RememberedSession {
        server_url: "https://studio.example:8443/".to_owned(),
        username: "élodie".to_owned(),
        renewal_token: Some("renouvellement-factice".to_owned()),
        bearer_token: Some("porteur-factice".to_owned()),
        saved_utc: DateTime::utc(2026, 12, 24, 18, 0, 0),
    };
    assert!(vault.save(&session));
    assert_eq!(golden["coffre_ecrit"].as_ref(), Some(&tmp.text("session.dat")));
    session = RememberedSession {
        server_url: "http://a".to_owned(),
        username: "u".to_owned(),
        renewal_token: None,
        bearer_token: None,
        saved_utc: DateTime::utc(2026, 1, 1, 0, 0, 0),
    };
    assert!(vault.save(&session));
    assert_eq!(golden["coffre_ecrit_sans"].as_ref(), Some(&tmp.text("session.dat")));

    for (name, content) in VAULT_FILES {
        fs::write(vault.path(), content).unwrap();
        let read = vault.load().map(|s| {
            let flag = |b: bool| if b { "True" } else { "False" };
            format!(
                "{}|{}|{}|{}|{}|{}|{}",
                s.server_url,
                s.username,
                s.renewal_token.as_deref().unwrap_or("nul"),
                s.bearer_token.as_deref().unwrap_or("nul"),
                round_trip(s.saved_utc),
                flag(vault.exists()),
                flag(s.is_for("HTTP://a/"))
            )
        });
        assert_eq!(golden[&format!("coffre_lu_{name}")], read, "{name}");
    }
}

#[test]
fn the_offline_queue_is_written_like_the_reference() {
    let golden: BTreeMap<String, Option<String>> = serde_json::from_str(include_str!("../golden/files.json")).unwrap();
    let tmp = Scratch::new();
    let queue = OfflineAsRunQueue::new(tmp.at("asrun.jsonl")).unwrap();
    for key in ["a", "b", "c"] {
        queue.enqueue(&as_run(key)).unwrap();
    }
    // Une ligne ajoutée finit par LF partout ; un journal réécrit prend les fins de ligne du système.
    let written = |name: &str| golden[name].as_deref().map(native_lines);
    assert_eq!(golden["file_ecrite"].as_ref(), Some(&tmp.text("asrun.jsonl")));
    queue.ack(&["b"]).unwrap();
    assert_eq!(written("file_accusee"), Some(tmp.text("asrun.jsonl")));
    let damaged = tmp.text("asrun.jsonl") + "\n  \n{\"clientKey\":\"tron";
    fs::write(tmp.at("asrun.jsonl"), damaged).unwrap();
    let keys: Vec<String> = queue.pending().unwrap().into_iter().map(|p| p.client_key).collect();
    assert_eq!(golden["file_abimee"], Some(keys.join(",")));
    queue.ack(&["a", "c"]).unwrap();
    assert_eq!(written("file_vide"), Some(tmp.text("asrun.jsonl")));
}

pub fn as_run(key: &str) -> AsRunDto {
    AsRunDto {
        client_key: key.to_owned(),
        media_item_id: Some(5),
        playlist_entry_id: Some(1),
        kind: ItemKind::Music,
        title: "Été".to_owned(),
        artist: "A \"b\"".to_owned(),
        started_at_utc: DateTime::utc(2026, 12, 24, 18, 0, 0),
        played_ms: 1000,
        source: "client".to_owned(),
        holder_name: "Studio".to_owned(),
        ..AsRunDto::default()
    }
}

#[test]
fn a_cartwall_file_is_kept_as_the_reference_writes_it() {
    let golden: BTreeMap<String, Option<String>> = serde_json::from_str(include_str!("../golden/files.json")).unwrap();
    let text = golden["cartwall"].as_ref().unwrap();
    let layout = CartwallLayout::from_json(text).unwrap();
    assert_eq!(layout.to_json(), native_lines(text));
}
