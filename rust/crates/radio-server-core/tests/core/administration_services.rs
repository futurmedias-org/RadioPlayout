//! Porte de `Admin/AdministrationServicesTests.cs` : stations (code, fuseau, --if-missing), categories, racines de scan bornees a la mediatheque
//! montee (ADR-0044).

use std::path::Path;

use radio_contracts::{ClockSlotKind, ItemKind};
use radio_server_core::administration::{MediaAdminService, StationAdminService};
use radio_server_data::{Category, Clock, ClockSlot, MusicTemplate, MusicTemplateSlot, PickSource, RadioDb, params};

use crate::common::{TempDir, TestDatabase, invalid, item, refused};

async fn demo(db: &RadioDb) -> i32 {
    let stations = StationAdminService::new(db);
    stations.create("DEMO", Some("Démo"), Some("UTC"), false).await.unwrap().0.id
}

#[tokio::test]
async fn stations_are_created_once_validated_and_updated_without_changing_their_code() {
    let database = TestDatabase::new().await;
    let service = StationAdminService::new(&database.db);
    let create = |code: &'static str, name: &'static str, zone: Option<&'static str>, if_missing| {
        let service = StationAdminService::new(&database.db);
        async move { service.create(code, Some(name), zone, if_missing).await }
    };
    let (station, created) = create("DEMO", "Radio de démonstration", Some("Europe/Brussels"), false)
        .await
        .unwrap();
    assert!(created);
    assert_eq!(station.time_zone, "Europe/Brussels");
    let (again, created) = create("demo", "Autre nom", Some("UTC"), true).await.unwrap();
    assert!(!created, "--if-missing : rien n'est modifié");
    assert_eq!(again.name, "Radio de démonstration");
    assert!(refused(create("DEMO", "x", None, false).await).contains("existe déjà"));
    invalid(create("avec espace", "x", None, false).await);
    assert!(invalid(create("NOUVELLE", "x", Some("Pas/UnFuseau"), false).await).contains("Fuseau horaire inconnu"));
    let (unnamed, _) = create("SANSNOM", "", None, false).await.unwrap();
    assert_eq!(unnamed.name, "SANSNOM", "nom vide : le code");

    let updated = service
        .update("demo", Some("Nouveau nom"), "America/Montreal", false)
        .await
        .unwrap();
    assert_eq!(updated.code, "DEMO");
    assert_eq!(updated.name, "Nouveau nom");
    assert!(!updated.is_enabled);
    refused(service.update("INCONNUE", Some("x"), "UTC", true).await);
}

#[tokio::test]
async fn categories_have_unique_codes_and_checked_colors() {
    let database = TestDatabase::new().await;
    let station = demo(&database.db).await;
    let media = MediaAdminService::new(&database.db);
    let created = media.create_category(station, "GOLD", Some("Classiques"), ItemKind::Music, Some("#a1b2c3"));
    let created = created.await.unwrap();
    assert_eq!(created.color.as_deref(), Some("#A1B2C3"));
    refused(media.create_category(station, "gold", Some("x"), ItemKind::Music, None).await);
    invalid(media.create_category(station, "PUB", Some("x"), ItemKind::Ad, Some("rouge")).await);
    let updated = media.update_category(station, created.id, Some("Les classiques"), ItemKind::Jingle, None);
    let updated = updated.await.unwrap();
    assert_eq!(updated.code, "GOLD");
    assert_eq!(updated.kind, ItemKind::Jingle);
    assert_eq!(updated.color, None);
    assert_eq!(media.categories(station).await.unwrap().len(), 1);
}

