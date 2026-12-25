//! Heure libre cote programmation (`FreeHourServiceTests`, contrat 1.29) : marquer et demarquer une heure planifiee, refus (chargee, passee, pas generee), heures fixes
//! internes retirees au marquage et apres toute edition, conflit de duree ecrit comme une information (et de nouveau apres un recalcul), « Régénérer l'heure » qui rend une
//! heure ordinaire ; « Régénérer la suite » refusee sur une heure libre et sur l'heure qui la suit tant qu'elle joue.

use std::collections::HashSet;
use std::sync::Arc;

use radio_contracts::{ConflictSeverity, DateTime, LogHourDto, ScheduleConflictDto, ScheduleConflictKind, free_hour_rules};
use radio_server_core::CoreError;
use radio_server_core::scheduling::log_loader::RegenerateRequest;
use radio_server_core::scheduling::scheduling_service::Author;
use radio_server_core::scheduling::{SchedulingError, scheduling_mapping};
use radio_server_data::{LogHourRow, params};

use crate::common::sql;
use crate::free_hour_setup::{Day, REAL_SHOW_MS, Setup, h, min, sec, y};
use crate::station::{SHOW_OFFSET_MS, SHOW_TITLE};

/// L'heure H ordinaire, avec une heure fixe interne importee.
async fn prepare(hard_at_ms: Option<i32>) -> Setup {
    Setup::new(Day {
        after: 3,
        hard_at_ms,
        free: false,
        ..Default::default()
    })
    .await
}

impl Setup {
    async fn hour(&self) -> LogHourDto {
        self.service.hour(self.st.station_id, h(), 0).await.unwrap().unwrap()
    }

    async fn set_free(&self, free: bool, author: Author<'_>) -> LogHourDto {
        let now = h() - min(120);
        self.service
            .set_hour_free(self.st.station_id, h(), free, now, author)
            .await
            .unwrap()
    }

    async fn free_error(&self, hour: DateTime, now: DateTime) -> SchedulingError {
        self.service
            .set_hour_free(self.st.station_id, hour, true, now, Author::default())
            .await
            .unwrap_err()
    }
}

/// Le seul depassement de l'heure.
#[track_caller]
fn overrun(hour: &LogHourDto) -> &ScheduleConflictDto {
    let found: Vec<_> = hour
        .conflicts
        .iter()
        .filter(|c| c.kind == ScheduleConflictKind::HourOverrun)
        .collect();
    assert_eq!(found.len(), 1);
    found[0]
}

#[tokio::test]
async fn marking_a_free_hour_removes_its_inner_fixed_times_and_its_overrun_becomes_an_information() {
    let s = prepare(Some(38_000)).await;
    let before = s.hour().await;
    assert!(!before.is_free);
    assert_eq!(
        before.entries.iter().filter(|e| e.timing != 0).count(),
        2,
        "le top et l'heure fixe interne importee"
    );
    assert_eq!(overrun(&before).severity, ConflictSeverity::Warning, "63:20 : l'heure deborde");

    let free = s.set_free(true, Author::new("steven", Some("poste-1"))).await;
    assert!(free.is_free && free.is_manually_edited);
    assert_eq!(free.version, before.version + 1);
    assert_eq!(
        (free.edited_by.as_deref(), free.edited_from.as_deref()),
        (Some("steven"), Some("poste-1"))
    );
    assert_eq!(
        (free.entries[0].timing, free.entries[0].fixed_time_utc),
        (1, Some(h())),
        "elle part a son top"
    );
    assert!(
        free.entries[1..].iter().all(|e| e.timing == 0 && e.fixed_time_utc.is_none()),
        "rien ne la coupe ensuite"
    );
    assert_eq!(i64::from(free.planned_ms), SHOW_OFFSET_MS + REAL_SHOW_MS);
    let info = overrun(&free);
    assert_eq!(info.severity, ConflictSeverity::Info);
    assert_eq!(
        info.message,
        "Heure libre : elle dure 63:20 et passera en entier. L'heure suivante reprendra à 13:03:20, sur ce qui est prévu à cet instant."
    );
    assert_eq!(info.advice.as_deref(), Some(free_hour_rules::OVERRUN_ADVICE));
    assert!(
        !free
            .conflicts
            .iter()
            .any(|c| matches!(c.kind, ScheduleConflictKind::MarkerOverrun | ScheduleConflictKind::MarkerGap))
    );

    // Deja libre : rien n'est ecrit.
    assert_eq!(s.set_free(true, Author::new("autre", None)).await.version, free.version);
    // Une edition plus tard (import d'un fichier avec une heure fixe interne) : l'heure reste libre, l'heure fixe interne est retiree de nouveau.
    let xml = s.st.show_hour_xml(REAL_SHOW_MS, Some(38_000), None);
    let imported = s
        .service
        .import_hour(s.st.station_id, h(), &xml, 0, Author::default())
        .await
        .unwrap();
    assert!(imported.is_free);
    assert!(imported.entries[1..].iter().all(|e| e.timing == 0));
    assert_eq!(overrun(&imported).severity, ConflictSeverity::Info);
}

