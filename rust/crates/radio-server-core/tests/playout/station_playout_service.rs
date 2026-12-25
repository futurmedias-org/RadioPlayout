//! Premier test de `AirLockRenewalTests.cs`, et le service vu des postes : prise et rendu d'antenne, signes de vie, as-run pousse, base qui ne repond plus.

use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use radio_automation::{Clock, EntryStatus, SystemClock};
use radio_contracts::{AsRunDto, DateTime, HeartbeatRequest, IncidentDto, ItemKind, contract_version};
use radio_server_core::{ServerAirState, StationPlayoutOptions};
use radio_server_data::{AirLock, AsRunEntry, IncidentRow, MediaItem, RadioDb, params};
use uuid::Uuid;

use crate::common::playout::{Process, seed, server_options, tone, wait_until};
use crate::common::{TestDatabase, add_station, item, sql};

async fn row_version(db: &RadioDb, station: i32) -> i64 {
    let mut db = db.context();
    let lock = db
        .query::<AirLock>()
        .filter("`StationId` = ?", params![station])
        .first()
        .await
        .unwrap();
    lock.unwrap().row_version
}

async fn on_air(process: &Process) {
    wait_until("antenne au serveur", 10.0, || process.service.state() == ServerAirState::OnAir).await;
}

struct Fixture {
    database: TestDatabase,
    station: i32,
}

impl Fixture {
    async fn new() -> Self {
        let database = TestDatabase::new().await;
        let station = add_station(&database.db, "ANT").await;
        Fixture { database, station }
    }

    fn db(&self) -> &RadioDb {
        &self.database.db
    }

    fn create(&self, options: StationPlayoutOptions) -> Process {
        Process::create(self.db(), self.station, "ANT", Arc::new(SystemClock), options)
    }

    async fn start(&self) -> Process {
        let process = self.create(server_options());
        process.service.start().await.unwrap();
        on_air(&process).await;
        process
    }

    fn heartbeat(&self, token: Option<Uuid>) -> HeartbeatRequest {
        HeartbeatRequest {
            station_id: self.station,
            client_id: "poste-A".into(),
            client_name: "Studio A".into(),
            holds_air: token.is_some(),
            lock_token: token,
            contract_major: contract_version::MAJOR,
        }
    }

