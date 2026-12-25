//! Reprise des versions du poste (ADR-0055), sur une source locale et un vrai dossier : la version compatible arrive, celle qui attend un serveur plus
//! recent reste de cote jusqu'a ce qu'il soit la, jamais de retour en arriere, rien n'est mis en place tant que tout n'est pas verifie, la version
//! d'avant reste servie jusqu'a la suivante, et un manifeste malveillant ne sort pas du dossier.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use radio_server_core::updates::{PosteFeedMirror, PosteFeedMirrorOptions};
use sha2::{Digest, Sha256};

use crate::common::TempDir;
use crate::common::http::{HttpServer, Reply, Request, Response};

#[derive(Default)]
struct Source {
    files: HashMap<String, Vec<u8>>,
    requests: Vec<String>,
    authorization: Option<String>,
}

struct Feed {
    root: TempDir,
    source: Arc<Mutex<Source>>,
    server: HttpServer,
}

fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02X}")).collect()
}

impl Feed {
    async fn new() -> Self {
        let source = Arc::new(Mutex::new(Source::default()));
        let shared = source.clone();
        let server = HttpServer::start(Arc::new(move |request: Request| {
            let mut source = shared.lock().unwrap();
            let name = request.path.rsplit('/').next().unwrap().to_owned();
            source.authorization = request.header("Authorization").map(str::to_owned);
            let answer = source
                .files
                .get(&name)
                .map_or(Response::status(404), |body| Response::status(200).body(body.clone()));
            source.requests.push(name);
            Reply::Send(answer)
        }))
        .await;
        Feed {
            root: TempDir::new("poste-feed"),
            source,
            server,
        }
    }

