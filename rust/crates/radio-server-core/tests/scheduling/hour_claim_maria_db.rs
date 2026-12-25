//! Porte de `HourClaimMariaDbTests.cs` : la prise d'une heure (mise a jour conditionnelle) compte les lignes trouvees sur MariaDB, et une heure chargee entre la lecture et
//! l'ecriture refuse l'edition sans rien ecrire.

use radio_contracts::{DateTime, ItemKind};
use radio_server_core::scheduling::SchedulingService;
use radio_server_core::scheduling::scheduling_service::{Author, HourClaim, claim_hour};
use radio_server_data::{LogEntryRow, LogHourRow, params};

use super::library_station::{add_station_named, core, minutes, once};
use crate::common::{maria, refused, sql};

#[tokio::test(flavor = "multi_thread")]
async fn an_hour_loaded_between_the_read_and_the_write_refuses_the_edit_and_the_claim_counts_found_rows() {
    let Some(base) = maria().await else { return };
    let start = DateTime::utc(2099, 1, 5, 10, 0, 0);
    let station_id = add_station_named(&base.db, "RADIO", "Ma radio").await;
    let line = |i: i32| LogEntryRow {
        station_id,
        position: i,
        kind: ItemKind::Music,
        title: format!("Titre {i}"),
        artist: "Artiste".into(),
        file_path: format!("/m/{i}.wav"),
        duration_ms: 180_000,
        cue_out_ms: Some(180_000),
        air_length_ms: 180_000,
        scheduled_at_utc: start + minutes(3 * i64::from(i)),
        ..Default::default()
    };
    let mut hour = LogHourRow {
        station_id,
        hour_start_utc: start,
        clock_name: Some("STD".into()),
        entries: vec![line(0), line(1)],
        ..Default::default()
    };
    let mut db = base.db.context();
    db.add(&mut hour).await.unwrap();

    db.begin_transaction().await.unwrap();
    let read = HourClaim::Planned(Some(1));
    assert!(
        claim_hour(&mut db, hour.id, read).await.unwrap(),
        "une ligne trouvee, version attendue"
    );
    assert!(!claim_hour(&mut db, hour.id, read).await.unwrap(), "la version a change");
    db.rollback().await;

    let (loader, load) = (
        base.db.clone(),
        format!("UPDATE `LogHours` SET `State` = 1 WHERE `Id` = {}", hour.id),
    );
    let svc = SchedulingService::new(base.db.clone()).with_before_write(once(move || async move { sql(&loader, &load).await }));
    let by = Author::new("test", None);
    let text = refused(core(svc.remove_entry(station_id, hour.entries[0].id, by, None).await));
    assert!(text.contains("vient d'être chargée"), "{text}");
    let lines = db.query::<LogEntryRow>().filter("`LogHourId` = ?", params![hour.id]);
    assert_eq!(lines.count().await.unwrap(), 2, "rien n'est ecrit");
    let version = db.query::<LogHourRow>().filter("`Id` = ?", params![hour.id]);
    assert_eq!(version.column::<i32>("`Version`").await.unwrap(), Some(1));
    drop(db);
    base.drop().await;
}
