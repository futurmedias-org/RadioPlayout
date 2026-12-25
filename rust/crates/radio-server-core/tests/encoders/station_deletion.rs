//! Suppression d'une station (ADR-0049) : toutes ses donnees quittent la base dans une transaction, celles des autres stations ne bougent pas ; refusee
//! tant que son antenne est tenue. Sur SQLite et sur MariaDB (cles etrangeres reelles, categories et dossiers auto-references).
//!
//! La programmation et les heures sont ecrites ici directement ; le C# les faisait produire par `SchedulingService`.

use std::sync::{Arc, Mutex};

use chrono::TimeDelta;
use radio_contracts::{ClockSlotKind, DateTime, EncoderProfileDto, LockHolderKind};
use radio_server_core::administration::{StationAdminService, station_changes};
use radio_server_core::encoders::EncoderProfileService;
use radio_server_data::{
    AirLock, AsRunEntry, Category, Clock, ClockSlot, ClockSlotBranch, GridAssignment, IncidentRow, LogEntryRow, LogHourRow, RadioDb,
    ScanRoot, ServerSettingsStore, VirtualFolder, VirtualFolderItem, params,
};
use uuid::Uuid;

use crate::common::{TestDatabase, add_station, item, maria, refused};
use crate::output;

/// Tables comptees, toutes garnies avant la suppression.
const TABLES: [&str; 12] = [
    "Categories",
    "VirtualFolders",
    "MediaItems",
    "ScanRoots",
    "Clocks",
    "GridAssignments",
    "LogHours",
    "LogEntries",
    "Incidents",
    "AsRun",
    "EncoderProfiles",
    "SyncVersions",
];

/// Une station complete : mediatheque (categories parent / enfant, dossier virtuel), programmation, log, antenne, encodeur, reglages.
async fn seed(base: &RadioDb, code: &str) -> i32 {
    let id = add_station(base, code).await;
    let mut db = base.context();
    let mut parent = Category {
        station_id: id,
        code: "MUS".into(),
        name: "Musique".into(),
        ..Default::default()
    };
    db.add(&mut parent).await.unwrap();
    let mut child = Category {
        station_id: id,
        code: "MUS80".into(),
        name: "Années 80".into(),
        parent_id: Some(parent.id),
        ..Default::default()
    };
    db.add(&mut child).await.unwrap();
    let mut folder = VirtualFolder {
        station_id: id,
        name: "Racine".into(),
        ..Default::default()
    };
    db.add(&mut folder).await.unwrap();
    let mut sub = VirtualFolder {
        station_id: id,
        name: "Sous-dossier".into(),
        path: "/Sous".into(),
        parent_id: Some(folder.id),
        ..Default::default()
    };
    db.add(&mut sub).await.unwrap();
    let mut media = item(id, "Artiste", "Titre", &format!("/srv/audio/{code}/t.mp3"));
    media.category_id = Some(child.id);
    db.add(&mut media).await.unwrap();
    let mut root = ScanRoot {
        station_id: id,
        path: format!("/srv/audio/{code}"),
        ..Default::default()
    };
    db.add(&mut root).await.unwrap();
    let mut held = VirtualFolderItem {
        virtual_folder_id: folder.id,
        media_item_id: media.id,
        ..Default::default()
    };
    db.add(&mut held).await.unwrap();
    let mut incident = IncidentRow {
        station_id: id,
        at_utc: DateTime::utc_now(),
        kind: "silence".into(),
        message: "essai".into(),
        ..Default::default()
    };
    db.add(&mut incident).await.unwrap();
    let mut played = AsRunEntry {
        station_id: id,
        started_at_utc: DateTime::utc_now(),
        client_key: format!("{code}-k1"),
        title: "Titre".into(),
        ..Default::default()
    };
    db.add(&mut played).await.unwrap();

    let mut clock = Clock {
        station_id: id,
        code: "JOUR".into(),
        name: "Journée".into(),
        ..Default::default()
    };
    db.add(&mut clock).await.unwrap();
    let mut slot = ClockSlot {
        clock_id: clock.id,
        kind: ClockSlotKind::Condition,
        ..Default::default()
    };
    db.add(&mut slot).await.unwrap();
    let mut branch = ClockSlotBranch {
        clock_slot_id: slot.id,
        days_mask: 127,
        to_minute: 1440,
        ..Default::default()
    };
    db.add(&mut branch).await.unwrap();
    let mut assigned = GridAssignment {
        station_id: id,
        day_of_week: 1,
        hour: 8,
        clock_id: clock.id,
        ..Default::default()
    };
    db.add(&mut assigned).await.unwrap();
    let mut hour = LogHourRow {
        station_id: id,
        hour_start_utc: DateTime::utc(2026, 11, 5, 12, 0, 0),
        ..Default::default()
    };
    db.add(&mut hour).await.unwrap();
    let mut entry = LogEntryRow {
        station_id: id,
        log_hour_id: hour.id,
        media_item_id: Some(media.id),
        title: "Titre".into(),
        scheduled_at_utc: hour.hour_start_utc,
        ..Default::default()
    };
    db.add(&mut entry).await.unwrap();
    drop(db);

    let settings = ServerSettingsStore::new(base);
    settings.set(&ServerSettingsStore::logger_retention_key(code), "30").await.unwrap();
    let web = EncoderProfileDto {
        station_id: id,
        ..output("web", "icecast", &format!("/{}", code.to_lowercase()))
    };
    EncoderProfileService::new(base).save(&web).await.unwrap();
    id
}

