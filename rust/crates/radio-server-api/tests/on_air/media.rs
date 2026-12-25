//! Mediatheque et programmation devant la station : recherche, fichier, marqueurs, ajout, retrait, suppression, log et cartwall.

use std::path::Path;

use radio_automation::cartwall::CartwallLayout;
use radio_contracts::{
    GenerationReportDto, ItemKind, LogHourDto, MediaCueDto, MediaDeleteResultDto, MediaDetailDto, MediaFileOutcome, MediaItemDto,
    MediaPageDto, MediaTreeDto, MediaUploadResultDto,
};
use radio_server_api::http::url::escape;
use radio_server_core::scheduling::SchedulingService;
use radio_server_data::{Category, MediaItem, ScanRoot, hash_path, params};
use serde_json::json;

use super::common::Http;
use super::{S, World, assert_audited, wav};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn search_download_with_a_range_and_cue_editing() {
    let world = World::new().await;
    let id = world.media_id;
    let julie = world.login("julie").await;
    let found: Vec<MediaItemDto> = julie.get(&format!("{S}/media/search?q=chanson&take=3")).await.dto();
    assert_eq!(found.len(), 3);
    assert!(found.iter().all(|m| m.artist == "Groupe"));

    let file = format!("/api/media/{id}/file");
    let stored = std::fs::read(world.dir().join("titre.bin")).unwrap();
    assert_eq!(julie.get(&file).await.body, stored);
    let partial = julie.with("Range", "bytes=1000-1999").get(&file).await;
    assert_eq!(partial.status, 206, "le cache local reprend un telechargement interrompu");
    assert_eq!(partial.body, stored[1000..2000]);

    let route = format!("/api/media/{id}/cues");
    let cues: MediaCueDto = julie.get(&route).await.dto();
    assert_eq!(cues.title, "Titre");
    let manual = json!({ "cueInMs": 500, "cueOutMs": 170_000, "introEndMs": 12_000, "outroStartMs": 160_000, "segueMs": 168_000 });
    let saved: MediaCueDto = julie.put(&route, manual).await.dto();
    assert_eq!(saved.effective.cue_in_ms, 500);
    let backwards = json!({ "cueInMs": 170_000, "cueOutMs": 500 });
    julie.put(&route, backwards).await.refusal(400);
    assert_eq!(julie.get("/api/media/999999/cues").await.status, 404);
    let visitor = world.login("visiteur").await;
    visitor.put(&route, json!({ "cueInMs": 0 })).await.refusal(403);
    world.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_log_and_the_cartwall_go_through_the_api() {
    let world = World::new().await;
    let service = SchedulingService::new(world.bench.database.db.clone());
    service.create_default_programming(world.bench.station_id, "STD").await.unwrap();
    let admin = world.login("admin").await;
    let generate = json!({ "fromUtc": "2026-09-22T00:00:00Z", "toUtc": "2026-09-22T02:00:00Z", "overwrite": true });
    let report: GenerationReportDto = admin.post(&format!("{S}/log/generate"), generate.clone()).await.dto();
    assert_eq!(report.hours_generated, 2);
    let hours = format!("{S}/log/hours?from=2026-09-22T00:00:00Z&to=2026-09-22T02:00:00Z&entries=true");
    let hours: Vec<LogHourDto> = admin.get(&hours).await.dto();
    assert_eq!(hours.len(), 2);
    let entry = hours[0].entries[1].id;
    let after: LogHourDto = admin.post(&format!("{S}/log/entries/{entry}/replace"), json!({})).await.dto();
    assert_ne!(after.entries[1].id, entry);
    let gone = after.entries[2].id;
    let removed: LogHourDto = admin.delete(&format!("{S}/log/entries/{gone}")).await.dto();
    assert_eq!(removed.entries.len(), after.entries.len() - 1);

    let route = format!("{S}/cartwall");
    let mut layout = CartwallLayout::from_json(&admin.get(&route).await.text()).unwrap();
    layout.pages[0].name = "API".into();
    let saved = admin.send("PUT", &route, "application/json", layout.to_json()).await;
    assert!(saved.status < 300, "{} {}", saved.status, saved.text());
    let layout = CartwallLayout::from_json(&admin.get(&route).await.text()).unwrap();
    assert_eq!(layout.pages[0].name, "API");

    let julie = world.login("julie").await;
    julie.post(&format!("{S}/log/generate"), generate).await.refusal(403);
    world.stop().await;
}

async fn upload(http: &Http, file: &Path, category: i32, name: &str, more: &str) -> super::common::wire::Answer {
    let bytes = std::fs::read(file).unwrap();
    let target = format!(
        "{S}/media/upload?categoryId={category}&fileName={}&length={}{more}",
        escape(name),
        bytes.len()
    );
    http.send("POST", &target, "application/octet-stream", bytes).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn uploading_putting_out_of_rotation_and_restoring() {
    let world = World::new().await;
    let station_id = world.bench.station_id;
    let root = world.dir().join("classiques");
    std::fs::create_dir(&root).unwrap();
    let mut db = world.bench.database.db.context();
    let mut classics = Category {
        station_id,
        code: "CLASSIQUES".into(),
        name: "Classiques".into(),
        kind: ItemKind::Music,
        ..Default::default()
    };
    db.add(&mut classics).await.unwrap();
    let mut stored = ScanRoot {
        station_id,
        path: root.display().to_string(),
        default_category_id: Some(classics.id),
        ..Default::default()
    };
    db.add(&mut stored).await.unwrap();
    let (category, name) = (classics.id, "Angele - Bruxelles.wav");
    let local = wav(world.dir().join(name), 2, 0.3);

    // Un animateur ne peut ni ajouter ni jeter.
    let julie = world.login("julie").await;
    upload(&julie, &local, category, name, "").await.refusal(403);
    julie.delete(&format!("{S}/media/{}", world.media_id)).await.refusal(403);

    let prog = world.login("prog").await;
    let tags = format!(
        "&keepFileTags=false&title={}&artist={}",
        escape("Bruxelles je t'aime"),
        escape("Angèle")
    );
    let result: MediaUploadResultDto = upload(&prog, &local, category, name, &tags).await.dto();
    assert!(result.created);
    assert_eq!(Path::new(&result.stored_path), root.join(name));
    assert!(root.join(name).exists());
    let item = &result.item;
    assert_eq!((&*item.title, &*item.artist), ("Bruxelles je t'aime", "Angèle"));
    assert_eq!(item.category_id, Some(category));
    assert!((1900..=2100).contains(&item.duration_ms), "analyse faite a la reception");
    assert!(item.comment.as_deref().unwrap().contains("Ajouté depuis le poste par prog"));
    let id = item.id;
    let detail: MediaDetailDto = prog.get(&format!("/api/media/{id}/detail")).await.dto();
    assert_eq!(detail.file_path, result.stored_path);

    // Meme contenu renvoye : pas de doublon.
    let again: MediaUploadResultDto = upload(&prog, &local, category, "encore.wav", "").await.dto();
    assert_eq!((again.created, again.item.id), (false, id));
    assert!(again.warning.unwrap().contains("déjà présent"));
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
    upload(&prog, &local, 99_999, "x.wav", "").await.refusal(400);

    // Ancienne corbeille, gardee pour les postes de moins de 1.24 : le fichier reste.
    let route = format!("{S}/media/{id}");
    let page = async |filter: String| prog.get(&format!("{S}/media/page?{filter}")).await.dto::<MediaPageDto>().items;
    let active = format!("category={category}");
    assert!(prog.delete(&route).await.dto::<bool>());
    assert!(!prog.delete(&route).await.dto::<bool>(), "deja a la corbeille");
    assert!(root.join(name).exists(), "DELETE ne supprime jamais le fichier");
    assert!(page(active.clone()).await.is_empty());
    let trash: Vec<i64> = page("filter=trash".into()).await.iter().map(|m| m.id).collect();
    assert_eq!(trash, [id]);
    let tree: MediaTreeDto = prog.get(&format!("{S}/media/tree")).await.dto();
    assert!(tree.nodes.iter().any(|n| n.key == "trash" && n.count == 1));
    let restore = format!("{route}/restore");
    assert!(prog.post(&restore, json!(null)).await.dto::<bool>());
    assert!(!prog.post(&restore, json!(null)).await.dto::<bool>(), "deja actif");
    assert_eq!(page(active).await.len(), 1);
    prog.delete(&format!("{S}/media/999999")).await.refusal(404);

    let uploads = world.audit("media.upload").await;
    assert_audited(&uploads, "prog", true, |d| d.contains("créé"));
    assert_audited(&uploads, "prog", false, |_| true);
    assert_audited(&world.audit("media.trash").await, "prog", true, |_| true);
    assert_audited(&world.audit("media.restore").await, "prog", true, |_| true);
    world.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleting_previews_then_deletes_for_good_and_an_older_poste_only_puts_out_of_rotation() {
    let world = World::new().await;
    let station_id = world.bench.station_id;
    let root = world.dir().join("suppression");
    std::fs::create_dir(&root).unwrap();
    let mut db = world.bench.database.db.context();
    let mut watched = ScanRoot {
        station_id,
        path: root.display().to_string(),
        ..Default::default()
    };
    db.add(&mut watched).await.unwrap();
    let mut item = async |file: &str, title: &str, artist: &str| {
        let path = root.join(file);
        std::fs::write(&path, [1, 2, 3]).unwrap();
        let text = path.display().to_string();
        let mut item = MediaItem {
            station_id,
            title: title.into(),
            artist: artist.into(),
            file_path_hash: hash_path(&text),
            file_path: text,
            duration_ms: 100_000,
            search_text: format!("{artist} {title}"),
            ..Default::default()
        };
        db.add(&mut item).await.unwrap();
        (item.id, path)
    };
    let (a, file_a) = item("a.mp3", "Effacé", "Groupe A").await;
    let (b, file_b) = item("b.mp3", "Gardé", "Groupe B").await;
    let route = format!("{S}/media/delete");
    let confirmed = json!({ "ids": [a], "confirmed": true });

    let julie = world.login("julie").await;
    julie.post(&route, confirmed.clone()).await.refusal(403);
    let prog = world.login("prog").await;
    let preview: MediaDeleteResultDto = prog.post(&route, json!({ "ids": [a] })).await.dto();
    assert!(!preview.applied && file_a.exists());
    assert_eq!(preview.confirm_question.as_deref(), Some("Supprimer « Groupe A — Effacé » ?"));
    let done: MediaDeleteResultDto = prog.post(&route, confirmed).await.dto();
    assert!(done.applied && !file_a.exists());
    let files: Vec<MediaFileOutcome> = done.deleted.iter().map(|d| d.file).collect();
    assert_eq!(files, [MediaFileOutcome::Deleted]);
    assert_eq!(prog.get(&format!("/api/media/{a}/detail")).await.status, 404);
    prog.post(&route, json!({ "ids": [], "confirmed": true })).await.refusal(400);

    // Un poste de contrat 1.23 qui « supprime » garde son ancien geste, reversible.
    let old = prog.with("X-Radio-Contract", "1.23");
    let enabled = async || {
        let mut db = world.bench.database.db.context();
        let row = db.query::<MediaItem>().filter("`Id` = ?", params![b]).first().await;
        row.unwrap().unwrap().is_enabled
    };
    assert!(old.delete(&format!("{S}/media/{b}")).await.dto::<bool>());
    assert!(file_b.exists(), "un ancien poste ne declenche jamais de suppression definitive");
    assert!(!enabled().await);
    assert_eq!(old.post(&format!("{S}/media/{b}/restore"), json!({})).await.status, 200);
    assert!(enabled().await, "remis en diffusion");

    let path = file_a.display().to_string();
    assert_audited(&world.audit("media.delete").await, "prog", true, |d| {
        d.contains("Groupe A — Effacé") && d.contains(&path)
    });
    assert_audited(&world.audit("media.trash").await, "prog", true, |d| {
        d.contains("Groupe B") && d.contains("1.23")
    });
    world.stop().await;
}
