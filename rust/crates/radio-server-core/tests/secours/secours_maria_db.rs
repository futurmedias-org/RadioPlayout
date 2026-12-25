//! Porte de `SecoursMariaDbTests.cs` : le secours sur le fournisseur de production, lectures passees par la garde, ecritures refusees.

use radio_audio::TimeSpan;
use radio_automation::{DateTimeSpans, EntryStatus, EntryTiming};
use radio_contracts::{DateTime, DateTimeKind, EncoderProfileDto, LockHolderKind};
use radio_server_core::encoders::EncoderProfileService;
use radio_server_core::secours::SecoursReader;
use radio_server_data::{
    AirLock, DbError, DbProvider, LogEntryRow, LogHourRow, PlaylistEntryRow, RadioDb, ReadOnlyCommandGuard, Station, params,
};
use uuid::Uuid;

use crate::common::{add_station, maria};
use crate::doubles::{external, local};

#[tokio::test]
async fn reads_pass_the_guard_and_writes_do_not_on_mariadb() {
    let Some(maria) = maria().await else { return };
    let db = &maria.db;
    let station = add_station(db, "SEC").await;
    let now = DateTime::utc_now();
    let hour = now
        .minus(TimeSpan::from_ticks(now.time_of_day_ticks() % 36_000_000_000))
        .plus(TimeSpan::from_secs(3600));
    let mut context = db.context();
    let mut lock = AirLock {
        station_id: station,
        holder_kind: LockHolderKind::Server.value(),
        holder_id: Some("srv".into()),
        holder_name: Some("Serveur".into()),
        token: Uuid::new_v4(),
        lease_until_utc: Some(now.plus(TimeSpan::from_secs(10))),
        ..Default::default()
    };
    context.add(&mut lock).await.unwrap();
    let mut line = PlaylistEntryRow {
        id: 4_000_000_000,
        station_id: station,
        title: "A".into(),
        artist: "Artiste".into(),
        file_path: "a.mp3".into(),
        duration_ms: 100_000,
        status: EntryStatus::Playing.value(),
        started_at_utc: Some(now),
        air_anchor_utc: Some(now.minus(TimeSpan::from_secs(5))),
        ..Default::default()
    };
    context.add(&mut line).await.unwrap();
    let mut row = LogHourRow {
        station_id: station,
        hour_start_utc: hour,
        clock_name: Some("Horloge".into()),
        ..Default::default()
    };
    context.add(&mut row).await.unwrap();
    let mut entry = LogEntryRow {
        log_hour_id: row.id,
        station_id: station,
        title: "Du log".into(),
        artist: "Artiste".into(),
        file_path: "b.mp3".into(),
        duration_ms: 10_000,
        scheduled_at_utc: hour,
        ..Default::default()
    };
    context.add(&mut entry).await.unwrap();
    drop(context);
    let service = EncoderProfileService::new(db);
    for output in [local(), external()] {
        let output = EncoderProfileDto {
            id: 0,
            station_id: station,
            ..output
        };
        service.save(&output).await.unwrap();
    }
    let relay = service.set_relay(station, "externe", Some("/radio")).await.unwrap();
    assert_eq!(relay.as_deref(), Some("/radio"));
    let encoded = service.get_server_encoders(station).await.unwrap();
    assert_eq!(encoded.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["web"]);

    let guard = ReadOnlyCommandGuard::default();
    let read_only = RadioDb::read_only(DbProvider::MariaDb, &maria.connection_string, guard).unwrap();
    let reader = SecoursReader::new(&read_only);
    let stations = reader.read_stations(Some(&["SEC".to_owned()])).await.unwrap();
    assert_eq!(stations.len(), 1);
    let live = reader.read_live(station, now).await.unwrap();
    let on_air = live.on_air_line().unwrap();
    assert_eq!(on_air.title, "A");
    let anchor = on_air.air_anchor_utc.unwrap();
    assert!(anchor.since(now.minus(TimeSpan::from_secs(5))).total_seconds().abs() < 1.0);
    assert_eq!(anchor.kind(), DateTimeKind::Utc);
    assert_eq!(live.lock_kind, LockHolderKind::Server);
    assert_eq!(live.relays.values().collect::<Vec<_>>(), ["/radio"]);
    let plan = reader.read_plan(&stations[0], now, 3).await.unwrap();
    assert_eq!(plan.hours.len(), 1);
    assert_eq!(plan.hours[0].entries.len(), 1);
    assert_eq!(
        plan.hours[0].entries[0].timing,
        EntryTiming::Hard,
        "la premiere ligne d'une heure part a son top, comme au chargement"
    );

    let mut guarded = read_only.context();
    let refused = guarded
        .query::<AirLock>()
        .filter("`StationId` = ?", params![station])
        .delete()
        .await;
    assert!(matches!(refused, Err(DbError::ReadOnly(_))), "{refused:?}");
    let mut other = Station {
        code: "SECX".into(),
        name: "Non".into(),
        ..Default::default()
    };
    let refused = guarded.add(&mut other).await;
    assert!(matches!(refused, Err(DbError::ReadOnly(_))), "{refused:?}");
    drop(guarded);
    assert_eq!(db.context().query::<AirLock>().count().await.unwrap(), 1);
    assert_eq!(db.context().query::<Station>().count().await.unwrap(), 1);
    maria.drop().await;
}
