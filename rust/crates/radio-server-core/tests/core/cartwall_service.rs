//! Porte de `CartwallServiceTests.cs`.

use radio_automation::cartwall::{CartCell, CartwallLayout, CartwallMode};
use radio_server_core::CartwallService;
use radio_server_data::{CartwallLayoutRow, params};

use crate::common::TestDatabase;

#[tokio::test]
async fn default_layout_when_nothing_is_stored_then_round_trip_per_station() {
    let database = TestDatabase::new().await;
    let service = CartwallService::new(&database.db);
    let first = service.get(1).await.unwrap();
    assert_eq!(first.pages.len(), 2);
    assert_eq!(first.pages[0].capacity(), 12);

    let mut layout = CartwallLayout::with_pages(3, 6, 4);
    layout.mode = CartwallMode::Mix;
    layout.pages[2].name = "EFFETS".into();
    layout.pages[2].set(CartCell {
        label: "Klaxon".into(),
        file_path: Some("/srv/audio/klaxon.wav".into()),
        color: "#E5322D".into(),
        fade_out_ms: 0,
        ..CartCell::empty(7)
    });
    service.save(1, &layout, Some("marc")).await.unwrap();
    service.save(2, &CartwallLayout::with_pages(1, 2, 2), Some("julie")).await.unwrap();

    let back = service.get(1).await.unwrap();
    assert_eq!(back.mode, CartwallMode::Mix);
    assert_eq!(back.pages.len(), 3);
    assert_eq!(back.pages[2].cell(7).label, "Klaxon");
    let other = service.get(2).await.unwrap();
    assert_eq!(other.pages[0].capacity(), 4, "chaque station a sa disposition");

    let mut db = database.db.context();
    let row = db.query::<CartwallLayoutRow>().filter("`StationId` = ?", params![1]);
    assert_eq!(row.first().await.unwrap().unwrap().updated_by.as_deref(), Some("marc"));
}

#[tokio::test]
async fn corrupted_json_falls_back_to_default_instead_of_blocking_the_studio() {
    let database = TestDatabase::new().await;
    let mut row = CartwallLayoutRow {
        station_id: 9,
        json: "{not json".into(),
        ..Default::default()
    };
    database.db.context().add(&mut row).await.unwrap();
    let layout = CartwallService::new(&database.db).get(9).await.unwrap();
    assert_eq!(layout.pages.len(), 2);
}
