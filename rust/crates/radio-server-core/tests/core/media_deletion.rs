//! Porte de `MediaDeletionTests.cs`, moins le remplacement des lignes des heures a venir (programmation) et le fichier verrouille (Windows).
//! Suppression definitive dans la mediatheque (contrat 1.24, complement ADR-0035 du 2026-11-07) sur une racine temporaire.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use chrono::{NaiveDate, TimeDelta};
use radio_automation::EntryTiming;
use radio_automation::actions::{ActionList, PlayoutAction};
use radio_automation::cartwall::{CartCell, CartwallLayout};
use radio_contracts::{
    ClockSlotKind, DateTime, InsertPosition, ItemKind, MediaDeleteRequest, MediaDeleteResultDto, MediaDeletedDto, MediaFileOutcome,
};
use radio_server_core::reporting::ReportService;
use radio_server_core::{DeletionAuthor, LivePlaylistEntry};
use radio_server_data::{
    AdCampaign, AsRunEntry, AuditRow, CartwallLayoutRow, Clock, ClockSlot, EventRow, MediaItem, PlaylistEntryRow, ScanRoot,
    VirtualFolderItem, hash_path, params,
};

use super::shelf::Shelf;
use crate::common::{TempDir, add_station, sql};

struct Fixture {
    shelf: Shelf,
    dir: TempDir,
    root: PathBuf,
    other: i32,
}

impl Fixture {
    async fn new() -> Self {
        let shelf = Shelf::new().await;
        let other = add_station(shelf.db(), "AUTRE").await;
        let dir = TempDir::new("delete");
        let root = dir.join("musique");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(dir.join("ailleurs")).unwrap();
        let mut row = ScanRoot {
            station_id: shelf.station,
            path: root.to_str().unwrap().into(),
            ..Default::default()
        };
        shelf.db().context().add(&mut row).await.unwrap();
        Fixture { shelf, dir, root, other }
    }

    /// Une fiche dont le fichier existe, sous la racine.
    async fn item(&self, artist: &str, title: &str) -> i64 {
        self.item_at(artist, title, &format!("{artist} - {title}.mp3"), ItemKind::Music)
            .await
    }

    async fn item_at(&self, artist: &str, title: &str, file: &str, kind: ItemKind) -> i64 {
        let path = self.root.join(file);
        std::fs::write(&path, [1, 2, 3, 4]).unwrap();
        self.shelf.add_item(self.record(artist, title, path.to_str().unwrap(), kind)).await
    }

    fn record(&self, artist: &str, title: &str, path: &str, kind: ItemKind) -> MediaItem {
        MediaItem {
            artist: artist.into(),
            file_path: path.into(),
            file_path_hash: hash_path(path),
            duration_ms: 200_000,
            auto_cue_out_ms: Some(200_000),
            ..self.shelf.item(title, None, kind)
        }
    }

    async fn delete(&self, ids: &[i64], confirmed: bool) -> MediaDeleteResultDto {
        let request = MediaDeleteRequest {
            ids: ids.to_vec(),
            confirmed,
        };
        let author = DeletionAuthor {
            user: "prog".into(),
            remote: Some("10.0.0.5".into()),
            from: Some("STUDIO-1".into()),
        };
        let service = self.shelf.deletion();
        service.delete(self.shelf.station, &request, &author).await.unwrap()
    }

    async fn audits(&self) -> Vec<AuditRow> {
        let mut db = self.shelf.db().context();
        let rows = db.query::<AuditRow>().filter("`Action` = ?", params!["media.delete"]);
        rows.to_list().await.unwrap()
    }

    async fn known(&self, station: i32) -> i64 {
        let mut db = self.shelf.db().context();
        let rows = db.query::<MediaItem>().filter("`StationId` = ?", params![station]);
        rows.count().await.unwrap()
    }
}

fn reasons(result: &MediaDeleteResultDto) -> HashMap<i64, &str> {
    result.refused.iter().map(|r| (r.id, r.reason.as_str())).collect()
}

