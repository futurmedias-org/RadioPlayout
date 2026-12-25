//! Synchronisation des postes (contrat 1.14, ADR-0048) : diffusion regroupee et routes des categories. Portage de `Api/SyncVersionsTests.cs` ; les versions
//! elles-memes sont prouvees avec `radio-server-data`.

use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use indexmap::IndexMap;
use radio_contracts::{CategoryCreateRequest, CategoryDto, ItemKind, SyncVersionsDto, sync_domains};
use radio_server_api::sync_broadcaster::SyncBroadcaster;
use radio_server_core::administration::MediaAdminService;
use radio_server_data::{MediaItem, params};

use crate::common::{Http, TestDatabase, add_station, audit, sql};
use crate::{Desk, S, body, wait_until};

/// Station au numero propre a ce test : le signal du processus est commun a tous ceux qui tournent en meme temps.
struct World {
    database: TestDatabase,
    station_id: i32,
}

impl World {
    async fn new() -> Self {
        static NEXT: AtomicI32 = AtomicI32::new(500_000);
        let station_id = NEXT.fetch_add(1, Ordering::Relaxed);
        let database = TestDatabase::new().await;
        let first = add_station(&database.db, "RADIO", "Ma radio").await;
        sql(
            &database.db,
            &format!("UPDATE `Stations` SET `Id` = {station_id} WHERE `Id` = {first}"),
        )
        .await;
        World { database, station_id }
    }

    fn broadcaster(&self, poll: Duration, coalesce: Duration) -> (SyncBroadcaster, Published) {
        let published = Published::default();
        let into = published.clone();
        let publish = Arc::new(move |versions| into.0.lock().unwrap().push(versions));
        let sync = SyncBroadcaster::with_intervals(&self.database.db, self.station_id, "RADIO", publish, poll, coalesce);
        sync.start();
        (sync, published)
    }

    async fn category(&self, code: &str) -> i32 {
        let admin = MediaAdminService::new(&self.database.db);
        let created = admin
            .create_category(self.station_id, code, Some(code), ItemKind::Music, None)
            .await;
        created.unwrap().id
    }

    async fn media(&self, category: i32, count: usize) {
        let item = |i| MediaItem {
            station_id: self.station_id,
            category_id: Some(category),
            title: format!("Titre {i}"),
            file_path: format!("/m/{i}.wav"),
            file_path_hash: format!("h{i}"),
            duration_ms: 180_000,
            search_text: "x".into(),
            ..Default::default()
        };
        let mut items: Vec<MediaItem> = (0..count).map(item).collect();
        self.database.db.context().add_range(&mut items).await.unwrap();
    }
}

/// Messages « sync » diffuses.
#[derive(Clone, Default)]
struct Published(Arc<Mutex<Vec<SyncVersionsDto>>>);

impl Published {
    fn all(&self) -> Vec<SyncVersionsDto> {
        self.0.lock().unwrap().clone()
    }
}

async fn join(sync: &SyncBroadcaster) -> SyncVersionsDto {
    let mut full = None;
    sync.join(|versions| full = versions).await;
    full.expect("versions completes")
}

const POLL: Duration = Duration::from_millis(300);
const COALESCE: Duration = Duration::from_millis(400);

#[tokio::test(flavor = "multi_thread")]
async fn a_joining_post_gets_the_full_versions_then_rapid_changes_arrive_grouped_in_one_message() {
    let w = World::new().await;
    // Pas de lecture periodique : le signal du processus seul.
    let (sync, published) = w.broadcaster(Duration::from_secs(30), Duration::from_millis(900));
    let full = join(&sync).await;
    assert!(full.full);
    assert_eq!(full.versions.len(), sync_domains::ALL.len());

    for code in ["A", "B"] {
        w.category(code).await;
    }
    let music = w.category("C").await;
    w.media(music, 2).await;
    wait_until("le message", || !published.all().is_empty()).await;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let got = published.all();
    // Une machine chargee peut couper le groupe : deux messages alors, dont la somme reste exacte.
    assert!(got.len() <= 2, "quatre enregistrements rapproches se regroupent : {got:?}");
    let mut seen = IndexMap::new();
    for message in &got {
        assert!(!message.full && message.station_code == "RADIO");
        seen.extend(message.versions.clone());
    }
    let expected = [(sync_domains::CATEGORIES.to_owned(), 3), (sync_domains::MEDIA.to_owned(), 1)];
    assert_eq!(seen, IndexMap::from(expected), "les domaines changes et leurs versions seulement");

    sync.check().await;
    assert_eq!(published.all().len(), got.len(), "aucun message quand rien n'a change");
    assert_eq!(sync.published(), got.len());
    sync.dispose().await;
}