#[tokio::test]
async fn a_category_is_deleted_only_when_empty_and_unused_and_says_why_otherwise() {
    let database = TestDatabase::new().await;
    let station = demo(&database.db).await;
    let folder = TempDir::new("admin-svc");
    std::fs::create_dir(folder.join("jingles")).unwrap();
    let service = MediaAdminService::new(&database.db);
    let create = async |code: &str, name: &str, kind| service.create_category(station, code, Some(name), kind, None).await.unwrap().id;
    let full = create("PLEINE", "Avec un titre", ItemKind::Music).await;
    let missing = create("MANQUANT", "Fichier manquant", ItemKind::Music).await;
    let clocked = create("HORLOGE", "Tirée par une horloge", ItemKind::Music).await;
    let sequenced = create("SEQ", "Tirée par une séquence", ItemKind::Music).await;
    let rooted = create("RACINE", "Défaut d'une racine", ItemKind::Jingle).await;
    let parent = create("PARENT", "Avec une sous-catégorie", ItemKind::Music).await;
    let child = create("ENFANT", "Sous-catégorie vide", ItemKind::Music).await;
    let free = create("LIBRE", "Vide et inutilisée", ItemKind::Music).await;
    let root = service.add_root(station, "jingles", false, ItemKind::Jingle, Some("RACINE"), Some(folder.path()));
    root.await.unwrap();
    {
        let mut db = database.db.context();
        let mut present = item(station, "A", "T", "/m/1.flac");
        present.category_id = Some(full);
        db.add(&mut present).await.unwrap();
        let mut absent = item(station, "B", "U", "/m/2.flac");
        (absent.category_id, absent.is_missing) = (Some(missing), true);
        db.add(&mut absent).await.unwrap();
        let source = |id| PickSource {
            category_id: Some(id),
            ..Default::default()
        };
        let mut clock = Clock {
            station_id: station,
            code: "MATIN".into(),
            name: "Matin".into(),
            slots: vec![ClockSlot {
                kind: ClockSlotKind::Fill,
                source: source(clocked),
                ..Default::default()
            }],
            ..Default::default()
        };
        db.add(&mut clock).await.unwrap();
        let mut template = MusicTemplate {
            station_id: station,
            code: "BLOC".into(),
            name: "Bloc".into(),
            slots: vec![MusicTemplateSlot {
                source: source(sequenced),
                ..Default::default()
            }],
            ..Default::default()
        };
        db.add(&mut template).await.unwrap();
        let row = db.query::<Category>().filter("`Id` = ?", params![child]);
        row.update("`ParentId` = ?", params![parent]).await.unwrap();
    }

    let blockers = service.category_delete_blockers(station).await.unwrap();
    let mut blocked: Vec<i32> = blockers.keys().copied().collect();
    blocked.sort_unstable();
    assert_eq!(blocked, [full, missing, clocked, sequenced, rooted, parent]);
    for (id, reason) in [
        (full, "porte encore 1 élément"),
        (missing, "porte encore 1 élément"), // un fichier manquant garde sa fiche, donc sa catégorie
        (clocked, "horloges MATIN"),
        (sequenced, "séquences BLOC"),
        (rooted, "racine de scan"),
        (parent, "sous-catégories"),
    ] {
        assert_eq!(blockers[&id].len(), 1);
        assert!(blockers[&id][0].contains(reason), "{:?}", blockers[&id]);
    }
    let categories = service.categories(station).await.unwrap();
    let listed = categories.iter().find(|c| c.id == missing).unwrap();
    assert_eq!(listed.item_count, 0, "la liste ne compte que les éléments présents");

    // Le refus du service reprend la même phrase que celle affichée à côté du bouton grisé.
    for (id, reasons) in &blockers {
        assert_eq!(refused(service.delete_category(station, *id).await), reasons[0]);
    }
    assert!(service.delete_category(station, free).await.unwrap());
    let gone = service.delete_category(station, child).await.unwrap();
    assert!(gone, "une sous-catégorie vide part ; son parent devient supprimable");
    assert!(!service.category_delete_blockers(station).await.unwrap().contains_key(&parent));
    assert!(!service.delete_category(station, free).await.unwrap(), "déjà supprimée");
    let elsewhere = service.delete_category(station + 1000, full).await.unwrap();
    assert!(!elsewhere, "une autre station ne voit pas la catégorie");
}

#[tokio::test]
async fn web_roots_stay_under_the_media_mount_while_the_command_line_keeps_its_freedom() {
    let database = TestDatabase::new().await;
    let station = demo(&database.db).await;
    let folder = TempDir::new("admin-svc");
    let jingles = folder.join("jingles");
    std::fs::create_dir(&jingles).unwrap();
    let mount = Some(folder.path());
    let jingles = jingles.to_str().unwrap();
    let service = MediaAdminService::new(&database.db);

    let resolve = |path: &str| MediaAdminService::resolve_root_path(path, mount);
    assert_eq!(resolve("jingles").unwrap(), jingles);
    assert_eq!(resolve(&format!("{jingles}/")).unwrap(), jingles);
    invalid(resolve("../ailleurs"));
    invalid(resolve(&format!("{}-voisin", folder.text()))); // préfixe commun n'est pas « dessous »
    invalid(resolve(" "));

    let add = async |path: &str, recursive, kind, category: Option<&str>, mount: Option<&Path>| {
        service.add_root(station, path, recursive, kind, category, mount).await
    };
    let root = add("jingles", false, ItemKind::Jingle, None, mount).await.unwrap();
    assert_eq!(root.path, jingles);
    refused(add(jingles, true, ItemKind::Jingle, None, mount).await);
    assert!(invalid(add("absent", true, ItemKind::Music, None, mount).await).contains("introuvable"));
    invalid(add("jingles2", true, ItemKind::Music, Some("INCONNUE"), mount).await);
    // Ligne de commande (sans point de montage impose) : chemin rendu absolu, dossier pas encore cree accepte.
    let later = folder.join("plus-tard");
    let later = later.to_str().unwrap();
    let cli = add(later, true, ItemKind::Music, None, None).await.unwrap();
    assert_eq!(cli.path, later);
    // Corrige : la meme racine avec une barre finale passait pour une autre.
    refused(add(&format!("{later}/"), true, ItemKind::Music, None, None).await);

    assert!(service.set_root_enabled(station, root.id, false).await.unwrap());
    let enabled = service.enabled_roots(station).await.unwrap();
    assert_eq!(enabled.iter().map(|r| r.id).collect::<Vec<_>>(), [cli.id]);
    assert_eq!(service.remove_root(station, cli.id).await.unwrap().unwrap().path, cli.path);
    assert!(service.remove_root(station, cli.id).await.unwrap().is_none());
}
