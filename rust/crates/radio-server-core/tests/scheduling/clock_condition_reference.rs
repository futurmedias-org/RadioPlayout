//! Ce qu'un cas d'un creneau « Condition » cite est aussi protege que ce qu'un creneau ordinaire cite (contrat 1.30, complement ADR-0011 du 2026-11-11) : les cinq
//! controles de reference lisent la table des cas. Suppression d'un media (element fixe d'un cas), d'une categorie et d'un dossier (source d'un cas), purge des voice
//! tracks, question posee avant un deplacement qui viderait la source d'un cas.

use std::path::Path;
use std::sync::Arc;

use chrono::TimeDelta;
use radio_contracts::{
    ClockSlotBranchDto, ClockSlotDto, ClockSlotKind, DateTime, ItemKind, MediaDeleteRequest, MediaDeleteResultDto, MediaMoveRequest,
    PickSourceDto, clock_conditions,
};
use radio_server_core::administration::MediaAdminService;
use radio_server_core::scheduling::SchedulingService;
use radio_server_core::voice_tracking::VoiceTrackService;
use radio_server_core::{DeletionAuthor, MediaDeletionService, MediaLibraryService};
use radio_server_data::{Category, MediaItem, RadioDb, VirtualFolder, VirtualFolderItem, params};

use super::common::{TempDir, TestDatabase, add_station, item, refused};
use super::data::*;

struct Radio {
    database: TestDatabase,
    dir: TempDir,
    service: SchedulingService,
    station: i32,
    music: i32,
    liners: i32,
    unused: i32,
    folder: i32,
    jingle: i64,
    free: i64,
    voice: i64,
    folder_item: i64,
    liner_ids: Vec<i64>,
}

fn case(from_hour: i32, kind: ClockSlotKind, media_item_id: Option<i64>, source: Option<PickSourceDto>) -> ClockSlotBranchDto {
    ClockSlotBranchDto {
        days_mask: WEEK_DAYS,
        from_minute: from_hour * 60,
        to_minute: from_hour * 60 + 60,
        kind: Some(kind),
        media_item_id,
        source,
        ..Default::default()
    }
}

impl Radio {
    /// Chaque reference n'est citee que par un cas de l'horloge JOUR, jamais par un creneau ordinaire.
    async fn new() -> Self {
        let database = TestDatabase::new().await;
        let dir = TempDir::new("condition-ref");
        let station = add_station(&database.db, "RADIO").await;
        let category = async |code, name, kind| kind_category(&database.db, station, code, name, kind, None).await;
        let music = category("MUS", "Musique", ItemKind::Music).await;
        let liners = category("LIN", "Liners", ItemKind::Sweeper).await;
        let unused = category("RESERVE", "Réserve", ItemKind::Music).await;
        let mut db = database.db.context();
        let mut folder = VirtualFolder {
            station_id: station,
            name: "Sélection".into(),
            path: "/Sélection".into(),
            ..Default::default()
        };
        db.add(&mut folder).await.unwrap();

        let media = |title: &str, kind, category_id| MediaItem {
            category_id,
            kind,
            duration_ms: 10_000,
            ..item(station, "", title, &format!("/m/{title}.wav"))
        };
        let voice = |title: &str, name: &str| {
            let path = dir.write(&format!("vt/{name}.wav"), [1, 2, 3, 4]);
            MediaItem {
                kind: ItemKind::Voicetrack,
                duration_ms: 10_000,
                added_at: DateTime::utc_now() - TimeDelta::days(40),
                ..item(station, "", title, path.to_str().unwrap())
            }
        };
        let mut items = vec![
            media("Jingle matin", ItemKind::Jingle, None),
            media("Jingle libre", ItemKind::Jingle, None),
            voice("Voix du matin", "matin"),
            voice("Voix oubliée", "oubliee"),
            media("Titre choisi", ItemKind::Music, Some(music)),
            media("Liner 1", ItemKind::Sweeper, Some(liners)),
            media("Liner 2", ItemKind::Sweeper, Some(liners)),
        ];
        items.extend((0..3).map(|i| media(&format!("Titre {i}"), ItemKind::Music, Some(music))));
        db.add_range(&mut items).await.unwrap();
        let mut member = VirtualFolderItem {
            virtual_folder_id: folder.id,
            media_item_id: items[4].id,
            ..Default::default()
        };
        db.add(&mut member).await.unwrap();
        let radio = Radio {
            service: SchedulingService::new(database.db.clone()),
            station,
            music,
            liners,
            unused,
            folder: folder.id,
            jingle: items[0].id,
            free: items[1].id,
            voice: items[2].id,
            folder_item: items[4].id,
            liner_ids: vec![items[5].id, items[6].id],
            dir,
            database,
        };
        let from_folder = with(PickSourceDto::default(), |s| s.virtual_folder_id = Some(radio.folder));
        let (fixed, drawn) = (ClockSlotKind::Item, ClockSlotKind::Pick);
        let cases = vec![
            case(6, fixed, Some(radio.jingle), None),
            case(7, drawn, None, Some(src_dto(radio.unused))),
            case(8, drawn, None, Some(from_folder)),
            case(9, drawn, None, Some(src_dto(radio.liners))),
            case(10, fixed, Some(radio.voice), None),
        ];
        radio.save_clock(cases).await;
        radio
    }