#[tokio::test]
async fn preview_writes_nothing_then_confirmed_deletion_removes_record_and_file_and_keeps_the_history() {
    let f = Fixture::new().await;
    let id = f.item("Angèle", "Bruxelles").await;
    let db = f.shelf.db();
    sql(db, "UPDATE `MediaItems` SET `Author` = 'A. Van Laeken', `Isrc` = 'BEA011800001'").await;
    let path = f.root.join("Angèle - Bruxelles.mp3");
    let aired = DateTime::utc(2026, 9, 21, 6, 0, 0);
    let mut member = VirtualFolderItem {
        virtual_folder_id: f.shelf.folder_in(f.shelf.station, "Été").await,
        media_item_id: id,
        ..Default::default()
    };
    db.context().add(&mut member).await.unwrap();
    let mut play = AsRunEntry {
        station_id: f.shelf.station,
        media_item_id: Some(id),
        title: "Bruxelles".into(),
        artist: "Angèle".into(),
        started_at_utc: aired,
        played_ms: 190_000,
        client_key: "k1".into(),
        ..Default::default()
    };
    db.context().add(&mut play).await.unwrap();

    let preview = f.delete(&[id], false).await;
    assert!(!preview.applied);
    assert_eq!(preview.deletable, 1);
    assert_eq!(preview.confirm_question.unwrap(), "Supprimer « Angèle — Bruxelles » ?");
    let detail = preview.confirm_detail.unwrap();
    for part in ["Suppression définitive", "rien ne pourra être annulé", "L'historique de diffusion"] {
        assert!(detail.contains(part), "{detail}");
    }
    assert!(path.exists(), "l'apercu n'ecrit rien");
    assert_eq!(f.known(f.shelf.station).await, 1);

    let done = f.delete(&[id], true).await;
    assert!(done.applied);
    let expected = MediaDeletedDto {
        id,
        label: "Angèle — Bruxelles".into(),
        file_path: path.to_str().unwrap().into(),
        file: MediaFileOutcome::Deleted,
    };
    assert_eq!(done.deleted, [expected]);
    assert_eq!(
        std::fs::read_dir(&f.root).unwrap().count(),
        0,
        "le fichier part avec la fiche, rien ne reste a l'ecart"
    );
    assert_eq!(f.known(f.shelf.station).await, 0);
    assert!(!db.context().query::<VirtualFolderItem>().any().await.unwrap());
    let kept = db.context().query::<AsRunEntry>().first().await.unwrap().unwrap();
    assert_eq!(kept.title, "Bruxelles", "l'as-run n'est jamais supprime");
    assert_eq!(
        (kept.author.as_deref(), kept.isrc.as_deref()),
        (Some("A. Van Laeken"), Some("BEA011800001"))
    );
    let audits = f.audits().await;
    assert_eq!(audits.len(), 1);
    assert_eq!((audits[0].user.as_str(), audits[0].success), ("prog", true));
    assert_eq!(audits[0].remote_address.as_deref(), Some("10.0.0.5"));
    let details = audits[0].details.as_deref().unwrap();
    for part in [&format!("#{id}"), "Angèle — Bruxelles", path.to_str().unwrap(), "fichier supprimé"] {
        assert!(details.contains(part), "{details}");
    }
    let asked = f.shelf.scheduler.0.lock().unwrap().clone();
    assert_eq!(asked.len(), 1, "les heures a venir sont revues une fois");
    assert_eq!(asked[0].items, HashMap::from([(id, None)]));
    assert_eq!(
        (asked[0].edited_by.as_deref(), asked[0].edited_from.as_deref()),
        (Some("prog"), Some("STUDIO-1"))
    );

    // Les releves gardent titre, artiste et droits de l'element supprime.
    let hour = TimeDelta::hours(1);
    let reports = ReportService::new(db);
    let (_, lines) = reports.query(f.shelf.station, aired - hour, aired + hour, None).await.unwrap();
    assert_eq!(lines.len(), 1);
    assert_eq!((lines[0].title.as_str(), lines[0].artist.as_str()), ("Bruxelles", "Angèle"));
    assert_eq!(
        (lines[0].author.as_deref(), lines[0].isrc.as_deref()),
        (Some("A. Van Laeken"), Some("BEA011800001"))
    );
    assert_eq!(lines[0].duration_ms, 200_000);

    // Deja supprime : inconnu, rien a faire.
    let again = f.delete(&[id], true).await;
    assert_eq!(again.ignored, 1);
    assert!(again.deleted.is_empty());
}