/// Ecriture directe dans la table, sans signal : ce que voit un serveur quand « radio-server … » tourne dans un autre processus.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_made_by_another_process_is_found_by_the_periodic_read() {
    let w = World::new().await;
    let (sync, published) = w.broadcaster(POLL, COALESCE);
    join(&sync).await;
    let clocks = sync_domains::CLOCKS;
    let write = format!(
        "INSERT INTO `SyncVersions` (`StationId`, `Domain`, `Version`, `UpdatedAtUtc`) VALUES ({}, '{clocks}', 1, '2026-01-01 00:00:00')",
        w.station_id
    );
    sql(&w.database.db, &write).await;
    wait_until("le message", || !published.all().is_empty()).await;
    let got = published.all();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].versions, IndexMap::from([(clocks.to_owned(), 1)]));
    sync.dispose().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn without_any_post_listening_nothing_is_read_and_the_next_post_starts_from_fresh_versions() {
    let w = World::new().await;
    let (sync, published) = w.broadcaster(POLL, COALESCE);
    join(&sync).await;
    sync.leave();
    w.category("SANSPOSTE").await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(published.all().is_empty(), "personne n'ecoute");
    let full = join(&sync).await;
    assert_eq!(
        full.versions[sync_domains::CATEGORIES],
        1,
        "le poste qui arrive lit les versions du moment"
    );
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(published.all().is_empty(), "ce changement est dans ses versions completes");
    sync.dispose().await;
}

fn asked(code: &str) -> CategoryCreateRequest {
    CategoryCreateRequest {
        code: code.into(),
        ..Default::default()
    }
}

async fn categories(http: &Http) -> Vec<CategoryDto> {
    http.get(&format!("{S}/categories")).await.dto()
}

/// La categorie creee par la page Mediatheque de l'administration est prouvee avec ses pages ; ici par le service qu'elle appelle.
#[tokio::test(flavor = "multi_thread")]
async fn categories_created_by_the_administration_and_by_the_api_show_in_get_sync_and_an_unused_one_is_deleted() {
    let w = World::new().await;
    let desk = Desk::start(&w.database.db).await;
    let (prog, host) = (desk.login("prog").await, desk.login("julie").await);
    let version = async |http: &Http| {
        let sync: SyncVersionsDto = http.get(&format!("{S}/sync")).await.dto();
        assert!(sync.full && sync.station_code == "RADIO");
        sync.versions[sync_domains::CATEGORIES]
    };
    assert_eq!(version(&prog).await, 0);
    w.category("WEB").await;
    assert_eq!(version(&prog).await, 1);

    let route = format!("{S}/categories");
    let request = CategoryCreateRequest {
        code: "API".into(),
        name: Some("Créée par l'API".into()),
        kind: ItemKind::Jingle,
        color: Some("#6c9cff".into()),
    };
    let created: CategoryDto = prog.post(&route, body(&request)).await.dto();
    let shown = (created.code.as_str(), created.kind, created.color.as_deref());
    assert_eq!(shown, ("API", ItemKind::Jingle, Some("#6C9CFF")));
    let codes = async || categories(&prog).await.into_iter().map(|c| c.code).collect::<Vec<_>>();
    let listed = codes().await;
    assert!(["WEB", "API"].iter().all(|code| listed.iter().any(|c| c == code)), "{listed:?}");
    assert_eq!(version(&prog).await, 2);

    prog.post(&route, body(&asked("api"))).await.refusal(409);
    host.post(&route, body(&asked("HOTE"))).await.refusal(403);
    assert_eq!(version(&host).await, 2, "un animateur lit les versions");
    let successes = async |action| {
        let rows = audit(&w.database.db, action).await;
        rows.iter().map(|a| a.success).collect::<Vec<_>>()
    };
    assert_eq!(successes("category.create").await, [true, false]);

    // Contrat 1.25 : la liste dit ce qui empeche chaque suppression.
    let blockers = async || {
        let all = categories(&prog).await;
        all.into_iter().find(|c| c.id == created.id).unwrap().delete_blockers.unwrap()
    };
    let one = format!("{route}/{}", created.id);
    assert!(blockers().await.is_empty(), "vide et inutilisee");
    host.delete(&one).await.refusal(403);
    w.media(created.id, 1).await;
    let blocked = blockers().await;
    assert!(blocked.len() == 1 && blocked[0].contains("porte encore 1 élément"), "{blocked:?}");
    let refused = prog.delete(&one).await.refusal(409).detail.unwrap();
    assert!(refused.contains("porte encore 1 élément"), "{refused}");
    let mut db = w.database.db.context();
    let items = db.query::<MediaItem>().filter("`CategoryId` = ?", params![created.id]);
    assert_eq!(items.delete().await.unwrap(), 1);

    assert_eq!(prog.delete(&one).await.dto::<CategoryDto>().code, "API");
    assert_eq!(codes().await, ["WEB"]);
    assert_eq!(version(&prog).await, 3, "la suppression fait avancer la version des categories");
    prog.delete(&one).await.refusal(404);
    assert_eq!(successes("category.delete").await, [false, true]);
    desk.stop().await;
}
