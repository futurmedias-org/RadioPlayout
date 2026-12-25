//! Porte de `DurableWriterTests.cs`, moins les deux tests de `is_refused_write` (dans `radio-server-data`). File d'ecriture de l'antenne : une base
//! qui ne repond pas fait attendre (rien n'est perdu, l'etat le dit) ; une ecriture que la base refuse (contrainte) ne doit pas bloquer tout ce qui la
//! suit jusqu'au redemarrage, ni se faire passer pour une panne de la base.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

use radio_server_core::{DurableWriter, DurableWriterOptions};
use radio_server_data::{DbError, PlaylistEntryRow, RadioDbContext, params};
use radio_server_encoders::BoxFuture;

use crate::common::http::eventually;
use crate::common::log::Journal;
use crate::common::{TestDatabase, add_station};

fn insert(db: &mut RadioDbContext, id: i64) -> BoxFuture<'_, Result<(), DbError>> {
    Box::pin(async move {
        let mut row = PlaylistEntryRow {
            id,
            station_id: 1,
            title: "Titre".into(),
            artist: "A".into(),
            file_path: "/m/a.flac".into(),
            duration_ms: 1000,
            ..Default::default()
        };
        db.add(&mut row).await
    })
}

fn writer(database: &TestDatabase) -> DurableWriter {
    let options = DurableWriterOptions {
        interval: Duration::from_millis(10),
        ..Default::default()
    };
    DurableWriter::new(database.db.clone(), options)
}

async fn written(database: &TestDatabase, id: i64) -> i64 {
    let mut db = database.db.context();
    let rows = db.query::<PlaylistEntryRow>().filter("`Id` = ?", params![id]);
    rows.count().await.unwrap()
}

#[tokio::test]
async fn a_write_the_database_refuses_does_not_block_the_queue_forever() {
    let journal = Journal::start();
    let database = TestDatabase::new().await;
    add_station(&database.db, "PL").await;
    let writer = writer(&database);
    writer.enqueue("premiere", |db| insert(db, 1));
    assert!(writer.flush(Duration::from_secs(5)).await);

    writer.enqueue("refusee-ici", |db| insert(db, 1)); // doublon : la meme ligne une seconde fois
    writer.enqueue("suivante", |db| insert(db, 2));

    assert!(
        writer.flush(Duration::from_secs(10)).await,
        "la ligne refusee est ecartee, la suite de la file passe"
    );
    assert_eq!(writer.dropped(), 1);
    assert!(!writer.is_degraded(), "la base repond : ce n'est pas une panne");
    assert_eq!(written(&database, 2).await, 1);
    let lines = journal.matching("refusee-ici");
    assert!(
        lines.iter().any(|l| l.starts_with("Error")),
        "la perte se lit au journal, avec la nature de l'ecriture"
    );
    writer.dispose().await;
}

#[tokio::test]
async fn a_database_that_does_not_answer_loses_nothing_and_says_it_is_degraded() {
    let database = TestDatabase::new().await;
    add_station(&database.db, "PL").await;
    let writer = writer(&database);
    let (tries, down) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicBool::new(true)));
    let (seen, broken) = (tries.clone(), down.clone());
    writer.enqueue("en-attente", move |db| {
        seen.fetch_add(1, Ordering::SeqCst);
        if broken.load(Ordering::SeqCst) {
            return Box::pin(async { Err(DbError::Timeout(5)) });
        }
        insert(db, 3)
    });
    writer.enqueue("suivante", |db| insert(db, 4));

    eventually("base coupee : etat degrade", || writer.is_degraded()).await;
    eventually("elle reessaie", || tries.load(Ordering::SeqCst) >= 4).await;
    assert_eq!(writer.pending_count(), 2, "rien n'est perdu pendant une panne");
    assert_eq!(writer.dropped(), 0);

    down.store(false, Ordering::SeqCst);
    assert!(writer.flush(Duration::from_secs(15)).await, "au retour de la base, tout passe");
    eventually("fin de l'etat degrade", || !writer.is_degraded()).await;
    assert_eq!(writer.dropped(), 0);
    writer.dispose().await;
}

/// Corrige : une ecriture qui s'arrete net (exception qui n'est pas de la base) bloquait la file jusqu'au redemarrage.
#[tokio::test]
async fn a_write_that_panics_is_discarded_and_the_queue_goes_on() {
    let database = TestDatabase::new().await;
    add_station(&database.db, "PL").await;
    let writer = writer(&database);
    writer.enqueue("casse", |_| Box::pin(async { panic!("ecriture defectueuse") }));
    writer.enqueue("suivante", |db| insert(db, 5));
    assert!(writer.flush(Duration::from_secs(15)).await);
    assert_eq!(writer.dropped(), 1);
    assert_eq!(written(&database, 5).await, 1);
    writer.dispose().await;
}

/// Corrige : l'ecriture refusee quittait la file avant d'etre comptee, et [`DurableWriter::flush_written`] pouvait dire que tout etait ecrit.
#[tokio::test]
async fn a_flush_that_lost_a_write_never_says_everything_is_written() {
    let database = TestDatabase::new().await;
    add_station(&database.db, "PL").await;
    let writer = writer(&database);
    writer.enqueue("premiere", |db| insert(db, 1));
    assert!(writer.flush_written(Duration::from_secs(5)).await);
    writer.enqueue("refusee", |db| insert(db, 1));
    assert!(!writer.flush_written(Duration::from_secs(10)).await);
    writer.dispose().await;
}
