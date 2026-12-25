//! Porte de `AirLockRenewalTests.cs`, moins son premier test (dans `playout/station_playout_service.rs`). Renouvellement du bail (ADR-0054) : une
//! ecriture sans lecture avant, detenteur et jeton verifies par la base.

use std::time::Duration;

use chrono::TimeDelta;
use radio_contracts::LockHolderKind;
use radio_server_core::{AirLockService, LockRequest};
use uuid::Uuid;

use crate::common::{TestDatabase, add_station, maria};

const HOUR: Duration = Duration::from_secs(3600);

fn server(station_id: i32) -> LockRequest<'static> {
    LockRequest {
        station_id,
        holder_id: "srv",
        holder_name: "Serveur",
        kind: LockHolderKind::Server,
        lease: Duration::from_secs(10),
        force: false,
    }
}

#[tokio::test]
async fn renewal_is_refused_once_the_lock_changed_hands_and_leaves_the_new_holder_alone() {
    let database = TestDatabase::new().await;
    let station = add_station(&database.db, "BAIL").await;
    let locks = AirLockService::new(&database.db);
    let held = locks.try_acquire(&server(station)).await.unwrap();
    let token = held.token.unwrap();
    assert!(locks.renew(station, "srv", token, Duration::from_secs(10)).await.unwrap());

    let lease = Duration::from_secs(5);
    let request = LockRequest {
        holder_id: "poste",
        holder_name: "Poste",
        kind: LockHolderKind::Client,
        lease,
        ..server(station)
    };
    let client = locks.try_acquire(&request).await.unwrap();
    assert!(client.granted);
    let before = locks.get(station).await.unwrap();

    let taken = locks.renew(station, "srv", token, HOUR).await.unwrap();
    assert!(!taken, "le verrou a change de main");
    let wrong = locks.renew(station, "poste", Uuid::new_v4(), HOUR).await.unwrap();
    assert!(!wrong, "mauvais jeton");
    let after = locks.get(station).await.unwrap();
    assert_eq!(
        after.lease_until_utc, before.lease_until_utc,
        "un renouvellement refuse n'ecrit rien"
    );
    assert!(locks.renew(station, "poste", client.token.unwrap(), lease).await.unwrap());
}

/// La meme ecriture sur le fournisseur de production : c'est elle qui tient l'antenne.
#[tokio::test]
async fn renewal_writes_the_lease_and_checks_holder_and_token_on_mariadb() {
    let Some(maria) = maria().await else { return };
    let station = add_station(&maria.db, "BAIL").await;
    let locks = AirLockService::new(&maria.db);
    let held = locks.try_acquire(&server(station)).await.unwrap();
    assert!(held.granted);
    let token = held.token.unwrap();
    let first = locks.get(station).await.unwrap().lease_until_utc.unwrap();

    assert!(locks.renew(station, "srv", token, Duration::from_secs(300)).await.unwrap());
    let renewed = locks.get(station).await.unwrap().lease_until_utc.unwrap();
    assert!(renewed > first + TimeDelta::minutes(4), "le bail est ecrit");

    assert!(!locks.renew(station, "srv", Uuid::new_v4(), HOUR).await.unwrap(), "mauvais jeton");
    assert!(!locks.renew(station, "autre", token, HOUR).await.unwrap(), "mauvais detenteur");

    // Le jeton de concurrence suit : une prise suivante, qui passe par une ligne suivie, n'est pas refusee.
    let again = locks.try_acquire(&server(station)).await.unwrap();
    assert!(again.granted);
    assert_eq!(again.token, held.token);
    assert!(locks.release(station, "srv", token).await.unwrap());
    maria.drop().await;
}
