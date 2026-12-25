//! Ecrans dans une heure du LOG (contrat 1.34) : portage de `Api/ScreensInHourApiTests.cs`.

use radio_contracts::{DateTime, LogHourDto, ScreenMovePreviewDto, ScreenMoveRequest};
use radio_server_core::scheduling::screen_reservation::screen_integration::INTEGRATED_STATE;
use radio_server_data::{LogEntryRow, params};

use crate::common::audit;
use crate::free_hour::{add_screen, programmed, spot};
use crate::library_station::hours;
use crate::station::FreeHourStation;
use crate::{Desk, MAIN, S, ahead, at, body, plain, set_state};

struct World {
    st: FreeHourStation,
    desk: Desk,
    hour: DateTime,
    screen: i32,
}

impl World {
    /// Ecran integre a l'heure principale (creneau Ecran) : ses lignes, et leurs copies a la quatrieme place de l'heure principale.
    async fn new() -> Self {
        let st = FreeHourStation::new().await;
        let hour = ahead(3);
        let (screen, spots) = programmed(&st, hour).await;
        for h in [hour, hour + hours(1)] {
            add_screen(&st, screen, &spots, h, INTEGRATED_STATE).await;
            let main = st.hour_row(h).await.id;
            let mut db = st.context();
            let after = db
                .query::<LogEntryRow>()
                .filter("`LogHourId` = ? AND `Position` >= 3", params![main]);
            after.update("`Position` = `Position` + 2", params![]).await.unwrap();
            let mut copies: Vec<LogEntryRow> = (3..)
                .zip(&spots)
                .map(|(i, m)| LogEntryRow {
                    log_hour_id: main,
                    screen_list_id: Some(screen),
                    screen_name: Some("Écran pub H15".into()),
                    ..spot(st.station_id, m, i, h)
                })
                .collect();
            db.add_range(&mut copies).await.unwrap();
        }
        World {
            desk: Desk::start(st.db()).await,
            st,
            hour,
            screen,
        }
    }

    fn route(&self, hour: DateTime) -> String {
        format!("{S}/log/hours/{}/screens/{}", at(hour), self.screen)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_a_spot_needs_the_log_right_is_audited_and_a_stale_copy_answers_404_with_a_reason() {
    let w = World::new().await;
    let rows = w.st.rows(w.hour).await;
    let copy = rows.iter().filter(|e| e.screen_list_id == Some(w.screen)).nth(1).unwrap().id;
    let route = format!("{}/entries/{copy}", w.route(w.hour));
    let visitor = w.desk.login("visiteur").await;
    visitor.delete(&route).await.refusal(403);

    let prog = w.desk.login("prog").await;
    let hour: LogHourDto = prog.delete(&route).await.dto();
    assert_eq!(hour.log_list_id, MAIN);
    let left = hour.entries.iter().filter(|e| e.screen_list_id == Some(w.screen));
    assert_eq!(left.map(|e| e.title.as_str()).collect::<Vec<_>>(), ["Spot 0"]);

    let stale = prog.delete(&route).await.refusal(404);
    assert!(
        stale.detail.unwrap().contains("relisez l'heure"),
        "un 404 avec corps : pas un serveur trop ancien"
    );

    let rows = audit(w.st.db(), "log.screen.line.remove").await;
    assert_eq!(rows.iter().map(|r| r.success).collect::<Vec<_>>(), [true, false]);
    let expected = format!(
        "{} : « Annonceur — Spot 1 » retiré de l'écran « Écran pub H15 » (liste {})",
        plain(w.hour),
        w.screen
    );
    assert_eq!(rows[0].details, Some(expected));
    w.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn moving_a_screen_needs_the_log_right_checks_the_version_and_is_refused_once_loaded() {
    let w = World::new().await;
    let version = w.st.hour_row(w.hour).await.version;
    let to = |position, expected_version| {
        body(&ScreenMoveRequest {
            position,
            expected_version,
            ..Default::default()
        })
    };
    let route = format!("{}/move", w.route(w.hour));
    let visitor = w.desk.login("visiteur").await;
    visitor.post(&route, to(0, Some(version))).await.refusal(403);

    let prog = w.desk.login("prog").await;
    let preview: ScreenMovePreviewDto = prog.post(&format!("{route}/preview"), to(1, None)).await.dto();
    assert_eq!(
        (preview.position, preview.fixed_time_utc, preview.cut_ms),
        (1, None, 0),
        "ecran sans heure fixe : aucune coupure"
    );
    let hour: LogHourDto = prog.post(&route, to(1, Some(version))).await.dto();
    assert_eq!(hour.entries.iter().position(|e| e.screen_list_id == Some(w.screen)), Some(1));
    assert_eq!(hour.version, version + 1);

    let stale = prog.post(&route, to(0, Some(version))).await.refusal(409);
    assert!(stale.detail.unwrap().contains("modifiée entre-temps"));

    let next = w.hour + hours(1);
    set_state(w.st.db(), w.st.station_id, next, 1).await;
    prog.post(&format!("{}/move", w.route(next)), to(0, None)).await.refusal(409);

    let rows = audit(w.st.db(), "log.screen.move").await;
    assert_eq!(rows.iter().map(|r| r.success).collect::<Vec<_>>(), [true, false, false]);
    let expected = format!(
        "{} : écran « Écran pub H15 » (liste {}) déplacé en position 2",
        plain(w.hour),
        w.screen
    );
    assert_eq!(rows[0].details, Some(expected));
    w.desk.stop().await;
}