    /// Publie une version sur la source, comme la CI : paquet, installateur a nom fixe, manifeste de Velopack, `poste.<canal>.json`.
    fn publish(&self, version: &str, major: i32, minor: i32) {
        let files = [
            (format!("RadioPlayoutPoste-{version}-full.nupkg"), format!("paquet {version}")),
            ("RadioPlayoutPoste-win-Setup.exe".to_owned(), format!("installateur {version}")),
            ("releases.win.json".to_owned(), format!("{{\"Assets\":[\"{version}\"]}}")),
        ];
        let list: Vec<_> = files
            .iter()
            .map(|(name, body)| format!(r#"{{"name":"{name}","size":{},"sha256":"{}"}}"#, body.len(), sha(body.as_bytes())))
            .collect();
        let manifest = format!(
            r#"{{"channel":"win","version":"{version}","commit":"abc1234","builtUtc":"2026-11-06T16:00:00Z","contractMajor":{major},"contractMinor":{minor},"files":[{}]}}"#,
            list.join(",")
        );
        let mut source = self.source.lock().unwrap();
        source.files.extend(files.map(|(name, body)| (name, body.into_bytes())));
        source.files.insert("poste.win.json".into(), manifest.into_bytes());
    }

    fn options(&self) -> PosteFeedMirrorOptions {
        PosteFeedMirrorOptions {
            channels: vec!["win".into()],
            contract: (1, 19),
            ..PosteFeedMirrorOptions::new(format!("http://127.0.0.1:{}/feed", self.server.port), self.root.path())
        }
    }

    fn mirror(&self) -> PosteFeedMirror {
        PosteFeedMirror::new(self.options()).unwrap()
    }

    fn served(&self, name: &str) -> String {
        std::fs::read_to_string(self.root.join(name)).unwrap()
    }

    fn exists(&self, name: &str) -> bool {
        self.root.join(name).exists()
    }
}

#[tokio::test]
async fn compatible_version_is_taken_with_all_its_files_and_the_read_account() {
    let f = Feed::new().await;
    f.publish("0.4.100", 1, 19);
    let mirror = PosteFeedMirror::new(PosteFeedMirrorOptions {
        user: Some("lecture".into()),
        password: Some("secret".into()),
        ..f.options()
    })
    .unwrap();

    mirror.run_once().await;

    assert_eq!(f.served("RadioPlayoutPoste-0.4.100-full.nupkg"), "paquet 0.4.100");
    assert_eq!(f.served("RadioPlayoutPoste-win-Setup.exe"), "installateur 0.4.100");
    assert!(f.served("releases.win.json").contains("0.4.100"));
    assert!(f.exists("poste.win.json"));
    assert!(!f.exists(".incoming/win"), "le dossier de travail ne reste pas");
    let authorization = f.source.lock().unwrap().authorization.clone();
    assert_eq!(authorization.as_deref(), Some("Basic bGVjdHVyZTpzZWNyZXQ="));
    let status = mirror.status().remove(0);
    assert_eq!(status.served_version.as_deref(), Some("0.4.100"));
    assert_eq!(status.setup_file.as_deref(), Some("RadioPlayoutPoste-win-Setup.exe"));
    assert_eq!((status.held_because, status.last_error), (None, None));
}

#[tokio::test]
async fn nothing_is_downloaded_again_while_the_version_stays_the_same() {
    let f = Feed::new().await;
    f.publish("0.4.100", 1, 19);
    let mirror = f.mirror();
    mirror.run_once().await;
    f.source.lock().unwrap().requests.clear();

    mirror.run_once().await;

    assert_eq!(f.source.lock().unwrap().requests, ["poste.win.json"]);
}

#[tokio::test]
async fn version_built_for_a_newer_server_waits_until_that_server_is_deployed() {
    let f = Feed::new().await;
    f.publish("0.4.100", 1, 19);
    f.mirror().run_once().await;

    f.publish("0.4.101", 1, 20);
    let old = f.mirror();
    old.run_once().await;

    assert!(
        f.served("releases.win.json").contains("0.4.100"),
        "le poste n'arrive jamais avant son serveur"
    );
    assert!(!f.exists("RadioPlayoutPoste-0.4.101-full.nupkg"));
    let status = old.status().remove(0);
    assert_eq!(status.served_version.as_deref(), Some("0.4.100"));
    assert_eq!(status.available_version.as_deref(), Some("0.4.101"));
    let held = status.held_because.unwrap();
    assert!(held.contains("1.20") && held.contains("1.19"), "{held}");

    // Le serveur deploye a ce contrat reprend la version qui l'attendait.
    let options = PosteFeedMirrorOptions {
        contract: (1, 20),
        ..f.options()
    };
    PosteFeedMirror::new(options).unwrap().run_once().await;
    assert!(f.served("releases.win.json").contains("0.4.101"));
}

#[tokio::test]
async fn other_major_contract_is_never_taken_and_an_older_minor_is() {
    let f = Feed::new().await;
    f.publish("0.4.100", 2, 0);
    let mirror = f.mirror();
    mirror.run_once().await;
    assert!(!f.exists("poste.win.json"), "ce serveur refuserait ce poste");
    assert!(mirror.status()[0].held_because.as_deref().unwrap().contains("2.0"));

    f.publish("0.4.101", 1, 18);
    mirror.run_once().await;
    assert!(
        f.served("releases.win.json").contains("0.4.101"),
        "un poste un peu plus ancien que le serveur reste compatible"
    );
}

#[tokio::test]
async fn never_goes_back_to_an_older_version() {
    let f = Feed::new().await;
    f.publish("0.4.120", 1, 19);
    let mirror = f.mirror();
    mirror.run_once().await;

    f.publish("0.4.99", 1, 19);
    mirror.run_once().await;

    assert!(
        f.served("releases.win.json").contains("0.4.120"),
        "120 est plus recent que 99, numeriquement"
    );
}

#[tokio::test]
async fn bad_checksum_leaves_the_served_version_untouched_and_the_next_good_publication_recovers() {
    let f = Feed::new().await;
    f.publish("0.4.100", 1, 19);
    let mirror = f.mirror();
    mirror.run_once().await;

    // Le dernier fichier de la liste a une mauvaise empreinte : les deux premiers ont deja ete telecharges.
    f.publish("0.4.101", 1, 19);
    {
        let mut source = f.source.lock().unwrap();
        let manifest = String::from_utf8(source.files["poste.win.json"].clone()).unwrap();
        let wrong = manifest.replace(&sha(&source.files["releases.win.json"]), &"0".repeat(64));
        source.files.insert("poste.win.json".into(), wrong.into_bytes());
    }
    mirror.run_once().await;

    assert!(f.served("releases.win.json").contains("0.4.100"));
    assert_eq!(
        f.served("RadioPlayoutPoste-win-Setup.exe"),
        "installateur 0.4.100",
        "rien n'est mis en place tant que tout n'est pas verifie"
    );
    assert!(!f.exists("RadioPlayoutPoste-0.4.101-full.nupkg"));
    assert!(mirror.status()[0].last_error.as_deref().unwrap().contains("SHA-256"));

    f.publish("0.4.102", 1, 19);
    mirror.run_once().await;
    assert!(f.served("releases.win.json").contains("0.4.102"));
    assert_eq!(mirror.status()[0].last_error, None);
}

#[tokio::test]
async fn previous_version_stays_served_until_the_next_one_and_the_fixed_setup_name_survives() {
    let f = Feed::new().await;
    let mirror = f.mirror();
    f.publish("0.4.100", 1, 19);
    mirror.run_once().await;
    f.publish("0.4.101", 1, 19);
    mirror.run_once().await;
    assert!(
        f.exists("RadioPlayoutPoste-0.4.100-full.nupkg"),
        "un poste venait peut-etre de lire l'ancien manifeste"
    );

    f.publish("0.4.102", 1, 19);
    mirror.run_once().await;

    assert!(!f.exists("RadioPlayoutPoste-0.4.100-full.nupkg"));
    assert!(f.exists("RadioPlayoutPoste-0.4.101-full.nupkg"));
    assert!(f.exists("RadioPlayoutPoste-0.4.102-full.nupkg"));
    assert_eq!(f.served("RadioPlayoutPoste-win-Setup.exe"), "installateur 0.4.102");
}

#[tokio::test]
async fn source_down_or_channel_not_published_changes_nothing_and_throws_nothing() {
    let mut f = Feed::new().await;
    let mirror = f.mirror();
    mirror.run_once().await;
    assert_eq!(
        mirror.status()[0].last_error,
        None,
        "rien de publie pour ce systeme n'est pas une panne"
    );

    f.publish("0.4.100", 1, 19);
    mirror.run_once().await;
    // La source tombe.
    f.server = Feed::new().await.server;
    // La premiere fois, la connexion gardee ouverte se coupe ; la seconde, plus personne ne repond.
    mirror.run_once().await;
    mirror.run_once().await;

    assert!(f.served("releases.win.json").contains("0.4.100"));
    // Le message d'une panne de reseau nomme l'hote : il ne sort pas de cette facon dans l'administration.
    let error = mirror.status()[0].last_error.clone().unwrap();
    assert!(error.contains("la source") && !error.contains("127.0.0.1"), "{error}");
}

#[test]
fn unsafe_file_names_are_refused() {
    let none = "0".repeat(64);
    for name in ["../evil.exe", "..\\\\evil.exe", "a/b.exe", ".cache", "poste.win.json"] {
        let raw = format!(
            r#"{{"channel":"win","version":"0.4.1","contractMajor":1,"contractMinor":19,"files":[{{"name":"{name}","size":1,"sha256":"{none}"}},{{"name":"releases.win.json","size":1,"sha256":"{none}"}}]}}"#
        );
        assert!(PosteFeedMirror::parse(&raw, "win").unwrap_err().contains("refusé"), "{name}");
    }
}

#[test]
fn manifest_of_another_channel_or_without_its_release_list_is_refused() {
    let raw = |channel: &str| {
        format!(
            r#"{{"channel":"{channel}","version":"0.4.1","contractMajor":1,"contractMinor":19,"files":[{{"name":"a.nupkg","size":1,"sha256":"{}"}}]}}"#,
            "0".repeat(64)
        )
    };
    assert!(PosteFeedMirror::parse(&raw("osx"), "win").unwrap_err().contains("canal"));
    assert!(
        PosteFeedMirror::parse(&raw("win"), "win")
            .unwrap_err()
            .contains("releases.win.json")
    );
}

#[test]
fn credentials_in_the_source_address_are_refused_so_they_never_reach_the_log() {
    let options = PosteFeedMirrorOptions::new("https://lecture:secret@source.exemple/feed", std::env::temp_dir());
    let error = PosteFeedMirror::new(options).err().unwrap().to_string();
    assert!(error.contains("identifiants") && !error.contains("secret"), "{error}");
}

#[test]
fn versions_compare_number_by_number() {
    for (a, b, expected) in [
        ("0.4.120", "0.4.99", Ordering::Greater),
        ("0.4.99", "0.4.120", Ordering::Less),
        ("0.4.1", "0.4.1", Ordering::Equal),
        ("1.0.0", "0.9.999", Ordering::Greater),
    ] {
        assert_eq!(PosteFeedMirror::compare(a, b), expected, "{a} {b}");
    }
}

/// Un manifeste local sans liste de fichiers (ecrit a la main) se lit comme une liste vide : la C# plantait en l'affichant.
#[test]
fn a_local_manifest_without_files_is_still_shown() {
    let dir = TempDir::new("poste-feed");
    let raw = r#"{"channel":"win","version":"0.4.1","contractMajor":1,"contractMinor":19,"files":null}"#;
    dir.write("poste.win.json", raw);
    let status = PosteFeedMirror::read_served(dir.path(), &["win"]).remove(0);
    assert_eq!((status.served_version.as_deref(), status.setup_file), (Some("0.4.1"), None));
}