    fn db(&self) -> &RadioDb {
        &self.database.db
    }

    async fn save_clock(&self, cases: Vec<ClockSlotBranchDto>) {
        let slots = vec![
            ClockSlotDto {
                kind: ClockSlotKind::Marker,
                timing: 1,
                ..Default::default()
            },
            ClockSlotDto {
                kind: ClockSlotKind::Condition,
                label: Some("Selon l'heure".into()),
                branches: Some(cases),
                ..Default::default()
            },
            ClockSlotDto {
                kind: ClockSlotKind::Fill,
                label: Some("Musique".into()),
                source: src_dto(self.music),
                ..Default::default()
            },
        ];
        let clock = clock_dto(self.station, "JOUR", "Journée", slots);
        self.service.save_clock(&clock, None).await.unwrap();
    }

    /// La meme horloge, dont le creneau Condition ne cite plus rien.
    async fn forget_references(&self) {
        self.save_clock(vec![clock_conditions::otherwise(None, None, None, None)]).await;
    }

    async fn delete(&self, ids: &[i64], confirmed: bool) -> MediaDeleteResultDto {
        let deletion = MediaDeletionService::new(self.db(), Arc::new(self.service.clone()), [], None);
        let request = MediaDeleteRequest {
            ids: ids.to_vec(),
            confirmed,
        };
        let author = DeletionAuthor {
            user: "prog".into(),
            ..Default::default()
        };
        deletion.delete(self.station, &request, &author).await.unwrap()
    }

    /// Raisons de refus, par element.
    async fn refusals(&self, ids: &[i64], confirmed: bool) -> Vec<(i64, String)> {
        let result = self.delete(ids, confirmed).await;
        result.refused.into_iter().map(|r| (r.id, r.reason)).collect()
    }

    /// Les elements qui remplissent cette condition.
    async fn media(&self, condition: &str) -> Vec<MediaItem> {
        let mut db = self.db().context();
        db.query::<MediaItem>().filter(condition, params![]).to_list().await.unwrap()
    }
}

#[tokio::test]
async fn a_media_that_a_case_plays_as_a_fixed_item_cannot_be_deleted() {
    let radio = Radio::new().await;
    let reason = |reason: &str| vec![(radio.jingle, reason.to_owned())];
    let by_the_day = "est un élément fixe de l'horloge JOUR : changez ce créneau d'abord";
    assert_eq!(radio.refusals(&[radio.jingle, radio.free], false).await, reason(by_the_day));
    assert_eq!(radio.delete(&[radio.jingle], true).await.deleted, []);
    let kept = radio.media(&format!("`Id` = {}", radio.jingle)).await;
    assert_eq!(kept.len(), 1, "un refus ne supprime rien");

    // Cite aussi par un creneau ordinaire d'une autre horloge : les deux horloges sont nommees, une fois chacune.
    let fixed = ClockSlotDto {
        kind: ClockSlotKind::Item,
        media_item_id: Some(radio.jingle),
        ..Default::default()
    };
    let dawn = clock_dto(radio.station, "AUBE", "Aube", vec![fixed]);
    let dawn = radio.service.save_clock(&dawn, None).await.unwrap();
    assert_eq!(
        radio.refusals(&[radio.jingle], false).await,
        reason("est un élément fixe des horloges AUBE, JOUR : changez ce créneau d'abord")
    );

    // Plus cite par aucun cas ni aucun creneau : il n'est plus retenu.
    radio.forget_references().await;
    assert!(radio.service.delete_clock(radio.station, dawn.id).await.unwrap());
    assert_eq!(radio.refusals(&[radio.jingle], false).await, []);
}