async fn counts(db: &RadioDb, id: i32) -> Vec<(&'static str, i64)> {
    let mut counts = Vec::new();
    for table in TABLES {
        let given = params![id];
        let sql = format!("SELECT COUNT(*) FROM `{table}` WHERE `StationId` = ?");
        counts.push((table, db.context().scalar::<i64>(&sql, &given).await.unwrap().unwrap()));
    }
    counts
}

async fn run(db: &RadioDb, suffix: &str) {
    let service = StationAdminService::new(db);
    let (radio, autre) = (format!("RADIO{suffix}"), format!("AUTRE{suffix}"));
    let keep = seed(db, &radio).await;
    let gone = seed(db, &autre).await;
    let before = counts(db, keep).await;
    let all = counts(db, gone).await;
    assert!(
        before.iter().chain(&all).all(|(_, n)| *n > 0),
        "toutes les tables sont garnies avant la suppression : {all:?}"
    );

    // Antenne tenue : refus.
    let mut lock = AirLock {
        station_id: gone,
        holder_kind: LockHolderKind::Server.value(),
        holder_id: Some("srv".into()),
        holder_name: Some("Serveur test".into()),
        lease_until_utc: Some(DateTime::utc_now() + TimeDelta::minutes(1)),
        ..Default::default()
    };
    db.context().add(&mut lock).await.unwrap();
    assert!(refused(service.delete(&autre).await).contains("tenue par « Serveur test »"));
    let past = DateTime::utc_now() - TimeDelta::minutes(1);
    let released = db
        .context()
        .query::<AirLock>()
        .filter("`StationId` = ?", params![gone])
        .update("`LeaseUntilUtc` = ?", params![past])
        .await;
    assert_eq!(released.unwrap(), 1);

    let raised = Arc::new(Mutex::new(Vec::new()));
    let sink = raised.clone();
    let mine = autre.clone();
    let subscription = station_changes::subscribe(move |code| {
        if code == mine {
            sink.lock().unwrap().push(code.to_owned());
        }
    });
    assert_eq!(service.delete(&autre.to_lowercase()).await.unwrap().code, autre);
    drop(subscription);
    assert_eq!(
        *raised.lock().unwrap(),
        std::slice::from_ref(&autre),
        "le gestionnaire multi-stations est prevenu tout de suite"
    );

    assert!(counts(db, gone).await.iter().all(|(_, n)| *n == 0));
    assert_eq!(counts(db, keep).await, before, "l'autre station ne perd rien");
    let settings = ServerSettingsStore::new(db);
    let retention = async |code: &str| settings.get(&ServerSettingsStore::logger_retention_key(code)).await.unwrap();
    assert_eq!(retention(&autre).await, None);
    assert_eq!(retention(&radio).await.as_deref(), Some("30"));
    let locks = db.context().query::<AirLock>().filter("`StationId` = ?", params![gone]).any().await;
    assert!(!locks.unwrap());
    refused(service.delete(&autre).await);
}

#[tokio::test]
async fn deleting_a_station_removes_all_its_data_and_nothing_else_on_sqlite() {
    run(&TestDatabase::new().await.db, "").await;
}

#[tokio::test]
async fn deleting_a_station_removes_all_its_data_and_nothing_else_on_mariadb() {
    let Some(base) = maria().await else { return };
    let suffix = Uuid::new_v4().simple().to_string()[..6].to_uppercase();
    run(&base.db, &suffix).await;
    base.drop().await;
}