    async fn as_run(&self) -> Vec<AsRunEntry> {
        self.db().context().query::<AsRunEntry>().order_by("`Id`").to_list().await.unwrap()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn server_on_air_reads_the_lock_every_tick_but_writes_its_lease_at_a_third_of_its_length() {
    let fixture = Fixture::new().await;
    let options = StationPlayoutOptions {
        server_lease: Duration::from_secs(6),
        check_interval: Duration::from_millis(50),
        ..server_options()
    };
    let process = fixture.create(options);
    process.service.start().await.unwrap();
    on_air(&process).await;

    let first = row_version(fixture.db(), fixture.station).await;
    let started = std::time::Instant::now();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let writes = row_version(fixture.db(), fixture.station).await - first;
    let allowed = started.elapsed().as_secs() as i64 / 2 + 1;
    assert!(
        writes <= allowed,
        "bail de 6 s : une ecriture toutes les 2 s au plus, et plus une par tour (ici 30), recu {writes}"
    );

    tokio::time::sleep(Duration::from_millis(1500)).await;
    let writes = row_version(fixture.db(), fixture.station).await - first;
    assert!(writes >= 1, "le bail se renouvelle bien, au tiers de sa duree");
    assert_eq!(process.service.last_known_lock().holder_id.as_deref(), Some("srv-test:server"));
    process.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_studio_takes_the_air_and_gives_it_back() {
    let fixture = Fixture::new().await;
    let ids = seed(fixture.db(), fixture.station, [tone("A", 60.0), tone("B", 60.0)]).await;
    let process = fixture.create(server_options());
    let (states, incidents) = (Arc::new(Mutex::new(Vec::new())), Arc::new(Mutex::new(Vec::<IncidentDto>::new())));
    let (seen, raised) = (Arc::clone(&states), Arc::clone(&incidents));
    process
        .service
        .state_changed()
        .subscribe(move |state| seen.lock().unwrap().push(*state));
    process
        .service
        .incident_raised()
        .subscribe(move |incident| raised.lock().unwrap().push(incident.clone()));
    process.service.start().await.unwrap();
    wait_until("A a l'antenne", 10.0, || process.current() == Some(ids[0])).await;
    assert!(process.service.get_state().server_on_air);

    let newer = HeartbeatRequest {
        contract_major: contract_version::MAJOR + 1,
        ..fixture.heartbeat(None)
    };
    let refused = process.service.heartbeat(&newer).await.unwrap();
    assert!(!refused.accepted);
    let expected = format!(
        "Version de contrat {} incompatible avec {}",
        contract_version::MAJOR + 1,
        contract_version::MAJOR
    );
    assert_eq!(refused.message, Some(expected));

    let taken = process.service.request_client_control("poste-A", "Studio A", false).await.unwrap();
    assert!(taken.granted);
    assert_eq!(process.service.state(), ServerAirState::Standby, "des le retour de l'appel");
    let token = taken.token.unwrap();
    let alive = process.service.heartbeat(&fixture.heartbeat(Some(token))).await.unwrap();
    assert!(alive.accepted && alive.lease_renewed);
    let stranger = process.service.heartbeat(&fixture.heartbeat(Some(Uuid::new_v4()))).await.unwrap();
    assert!(stranger.accepted && !stranger.lease_renewed);
    assert_eq!(stranger.message.as_deref(), Some("Bail non renouvelé : l'antenne a changé de main"));
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(
        process.service.state(),
        ServerAirState::Standby,
        "l'arbitre laisse l'antenne au studio"
    );

    assert!(!process.service.release_client_control("poste-A", Uuid::new_v4()).await.unwrap());
    assert!(process.service.release_client_control("poste-A", token).await.unwrap());
    on_air(&process).await;
    process.flushed().await;
    let messages: Vec<String> = incidents
        .lock()
        .unwrap()
        .iter()
        .filter(|i| i.kind == "antenne")
        .map(|i| i.message.clone())
        .collect();
    assert_eq!(
        messages,
        ["Antenne prise par le poste « Studio A »", "Antenne rendue par le poste « poste-A »"]
    );
    use ServerAirState::{OnAir, Standby};
    assert_eq!(*states.lock().unwrap(), [Standby, OnAir, Standby, OnAir]);
    let saved = fixture.db().context().query::<IncidentRow>().count().await.unwrap();
    assert!(saved >= 2, "les incidents vont en base");
    process.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_silent_studio_loses_the_air_when_its_lease_ends() {
    let fixture = Fixture::new().await;
    let options = StationPlayoutOptions {
        client_lease: Duration::from_millis(600),
        ..server_options()
    };
    let process = fixture.create(options);
    process.service.start().await.unwrap();
    on_air(&process).await;
    let taken = process.service.request_client_control("poste-A", "Studio A", false).await.unwrap();
    assert!(taken.granted);
    on_air(&process).await;
    process.flushed().await;
    let mut db = fixture.db().context();
    let incidents = db
        .query::<IncidentRow>()
        .filter("`Kind` = 'reprise' AND `Message` LIKE 'Client%'", params![]);
    let messages: Vec<String> = incidents.columns("`Message`").await.unwrap();
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(
        messages[0].starts_with("Client « Studio A » perdu (bail expiré depuis "),
        "{messages:?}"
    );
    assert!(messages[0].ends_with(" s) : le serveur reprend l'antenne"), "{messages:?}");
    drop(db);
    process.stop().await;
}

/// Version C# : l'arbitre qui avait lu le verrou « au serveur » juste avant la prise d'antenne remettait le serveur a l'antenne par-dessus le studio, jusqu'au tour
/// suivant. Beaucoup de prises d'affilee, arbitre au plus vite.
#[tokio::test(flavor = "multi_thread")]
async fn the_arbiter_never_puts_the_server_over_a_studio_that_just_took_the_air() {
    let fixture = Fixture::new().await;
    let process = fixture.create(StationPlayoutOptions {
        check_interval: Duration::from_millis(1),
        ..server_options()
    });
    process.service.start().await.unwrap();
    let stolen = Arc::new(AtomicI32::new(0));
    let studio = Arc::new(AtomicI32::new(0));
    let (count, holds) = (Arc::clone(&stolen), Arc::clone(&studio));
    process.service.state_changed().subscribe(move |state| {
        if *state == ServerAirState::OnAir && holds.load(Ordering::SeqCst) == 1 {
            count.fetch_add(1, Ordering::SeqCst);
        }
    });
    for _ in 0..40 {
        on_air(&process).await;
        let taken = process.service.request_client_control("poste-A", "Studio A", false).await.unwrap();
        studio.store(1, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(5)).await;
        studio.store(0, Ordering::SeqCst);
        assert!(
            process
                .service
                .release_client_control("poste-A", taken.token.unwrap())
                .await
                .unwrap()
        );
    }
    assert_eq!(stolen.load(Ordering::SeqCst), 0);
    process.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_line_played_by_the_server_is_written_with_its_listeners_and_counts_a_play() {
    let fixture = Fixture::new().await;
    let mut media = item(fixture.station, "test", "A", "/m/a.wav");
    fixture.db().context().add(&mut media).await.unwrap();
    let mut line = tone("A", 1.0);
    line.media_item_id = Some(media.id);
    let ids = seed(fixture.db(), fixture.station, [line, tone("B", 60.0)]).await;
    let process = fixture.create(server_options());
    let count = Arc::new(AtomicI32::new(10));
    let read = Arc::clone(&count);
    process
        .service
        .set_listener_count(Some(Arc::new(move || Some(read.fetch_add(1, Ordering::SeqCst)))));
    process.service.start().await.unwrap();
    wait_until("A finit", 15.0, || {
        process.current() == Some(ids[1]) && process.entry(ids[0]).status == EntryStatus::Played
    })
    .await;
    wait_until("as-run mis en file", 5.0, || count.load(Ordering::SeqCst) >= 13).await;
    process.flushed().await;

    let rows = fixture.as_run().await;
    assert_eq!(rows.len(), 1);
    assert_eq!((rows[0].source.as_str(), rows[0].title.as_str()), ("server", "A"));
    assert!(rows[0].client_key.starts_with(&format!("srv-test:server:{}:", ids[0])));
    assert_eq!(rows[0].listeners_start, Some(10));
    assert!(rows[0].listeners_end > Some(10));
    let mut db = fixture.db().context();
    let media = db
        .query::<MediaItem>()
        .filter("`Id` = ?", params![media.id])
        .first()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(media.play_count, 1);
    drop(db);
    process.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_as_run_pushed_twice_by_a_studio_is_written_once() {
    let fixture = Fixture::new().await;
    let process = fixture.create(server_options());
    let line = |key: &str| AsRunDto {
        client_key: key.into(),
        media_item_id: None,
        playlist_entry_id: Some(3),
        kind: ItemKind::Music,
        title: "T".into(),
        artist: "A".into(),
        started_at_utc: DateTime::utc(2026, 11, 11, 20, 0, 0),
        ended_at_utc: Some(DateTime::utc(2026, 11, 11, 20, 3, 0)),
        played_ms: 180_000,
        source: "client".into(),
        holder_name: "Studio A".into(),
        note: None,
        listeners_start: None,
        listeners_end: None,
    };
    assert_eq!(process.service.accept_as_run(&[]).await.unwrap(), 0);
    let pushed = [line("a"), line("b"), line("a")];
    assert_eq!(process.service.accept_as_run(&pushed).await.unwrap(), 2);
    assert_eq!(process.service.accept_as_run(&[line("b"), line("c")]).await.unwrap(), 1);
    let keys: Vec<String> = fixture.as_run().await.into_iter().map(|r| r.client_key).collect();
    assert_eq!(keys, ["a", "b", "c"]);
    process.stop().await;
}

/// La perte de la base ne coupe jamais l'antenne ; ce qui s'est passe pendant ce temps est ecrit au retour.
#[tokio::test(flavor = "multi_thread")]
async fn a_lost_database_keeps_the_server_on_air_and_everything_is_written_when_it_returns() {
    let fixture = Fixture::new().await;
    let ids = seed(fixture.db(), fixture.station, [tone("A", 2.0), tone("B", 60.0)]).await;
    let process = fixture.start().await;
    wait_until("A a l'antenne", 10.0, || process.current() == Some(ids[0])).await;
    for table in ["AirLocks", "PlaylistEntries", "AsRun"] {
        sql(fixture.db(), &format!("ALTER TABLE `{table}` RENAME TO `{table}_off`")).await;
    }
    wait_until("B enchaine sans la base", 15.0, || {
        process.current() == Some(ids[1]) && process.entry(ids[0]).status == EntryStatus::Played
    })
    .await;
    assert_eq!(process.service.state(), ServerAirState::OnAir);
    for table in ["AirLocks", "PlaylistEntries", "AsRun"] {
        sql(fixture.db(), &format!("ALTER TABLE `{table}_off` RENAME TO `{table}`")).await;
    }
    wait_until("as-run rejoue", 20.0, || process.writer.pending_count() == 0).await;
    process.flushed().await;
    assert_eq!(fixture.as_run().await.len(), 1);
    process.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_clean_stop_gives_the_lock_back_and_leaves_nothing_running() {
    let fixture = Fixture::new().await;
    let process = fixture.start().await;
    let service = Arc::downgrade(&process.service);
    process.stop().await;
    assert!(service.upgrade().is_none(), "plus rien ne tient le service");
    let lock = fixture.db().context().query::<AirLock>().first().await.unwrap().unwrap();
    assert_eq!(lock.holder_id, None);
    assert!(SystemClock.utc_now() > DateTime::default());
}