#[tokio::test]
async fn unmarking_gives_back_an_ordinary_hour_without_the_removed_times_and_regenerating_it_too() {
    let s = prepare(Some(38_000)).await;
    s.set_free(true, Author::default()).await;
    let ordinary = s.set_free(false, Author::new("steven", None)).await;
    assert!(!ordinary.is_free);
    assert!(
        ordinary.entries[1..].iter().all(|e| e.timing == 0),
        "les heures fixes retirees ne reviennent pas"
    );
    assert_eq!(
        overrun(&ordinary).severity,
        ConflictSeverity::Warning,
        "de nouveau une heure trop longue"
    );

    s.set_free(true, Author::default()).await;
    s.service.regenerate_hour(s.st.station_id, h(), Some(4), 0, None).await.unwrap();
    let regenerated = s.hour().await;
    assert!(
        !regenerated.is_free,
        "« Régénérer l'heure » recree l'heure : elle redevient ordinaire"
    );
    assert!(regenerated.entries.iter().all(|e| e.title != SHOW_TITLE));
}

#[tokio::test]
async fn a_loaded_a_past_or_a_missing_hour_cannot_be_marked() {
    let s = prepare(Some(38_000)).await;
    let past = s.free_error(h(), y()).await;
    assert!(matches!(&past, SchedulingError::Core(CoreError::InvalidOperation(m)) if m.starts_with("L'heure de 12 h est passée")));
    let missing = s.free_error(h() + min(3 * 24 * 60), h()).await;
    assert!(matches!(missing, SchedulingError::Core(CoreError::Argument(_))));

    s.load(h(), min(5)).await;
    let loaded = s.free_error(h(), h()).await;
    assert!(
        matches!(&loaded, SchedulingError::LoadedHourFree(m) if m.starts_with("L'heure de 12 h est déjà chargée dans la playlist d'antenne"))
    );
    assert!(!s.hour().await.is_free);
}

#[tokio::test]
async fn an_hour_whose_next_hour_is_already_loaded_cannot_be_marked() {
    // Relecture (remarque 7) : l'heure suivante chargee en avance n'a pas pu tenir compte de l'heure libre : refus, rien n'est ecrit.
    let s = prepare(Some(38_000)).await;
    s.update_hour(y(), "`State` = 1", params![]).await;
    let refused = s.free_error(h(), h() - min(120)).await.to_string();
    assert!(refused.starts_with("L'heure qui suit celle de 12 h est déjà chargée dans la playlist d'antenne"));
    assert!(!s.hour().await.is_free);
}

#[tokio::test]
async fn the_information_is_written_again_by_a_retime_of_the_main_hour() {
    let s = prepare(Some(38_000)).await;
    s.set_free(true, Author::default()).await;
    // Conflit perime en base (ecrit avant le marquage, ou par une image plus ancienne) : le recalcul de l'heure (ecran edite, ecran genere) le reecrit.
    let stale = ScheduleConflictDto {
        kind: ScheduleConflictKind::HourOverrun,
        severity: ConflictSeverity::Warning,
        hour_start_utc: h(),
        position: Some(4),
        message: "trop longue".into(),
        advice: Some("conseil".into()),
        ..Default::default()
    };
    let json = scheduling_mapping::conflicts_to_json(&[stale]);
    s.update_hour(h(), "`ConflictsJson` = ?", params![json]).await;
    let retimed = s.service.retime_main_hours(s.st.station_id, h(), y(), &HashSet::new()).await;
    assert_eq!(retimed.unwrap(), 1);
    let hour = s.hour().await;
    let info = overrun(&hour);
    assert_eq!(info.severity, ConflictSeverity::Info);
    assert!(info.message.starts_with("Heure libre : elle dure 63:20"));
}

#[tokio::test]
async fn an_older_sqlite_database_receives_the_column_and_its_hours_stay_ordinary() {
    let s = prepare(Some(38_000)).await;
    let db = s.st.db();
    sql(db, "ALTER TABLE LogHours DROP COLUMN IsFree").await;
    assert!(db.context().query::<LogHourRow>().to_list().await.is_err());
    db.initialize_schema().await.unwrap();
    let mut context = db.context();
    let hours = context.query::<LogHourRow>().filter("`StationId` = ?", params![s.st.station_id]);
    let free = hours.columns::<bool>("`IsFree`").await.unwrap();
    assert!(!free.is_empty() && free.iter().all(|f| !f));
    db.initialize_schema().await.unwrap(); // idempotent
    assert!(s.set_free(true, Author::default()).await.is_free);
}

#[tokio::test]
async fn regenerating_the_rest_is_refused_on_a_free_hour_and_on_the_hour_after_it_while_it_is_on_air() {
    let s = prepare(None).await;
    s.set_free(true, Author::default()).await;
    s.load(h(), min(5)).await;
    let regenerate = async |hour: DateTime, now: DateTime, confirmed: bool| {
        let request = RegenerateRequest {
            confirmed,
            ..Default::default()
        };
        let clock: radio_server_encoders::UtcNow = Arc::new(move || now);
        let port = s.port();
        let done = s.loader.regenerate_loaded_hour(s.st.station_id, &port, hour, &clock, &request);
        done.await.unwrap()
    };
    let on_free = regenerate(h(), h() + min(2), false).await.refusal.unwrap();
    assert!(on_free.starts_with("l'heure de 12 h est une heure libre : elle passe en entier telle qu'elle est"));

    s.show_on_air(h(), h().add_ms(SHOW_OFFSET_MS));
    s.load(h() + min(45) + sec(10), min(15)).await;
    let before = s.times(y());
    assert!(!before.is_empty());
    let next = regenerate(y(), h() + min(50), true).await;
    assert!(!next.applied);
    assert!(
        next.refusal
            .unwrap()
            .starts_with("l'heure libre de 12 h est encore à l'antenne : l'heure de 13 h reprendra à sa fin")
    );
    assert_eq!(s.times(y()), before, "rien n'a ete remplace");
}