#[tokio::test]
async fn shared_missing_outside_and_fileless_items_lose_their_record_only_and_a_duplicate_copy_takes_over() {
    let f = Fixture::new().await;
    let shared = f.item_at("Commun", "Partagé", "Commun - Partage.mp3", ItemKind::Music).await;
    let shared_path = f.root.join("Commun - Partage.mp3");
    // Meme fichier lu par une autre station.
    let twin = MediaItem {
        station_id: f.other,
        ..f.record("Commun", "Partagé", shared_path.to_str().unwrap(), ItemKind::Music)
    };
    f.shelf.add_item(twin).await;
    let absent = f.root.join("absent.mp3");
    let missing = f.record("Perdu", "Absent", absent.to_str().unwrap(), ItemKind::Music);
    let missing = f.shelf.add_item(missing).await;
    let outside_path = f.dir.write("ailleurs/hors.mp3", [1, 2]);
    let outside = f.record("Hors", "Racine", outside_path.to_str().unwrap(), ItemKind::Music);
    let outside = f.shelf.add_item(outside).await;
    let stream = f.record("Radio", "Relais", "https://flux.example/live", ItemKind::Stream);
    let stream = f.shelf.add_item(stream).await;
    let original = f.item("Double", "Original").await;
    let copy = f.item_at("Double", "Copie", "copie.mp3", ItemKind::Music).await;
    sql(
        f.shelf.db(),
        &format!("UPDATE `MediaItems` SET `DuplicateOfId` = {original} WHERE `Id` = {copy}"),
    )
    .await;
    let ids = [shared, missing, outside, stream, original];

    let preview = f.delete(&ids, false).await;
    assert_eq!(preview.confirm_question.unwrap(), "Supprimer ces 5 éléments ?");
    assert!(preview.confirm_detail.unwrap().contains("2 fichiers seront gardés"));

    let done = f.delete(&ids, true).await;
    let mut outcomes: Vec<_> = done.deleted.iter().map(|d| (d.id, d.file)).collect();
    outcomes.sort_by_key(|(id, _)| *id);
    let expected = [
        (shared, MediaFileOutcome::KeptShared),
        (missing, MediaFileOutcome::AlreadyMissing),
        (outside, MediaFileOutcome::KeptOutside),
        (stream, MediaFileOutcome::NoFile),
        (original, MediaFileOutcome::Deleted),
    ];
    assert_eq!(outcomes, expected);
    assert!(shared_path.exists(), "l'autre station lit toujours ce fichier");
    assert!(outside_path.exists(), "le serveur n'efface rien hors de la mediatheque");
    assert!(
        f.root.join("copie.mp3").exists(),
        "la copie d'un doublon est une autre fiche, avec son propre fichier"
    );
    let notes = done.notes.unwrap().join("\n");
    for part in ["la station AUTRE", "hors des dossiers", &format!("#{copy}")] {
        assert!(notes.contains(part), "{notes}");
    }
    assert_eq!(f.known(f.other).await, 1, "la fiche de l'autre station reste");
    assert_eq!(
        f.shelf.read(copy).await.duplicate_of_id,
        None,
        "la copie prend le relais, comme apres un nouveau scan"
    );
    assert_eq!(f.audits().await.iter().filter(|a| a.success).count(), 5);
}

#[tokio::test]
async fn items_on_air_loaded_or_pending_in_the_playlist_are_refused_with_the_reason() {
    let f = Fixture::new().await;
    let playing = f.item("A", "Antenne").await;
    let loaded = f.item("B", "Deck").await;
    let queued = f.item("C", "Suite").await;
    let voice = f.item_at("D", "Voix", "voix.mp3", ItemKind::Voicetrack).await;
    let played = f.item("E", "Passé").await;
    let live_only = f.item("F", "Mémoire").await;
    let mut db = f.shelf.db().context();
    for (id, media, status) in [(1, played, 3), (2, playing, 2), (3, loaded, 1), (4, queued, 0)] {
        let mut row = PlaylistEntryRow {
            id,
            station_id: f.shelf.station,
            sequence: id as i32,
            media_item_id: Some(media),
            status,
            overlay_media_item_id: (status == 0).then_some(voice),
            ..Default::default()
        };
        db.add(&mut row).await.unwrap();
    }
    // Playlist en memoire de ce processus, en avance sur la base (ecriture differee).
    let live = move || {
        Some(vec![LivePlaylistEntry {
            media_item_id: Some(live_only),
            overlay_media_item_id: None,
            status: 0,
        }])
    };
    let service = f.shelf.deletion_with(Some(Arc::new(live)));
    let request = MediaDeleteRequest {
        ids: vec![playing, loaded, queued, voice, played, live_only],
        confirmed: true,
    };
    let result = service.delete(f.shelf.station, &request, &DeletionAuthor::default()).await.unwrap();
    let deleted: Vec<i64> = result.deleted.iter().map(|d| d.id).collect();
    assert_eq!(deleted, [played]);
    let reasons = reasons(&result);
    for (id, start) in [
        (playing, "est à l'antenne"),
        (loaded, "est chargé dans un deck"),
        (queued, "est à venir dans la playlist d'antenne"),
        (voice, "est une voix posée"),
        (live_only, "est à venir dans la playlist d'antenne"),
    ] {
        assert!(reasons[&id].starts_with(start), "{}", reasons[&id]);
    }
    assert!(f.root.join("A - Antenne.mp3").exists());
    assert_eq!(f.known(f.shelf.station).await, 5);
    assert_eq!(f.audits().await.iter().filter(|a| !a.success).count(), 5, "chaque refus est trace");
}