#[tokio::test]
async fn a_category_that_a_case_draws_from_cannot_be_deleted() {
    let radio = Radio::new().await;
    let admin = MediaAdminService::new(radio.db());
    let reason = "La catégorie RESERVE sert dans les horloges JOUR : changez ces créneaux d'abord.";
    let blockers = admin.category_delete_blockers(radio.station).await.unwrap();
    assert_eq!(blockers[&radio.unused], [reason]);
    assert_eq!(refused(admin.delete_category(radio.station, radio.unused).await), reason);
    let mut db = radio.db().context();
    let unused = db.query::<Category>().filter("`Id` = ?", params![radio.unused]);
    assert!(unused.any().await.unwrap());

    radio.forget_references().await;
    let blockers = admin.category_delete_blockers(radio.station).await.unwrap();
    assert!(!blockers.contains_key(&radio.unused));
    assert!(admin.delete_category(radio.station, radio.unused).await.unwrap());
}

#[tokio::test]
async fn a_virtual_folder_that_a_case_draws_from_cannot_be_deleted() {
    let radio = Radio::new().await;
    let admin = MediaAdminService::new(radio.db());
    assert_eq!(
        refused(admin.delete_folder(radio.station, radio.folder).await),
        "Le dossier « Sélection » sert dans les horloges JOUR : changez ces créneaux d'abord."
    );
    let mut db = radio.db().context();
    let folder = db.query::<VirtualFolder>().filter("`Id` = ?", params![radio.folder]);
    assert!(folder.any().await.unwrap());

    radio.forget_references().await;
    assert!(admin.delete_folder(radio.station, radio.folder).await.unwrap());
}

#[tokio::test]
async fn the_voice_track_purge_keeps_a_voice_that_a_case_plays() {
    let radio = Radio::new().await;
    let voices = VoiceTrackService::new(radio.db().clone(), radio.dir.join("vt"));
    let purge = async || voices.purge(radio.station, TimeDelta::days(30)).await.unwrap();
    assert_eq!(purge().await, 1, "seule la voix que rien ne cite part");
    let kept = radio.media("`FilePath` LIKE '%matin.wav' OR `FilePath` LIKE '%oubliee.wav'").await;
    let kept: Vec<_> = kept.iter().filter(|m| m.kind == ItemKind::Voicetrack).collect();
    assert_eq!(kept.iter().map(|m| m.id).collect::<Vec<_>>(), [radio.voice]);
    assert!(Path::new(&kept[0].file_path).exists(), "le fichier de la voix citée reste");
    let clocks = radio.service.clocks(radio.station).await.unwrap();
    let branches = clocks[0].slots[1].branches.as_ref().unwrap();
    assert!(branches.iter().any(|b| b.media_item_id == Some(radio.voice)));

    // Le cas ne la cite plus : la purge suivante l'emporte.
    radio.forget_references().await;
    assert_eq!(purge().await, 1);
}

#[tokio::test]
async fn moving_away_everything_a_case_draws_from_asks_first_and_names_the_clock() {
    let radio = Radio::new().await;
    let library = MediaLibraryService::new(radio.db());
    let to_music = MediaMoveRequest {
        ids: radio.liner_ids.clone(),
        category_id: Some(radio.music),
        ..Default::default()
    };
    let out_of_folder = MediaMoveRequest {
        ids: vec![radio.folder_item],
        from_folder_id: Some(radio.folder),
        ..Default::default()
    };
    let asks = async |request, detail: &str| {
        let result = library.move_items(radio.station, request).await.unwrap();
        assert!(!result.applied, "la question est posée avant d'écrire");
        assert!(result.confirm_detail.as_ref().is_some_and(|d| d.contains(detail)), "{result:?}");
    };
    // Les deux seuls liners changent de categorie : la source du cas n'aurait plus rien a tirer.
    asks(&to_music, "« Liners » n'aurait plus rien à tirer pour l'horloge JOUR").await;
    assert_eq!(radio.media(&format!("`CategoryId` = {}", radio.liners)).await.len(), 2);
    // Le seul titre du dossier en sort : meme question pour le dossier.
    let detail = "le dossier « Sélection » n'aurait plus rien à tirer pour l'horloge JOUR";
    asks(&out_of_folder, detail).await;

    // Sans cas qui y tire : le meme geste ne demande rien.
    radio.forget_references().await;
    for request in [&to_music, &out_of_folder] {
        assert!(library.move_items(radio.station, request).await.unwrap().applied);
    }
}
