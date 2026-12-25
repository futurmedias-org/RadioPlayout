//! Heure libre et retrait d'un ecran (contrat 1.29) : portage de `Api/FreeHourApiTests.cs`.

use radio_contracts::{DateTime, ItemKind, LogHourDto};
use radio_server_data::{LogEntryRow, LogHourRow, LogList, MediaItem, params};
use serde_json::json;

use crate::common::audit;
use crate::library_station::{hours, minutes, seeded};
use crate::station::FreeHourStation;
use crate::{Desk, MAIN, S, ahead, at, plain, set_state};

struct World {
    st: FreeHourStation,
    desk: Desk,
    hour: DateTime,
    screen: i32,
}

/// Un spot dans une heure, a :15 puis toutes les trente secondes.
pub fn spot(station_id: i32, media: &MediaItem, position: i32, hour: DateTime) -> LogEntryRow {
    LogEntryRow {
        station_id,
        position,
        media_item_id: Some(media.id),
        kind: ItemKind::Ad,
        title: media.title.clone(),
        artist: media.artist.clone(),
        file_path: media.file_path.clone(),
        duration_ms: media.duration_ms,
        cue_out_ms: Some(media.duration_ms),
        air_length_ms: media.duration_ms,
        scheduled_at_utc: hour + minutes(15) + chrono::TimeDelta::seconds(30 * i64::from(position)),
        ..Default::default()
    }
}

/// Deux heures programmees a partir de `hour`, la liste d'ecran « Écran pub H15 » et ses deux spots.
pub async fn programmed(st: &FreeHourStation, hour: DateTime) -> (i32, Vec<MediaItem>) {
    let service = st.service();
    service.create_default_programming(st.station_id, "STD").await.unwrap();
    service.generate(st.station_id, hour, hour + hours(2), &seeded(3)).await.unwrap();
    let mut list = LogList {
        station_id: st.station_id,
        code: "PUB15".into(),
        name: "Écran pub H15".into(),
        insert_offset_min: Some(15),
        ..Default::default()
    };
    let mut db = st.context();
    db.add(&mut list).await.unwrap();
    let spots = db.query::<MediaItem>().filter("`Kind` = ?", params![ItemKind::Ad.value()]);
    let mut spots = spots.order_by("`Id`").to_list().await.unwrap();
    spots.truncate(2);
    (list.id, spots)
}

/// L'heure d'un ecran, avec ses spots.
pub async fn add_screen(st: &FreeHourStation, list: i32, spots: &[MediaItem], hour: DateTime, state: i32) {
    let mut screen = LogHourRow {
        station_id: st.station_id,
        log_list_id: list,
        hour_start_utc: hour,
        clock_name: Some("Pub".into()),
        state,
        ..Default::default()
    };
    let mut db = st.context();
    db.add(&mut screen).await.unwrap();
    let mut rows: Vec<LogEntryRow> = (0..)
        .zip(spots)
        .map(|(i, m)| LogEntryRow {
            log_hour_id: screen.id,
            ..spot(st.station_id, m, i, hour)
        })
        .collect();
    db.add_range(&mut rows).await.unwrap();
}

impl World {
    async fn new() -> Self {
        let st = FreeHourStation::new().await;
        let hour = ahead(3);
        let (screen, spots) = programmed(&st, hour).await;
        for h in [hour, hour + hours(1)] {
            add_screen(&st, screen, &spots, h, 0).await;
        }
        World {
            desk: Desk::start(st.db()).await,
            st,
            hour,
            screen,
        }
    }

    async fn screen_rows(&self, hour: DateTime) -> i64 {
        let filter = "`LogHourId` IN (SELECT `Id` FROM `LogHours` WHERE `LogListId` = ? AND `HourStartUtc` = ?)";
        let mut db = self.st.context();
        let rows = db.query::<LogEntryRow>().filter(filter, params![self.screen, hour]);
        rows.count().await.unwrap()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn marking_a_free_hour_needs_the_log_right_is_refused_on_a_loaded_hour_and_is_audited() {
    let w = World::new().await;
    let next = w.hour + hours(1);
    let route = |hour| format!("{S}/log/hours/{}/free", at(hour));
    let prog = w.desk.login("prog").await;
    let hour: LogHourDto = prog.put(&route(w.hour), json!({ "isFree": true })).await.dto();
    assert!(hour.is_free);
    assert_eq!(hour.edited_by.as_deref(), Some("prog"));

    let visitor = w.desk.login("visiteur").await;
    visitor.put(&route(w.hour), json!({ "isFree": false })).await.refusal(403);

    set_state(w.st.db(), w.st.station_id, next, 1).await;
    let loaded = prog.put(&route(next), json!({ "isFree": true })).await.refusal(409);
    let loaded = loaded.detail.unwrap();
    assert!(loaded.contains("déjà chargée dans la playlist d'antenne"), "{loaded}");

    let rows = audit(w.st.db(), "log.hour.free").await;
    let who: Vec<(&str, bool)> = rows.iter().map(|r| (r.user.as_str(), r.success)).collect();
    assert_eq!(who, [("prog", true), ("prog", false)]);
    assert_eq!(rows[0].details, Some(format!("{} : heure libre", plain(w.hour))));
    let refused = rows[1].details.as_deref().unwrap();
    let start = format!("{} : heure libre refusée : L'heure de ", plain(next));
    assert!(refused.starts_with(&start), "{refused}");
    w.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_a_screen_from_an_hour_returns_the_main_hour_names_the_spots_in_the_audit_and_is_refused_once_loaded() {
    let w = World::new().await;
    let next = w.hour + hours(1);
    let route = |hour| format!("{S}/log/hours/{}/screens/{}", at(hour), w.screen);
    let prog = w.desk.login("prog").await;
    let hour: LogHourDto = prog.delete(&route(w.hour)).await.dto();
    assert_eq!(hour.log_list_id, MAIN, "l'heure principale a jour");
    assert_eq!(w.screen_rows(w.hour).await, 0);

    set_state(w.st.db(), w.st.station_id, next, 1).await;
    prog.delete(&route(next)).await.refusal(409);

    let rows = audit(w.st.db(), "log.screen.remove").await;
    assert_eq!(rows.iter().map(|r| r.success).collect::<Vec<_>>(), [true, false]);
    let expected = format!(
        "{} : écran « Écran pub H15 » (liste {}), 2 ligne(s) retirée(s) : « Annonceur — Spot 0 », « Annonceur — Spot 1 »",
        plain(w.hour),
        w.screen
    );
    assert_eq!(rows[0].details, Some(expected));
    assert_eq!(w.screen_rows(next).await, 2, "rien n'a bouge");
    w.desk.stop().await;
}