#[tokio::test]
async fn clock_slots_campaigns_cartwall_and_actions_protect_their_items() {
    let f = Fixture::new().await;
    let station_id = f.shelf.station;
    let jingle = f.item_at("", "Top horaire", "top.mp3", ItemKind::Jingle).await;
    let spot = f.item_at("Garage Martin", "Spot automne", "spot.mp3", ItemKind::Ad).await;
    let cart = f.item_at("", "Applause", "applause.mp3", ItemKind::Jingle).await;
    let inserted = f.item_at("", "Météo", "meteo.mp3", ItemKind::News).await;
    let free = f.item("Libre", "Rien").await;
    let mut db = f.shelf.db().context();
    let mut clock = Clock {
        station_id,
        code: "MATIN".into(),
        name: "Matin".into(),
        slots: vec![ClockSlot {
            kind: ClockSlotKind::Item,
            media_item_id: Some(jingle),
            ..Default::default()
        }],
        ..Default::default()
    };
    db.add(&mut clock).await.unwrap();
    let mut campaign = AdCampaign {
        station_id,
        name: "Automne".into(),
        media_item_id: spot,
        start_date: NaiveDate::from_ymd_opt(2026, 10, 1).unwrap(),
        end_date: NaiveDate::from_ymd_opt(2026, 10, 31).unwrap(),
        ..Default::default()
    };
    db.add(&mut campaign).await.unwrap();
    let mut layout = CartwallLayout::standard();
    layout.pages[0].name = "HABILLAGE".into();
    layout.pages[0].set(CartCell {
        label: "Applause".into(),
        media_item_id: Some(cart),
        ..CartCell::empty(2)
    });
    let mut row = CartwallLayoutRow {
        station_id,
        json: layout.to_json(),
        ..Default::default()
    };
    db.add(&mut row).await.unwrap();
    let insert = PlayoutAction::InsertMedia {
        media_item_id: Some(inserted),
        file_path: None,
        position: InsertPosition::default(),
        timing: EntryTiming::default(),
        offset_seconds: 0,
    };
    let mut event = EventRow {
        station_id,
        name: "Météo 7h".into(),
        actions_xml: ActionList::new(None, vec![insert]).to_xml().unwrap(),
        ..Default::default()
    };
    db.add(&mut event).await.unwrap();
    let ids = [jingle, spot, cart, inserted, free];

    let preview = f.delete(&ids, false).await;
    assert_eq!(preview.deletable, 1);
    assert_eq!(preview.confirm_question.as_deref(), Some("Supprimer « Libre — Rien » ?"));
    assert!(
        preview
            .confirm_detail
            .as_deref()
            .unwrap()
            .contains("4 éléments ne seront pas supprimés")
    );
    let reasons = reasons(&preview);
    assert_eq!(
        reasons[&jingle],
        "est un élément fixe de l'horloge MATIN : changez ce créneau d'abord"
    );
    assert!(reasons[&spot].starts_with("est le spot de la campagne « Automne »"));
    assert_eq!(
        reasons[&cart],
        "est sur le cartwall (page « HABILLAGE », touche 3) : videz ce cart d'abord"
    );
    assert_eq!(
        reasons[&inserted],
        "est inséré par l'événement « Météo 7h » : changez cette action d'abord"
    );

    let done = f.delete(&ids, true).await;
    assert_eq!(done.deleted.iter().map(|d| d.id).collect::<Vec<_>>(), [free]);
    let campaigns = db.query::<AdCampaign>().count().await.unwrap();
    assert_eq!(campaigns, 1, "jamais de campagne supprimee en silence par la cascade");
    assert_eq!(f.known(station_id).await, 4);
}
