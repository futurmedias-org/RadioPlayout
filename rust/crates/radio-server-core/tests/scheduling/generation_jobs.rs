//! Porte de `GenerationJobsTests.cs`, pour ce que fait la programmation elle-meme : avancement d'une generation, plage d'heures, verrou pris ailleurs. Le suivi des
//! generations en tache de fond est avec l'API.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Timelike;
use radio_contracts::{DateTime, GenerationStep};
use radio_server_core::scheduling::scheduling_service::{GenerationOptions, GenerationStepReport};
use radio_server_core::scheduling::{SchedulingError, generation_lock};
use radio_server_data::LogHourRow;

use super::data::paris;
use super::library_station::{LibraryStation, all_lists, hours};

/// Mardi 10/11 00:00 a Paris.
fn from() -> DateTime {
    DateTime::utc(2026, 11, 9, 23, 0, 0)
}

#[tokio::test(flavor = "multi_thread")]
async fn generation_reports_every_hour_in_list_order_up_to_the_total() {
    let st = LibraryStation::with_screens().await;
    let seen = Arc::new(Mutex::new(Vec::<GenerationStepReport>::new()));
    let into = seen.clone();
    let options = GenerationOptions {
        progress: Some(Arc::new(move |step| into.lock().unwrap().push(step))),
        ..all_lists(1)
    };
    let report = st
        .service()
        .generate_held(st.id, from(), from() + hours(6), &options)
        .await
        .unwrap();

    assert_eq!(report.hours_generated, 18, "trois listes de six heures");
    let seen = seen.lock().unwrap();
    assert!(seen.iter().all(|r| (r.hours_total, r.list_count) == (18, 3)));
    assert!(seen.is_sorted_by_key(|r| r.hours_done), "l'avancement ne recule jamais");
    let mut names: Vec<&str> = seen.iter().filter_map(|r| r.list_name.as_deref()).collect();
    names.dedup();
    assert_eq!(names, ["Écran pub H15", "Écran pub H45", "Liste principale"]);
    let of = |step| -> Vec<&GenerationStepReport> { seen.iter().filter(|r| r.step == step).collect() };
    let generating = of(GenerationStep::Generating);
    assert_eq!(generating.len(), 18, "une fois par heure tiree");
    let main: Vec<_> = generating.iter().filter(|r| r.list_index == 3).map(|r| r.hour_utc).collect();
    assert_eq!(main, (0..6).map(|h| Some(from() + hours(h))).collect::<Vec<_>>());
    assert_eq!(of(GenerationStep::Preparing).len(), 3);
    let saved: Vec<usize> = of(GenerationStep::Saving).iter().map(|r| r.hours_done).collect();
    assert_eq!(saved, [6, 12, 18], "une ecriture par liste");
    assert!(
        seen.iter().filter(|r| r.list_index == 2).all(|r| r.lists_written == 1),
        "le premier ecran est ecrit quand le second commence"
    );
    let last = seen.last().unwrap();
    assert_eq!((last.step, last.lists_written), (GenerationStep::Finishing, 3));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lock_held_elsewhere_refuses_the_start_with_its_holder_and_nothing_runs() {
    let st = LibraryStation::with_screens().await;
    let lease = generation_lock::acquire(st.db(), st.id, "génération automatique", Duration::ZERO);
    let lease = lease.await.unwrap();
    let options = GenerationOptions {
        lock_wait: Some(Duration::ZERO),
        ..all_lists(1)
    };
    let expected = "Une génération est déjà en cours pour cette station (génération automatique depuis ";
    match st.service().generate(st.id, from(), from() + hours(2), &options).await {
        Err(SchedulingError::GenerationBusy(text)) => assert!(text.starts_with(expected), "{text}"),
        other => panic!("generation refusee attendue, recu {other:?}"),
    }
    lease.release().await;
    assert_eq!(st.context().query::<LogHourRow>().count().await.unwrap(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_hour_window_is_one_generation_over_all_the_days_and_nothing_outside_is_touched() {
    let st = LibraryStation::with_screens().await;
    let options = GenerationOptions {
        local_hours: Some((6, 9)),
        ..all_lists(4)
    };
    let report = st.generate(from(), 3 * 24, &options).await;
    assert_eq!(report.hours_generated, 4 * 3 * 3, "4 heures par jour, 3 jours, 3 listes");
    let mut db = st.context();
    let hours = db.query::<LogHourRow>().columns::<DateTime>("`HourStartUtc`").await.unwrap();
    assert_eq!(hours.len(), 36);
    assert!(hours.iter().all(|h| (6..=9).contains(&h.in_zone(paris()).naive().hour())));
}
