//! Flux de mise a jour du client Windows (ADR-0037) : `/updates/` sert le dossier tel quel, sans jeton ni en-tete de contrat, manifestes jamais mis en cache, pas
//! de listage. Portage de `Api/UpdateFeedTests.cs`.

mod common;

use common::{Http, TestDatabase};
use radio_server_api::ApiServer;

const PACKAGE: &str = "RadioPlayoutClient-0.2.0-full.nupkg";

/// Le dossier n'existe pas encore : l'API le cree (premier demarrage d'un serveur frais).
async fn feed() -> (TestDatabase, ApiServer) {
    let database = TestDatabase::new().await;
    let root = database.dir.join("flux/updates");
    let mut context = common::context(&database.db);
    context.updates_root = Some(root.clone());
    let api = ApiServer::start(common::options(), context).await.unwrap();
    assert!(root.is_dir(), "le dossier du flux est cree au demarrage");
    let manifest = format!(r#"{{"Assets":[{{"PackageId":"RadioPlayoutClient","Version":"0.2.0","Type":"Full","FileName":"{PACKAGE}"}}]}}"#);
    let files: [(&str, &[u8]); 5] = [
        ("releases.win.json", manifest.as_bytes()),
        ("assets.win.json", br#"{"Assets":[]}"#),
        ("RELEASES", b"0123456789ABCDEF RadioPlayoutClient-0.2.0-full.nupkg 4"),
        (PACKAGE, b"PK\x03\x04"),
        ("RadioPlayoutClient-win-Setup.exe", b"MZ\x90\0"),
    ];
    for (name, content) in files {
        std::fs::write(root.join(name), content).unwrap();
    }
    std::fs::create_dir(root.join(".incoming")).unwrap();
    std::fs::write(root.join(".incoming/partiel.nupkg"), b"PK").unwrap();
    (database, api)
}

#[tokio::test(flavor = "multi_thread")]
async fn manifest_packages_and_setup_are_served_without_token_or_contract() {
    let (_database, api) = feed().await;
    let http = Http::bare(&api);
    let binary = "application/octet-stream";
    // Un poste doit voir une version des qu'elle est deposee ; un paquet ne change jamais sous le meme nom.
    for (name, kind, cache) in [
        ("releases.win.json", "application/json", "no-cache"),
        ("assets.win.json", "application/json", "no-cache"),
        ("RELEASES", binary, "no-cache"),
        (PACKAGE, binary, "max-age=3600"),
        ("RadioPlayoutClient-win-Setup.exe", binary, "max-age=3600"),
    ] {
        let answer = http.get(&format!("/updates/{name}")).await;
        assert_eq!(answer.status, 200, "{name}");
        assert_eq!(answer.header("content-type").unwrap().split(';').next(), Some(kind), "{name}");
        let given = answer.header("cache-control").unwrap();
        assert!(given.contains(cache), "{name} : {given}");
        match name {
            "releases.win.json" => assert!(answer.text().contains(PACKAGE)),
            PACKAGE => assert_eq!(answer.body, b"PK\x03\x04"),
            _ => {}
        }
    }
    // Velopack sonde la taille avant de telecharger.
    let head = http.send("HEAD", &format!("/updates/{PACKAGE}"), "", "").await;
    assert_eq!((head.status, head.header("content-length")), (200, Some("4")));
    assert!(head.body.is_empty());
    api.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn directory_listing_is_off_and_the_api_stays_guarded() {
    let (database, api) = feed().await;
    database.dir.write("flux/secret.txt", "secret");
    let http = Http::bare(&api);
    for hidden in [
        "/updates/",
        "/updates",
        "/updates/absent.nupkg",
        "/updates/../secret.txt",
        "/updates/%2e%2e/secret.txt",
        "/updates/..%2fsecret.txt",
        "/updates/..%5csecret.txt",
        "/updates/.incoming/",
        "/updates/.incoming/partiel.nupkg",
    ] {
        assert_eq!(http.get(hidden).await.status, 404, "{hidden}");
    }
    assert_eq!(http.get("/api/version").await.status, 200, "l'API publique reste la");
    assert_eq!(
        http.get("/api/stations").await.status,
        400,
        "les routes API exigent toujours le contrat"
    );
    api.stop().await;
}
