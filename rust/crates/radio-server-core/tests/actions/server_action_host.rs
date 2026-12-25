//! Porte de `ServerActionHostTests.cs` : service d'antenne reel sur la sortie logicielle, moteur d'actions pilote par une horloge manuelle. Verifie ce qui arrive dans
//! la playlist, pas le son.

use std::collections::HashSet;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use radio_audio::TimeSpan;
use radio_automation::actions::{ActionContext, ActionEngine, ActionEngineOptions, ActionHost, ActionRunResult, EventSchedule};
use radio_automation::playlist_edit_rules::PlaylistEditContext;
use radio_automation::{
    Clock, DateTimeSpans, EntryOrigin, EntryStatus, EntryTiming, GapFillRequest, ManualClock, Playlist, PlaylistEntry, PlayoutMode,
    SystemClock,
};
use radio_contracts::{
    ActionListDto, CuePointsDto, DateTime, EventDto, IncidentDto, InsertPosition, ItemKind, LockHolderKind, TimeZone, TriggerBindingDto,
    TriggerKind,
};
use radio_server_core::actions::{EventService, FreeHourOnAir, ServerActionHost, StationActionsOptions, StationActionsRunner};
use radio_server_core::health::{AirFillOptions, AirFillService, AirSafetyActions, ServerAirSafetyActions};
use radio_server_core::scheduling::SchedulingService;
use radio_server_core::scheduling::scheduling_service::Author;
use radio_server_core::scheduling::screen_reservation::screen_integration::INTEGRATED_STATE;
use radio_server_core::{AirLockService, LockRequest, StationPlayoutService};
use radio_server_data::{Category, LogEntryRow, LogHourRow, LogList, MediaItem, MediaItemCategory, RadioDb, params};

use crate::common::playout::{Process, server_options};
use crate::common::{TestDatabase, add_category, add_station, item};
use crate::{actions, xml};

/// Demain 10:00 UTC : les heures fixes posees par les actions sont dans le futur.
fn t0() -> DateTime {
    let now = DateTime::utc_now();
    let midnight = now.minus(TimeSpan::from_ticks(now.time_of_day_ticks()));
    midnight.plus(TimeSpan::from_secs(34 * 3600))
}

fn minutes(count: i64) -> TimeSpan {
    TimeSpan::from_secs(count * 60)
}

struct Fixture {
    database: TestDatabase,
    station: i32,
    music: i32,
    jingles: i32,
    jingle: MediaItem,
    process: Process,
    host: ServerActionHost,
}

impl Fixture {
    /// Un studio fictif tient l'antenne et la boucle de l'automation est arretee : la playlist n'est modifiee que par les actions.
    async fn new() -> Self {
        let database = TestDatabase::new().await;
        let db = &database.db;
        let station = add_station(db, "ACT").await;
        let music = add_category(db, station, "MUS").await;
        let mut classics = Category {
            station_id: station,
            code: "CLASSIQUES".into(),
            name: "Classiques".into(),
            parent_id: Some(music),
            ..Default::default()
        };
        db.context().add(&mut classics).await.unwrap();
        let jingles = add_category(db, station, "JIN").await;
        let mut items: Vec<MediaItem> = (0..30)
            .map(|i| MediaItem {
                category_id: Some(if i % 2 == 0 { music } else { classics.id }),
                kind: ItemKind::Music,
                duration_ms: 200_000,
                last_played_at: Some(t0().minus(TimeSpan::from_secs(i * 3600))),
                ..item(station, &format!("Artiste {i}"), &format!("Titre {i}"), &format!("/m/{i:03}.flac"))
            })
            .collect();
        items.push(MediaItem {
            category_id: Some(jingles),
            kind: ItemKind::Jingle,
            duration_ms: 5000,
            ..item(station, "", "Top horaire", "/j/top.wav")
        });
        db.context().add_range(&mut items).await.unwrap();

        let studio = LockRequest {
            station_id: station,
            holder_id: "studio-test",
            holder_name: "Studio test",
            kind: LockHolderKind::Client,
            lease: Duration::from_secs(24 * 3600),
            force: false,
        };
        assert!(AirLockService::new(db).try_acquire(&studio).await.unwrap().granted);
        let process = Process::start(db, station, "ACT", Arc::new(SystemClock), server_options()).await;
        let engine = Arc::clone(process.service.engine());
        tokio::task::spawn_blocking(move || engine.stop()).await.unwrap();
        let host = ServerActionHost::new(Arc::clone(&process.service), db);
        Fixture {
            station,
            music,
            jingles,
            jingle: items.pop().unwrap(),
            process,
            host,
            database,
        }
    }

    fn db(&self) -> &RadioDb {
        &self.database.db
    }

    fn service(&self) -> &Arc<StationPlayoutService> {
        &self.process.service
    }

    fn playlist(&self) -> &Arc<Playlist> {
        self.service().store().playlist()
    }

    fn titles(&self) -> Vec<String> {
        self.playlist().snapshot().into_iter().map(|e| e.title).collect()
    }

    async fn some_music(&self, count: i64) -> Vec<MediaItem> {
        let mut db = self.db().context();
        let music = db.query::<MediaItem>().filter("`Kind` = ?", params![ItemKind::Music]);
        music.order_by("`Id`").take(count).to_list().await.unwrap()
    }

    /// Des titres en attente au depart.
    async fn append_music(&self, count: i64) -> Vec<String> {
        self.service()
            .store()
            .append_media(&self.some_music(count).await, EntryTiming::Normal, None);
        self.titles()
    }

    fn incidents(&self) -> Arc<Mutex<Vec<IncidentDto>>> {
        let incidents = Arc::<Mutex<Vec<IncidentDto>>>::default();
        let seen = Arc::clone(&incidents);
        self.service()
            .incident_raised()
            .subscribe(move |i: &IncidentDto| seen.lock().unwrap().push(i.clone()));
        incidents
    }

    async fn insert_list(&self, list: &str, timing: EntryTiming, fixed: Option<DateTime>, nominal: DateTime) -> i32 {
        let run = context(nominal);
        self.host
            .insert_list(&run, list, InsertPosition::Next, timing, fixed)
            .await
            .unwrap()
    }

    async fn log_list(&self, code: &str, name: &str, minute: i32) -> i32 {
        let mut list = LogList {
            station_id: self.station,
            code: code.into(),
            name: name.into(),
            insert_offset_min: Some(minute),
            ..Default::default()
        };
        self.db().context().add(&mut list).await.unwrap();
        list.id
    }

    /// Ligne de :15 dans une heure ; `screen` : copie d'un ecran dans l'heure principale.
    fn row(&self, position: i32, title: &str, screen: Option<i32>) -> LogEntryRow {
        LogEntryRow {
            station_id: self.station,
            position,
            media_item_id: Some(self.jingle.id),
            kind: ItemKind::Jingle,
            title: title.into(),
            file_path: self.jingle.file_path.clone(),
            duration_ms: 5000,
            cue_out_ms: Some(5000),
            air_length_ms: 5000,
            scheduled_at_utc: t0().plus(TimeSpan::from_secs(15 * 60 + 5 * i64::from(position))),
            screen_list_id: screen,
            screen_name: screen.map(|_| "Ecran pub H15".into()),
            ..Default::default()
        }
    }

    async fn log_hour(&self, list: i32, state: i32, entries: Vec<LogEntryRow>) -> i64 {
        let mut hour = LogHourRow {
            station_id: self.station,
            log_list_id: list,
            hour_start_utc: t0(),
            clock_name: Some("Pub".into()),
            state,
            entries,
            ..Default::default()
        };
        self.db().context().add(&mut hour).await.unwrap();
        hour.id
    }

    async fn hour_state(&self, id: i64) -> i32 {
        let mut db = self.db().context();
        let hour = db.query::<LogHourRow>().filter("`Id` = ?", params![id]).first().await.unwrap();
        hour.unwrap().state
    }

    async fn stop(self) {
        drop(self.host);
        self.process.stop().await;
    }

    fn runner(&self, clock: &Arc<ManualClock>, free_hour_on_air: Option<FreeHourOnAir>) -> StationActionsRunner {
        let host = ServerActionHost::new(Arc::clone(self.service()), self.db());
        let options = StationActionsOptions {
            engine: ActionEngineOptions {
                poll: Duration::from_secs(3600),
                ..Default::default()
            },
            free_hour_on_air,
            ..Default::default()
        };
        let (service, events) = (Arc::clone(self.service()), EventService::new(self.db()));
        StationActionsRunner::new(service, events, Arc::new(host), TimeZone::UTC, clock.clone(), options)
    }

    async fn save_event(&self, name: &str, actions: &str) {
        let event = EventDto {
            id: 0,
            station_id: self.station,
            name: name.into(),
            is_enabled: true,
            schedule: EventSchedule::hourly("0", 0, 120).to_dto(),
            actions_xml: xml(actions),
            last_fired_utc: None,
            next_utc: None,
        };
        EventService::new(self.db()).save_event(&event, None).await.unwrap();
    }

    async fn save_startup(&self, actions: &str) {
        let binding = TriggerBindingDto {
            id: 0,
            station_id: self.station,
            kind: TriggerKind::Startup,
            key: "*".into(),
            name: Some("Démarrage".into()),
            is_enabled: true,
            actions_xml: xml(actions),
        };
        EventService::new(self.db()).save_binding(&binding).await.unwrap();
    }
}

fn context(nominal_utc: DateTime) -> ActionContext {
    ActionContext {
        trigger: TriggerKind::Time,
        key: "test".into(),
        fired_utc: nominal_utc,
        nominal_utc,
        source_name: None,
        on_schedule: false,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_source_category_also_draws_the_titles_that_are_in_it_as_secondary() {
    // Une categorie qui ne range aucun titre en tire quand meme ceux qui y sont en secondaire.
    let fixture = Fixture::new().await;
    let dance = add_category(fixture.db(), fixture.station, "DANSE").await;
    let also: HashSet<i64> = fixture.some_music(2).await.iter().map(|m| m.id).collect();
    for media_item_id in &also {
        let mut link = MediaItemCategory {
            media_item_id: *media_item_id,
            category_id: dance,
            ..Default::default()
        };
        fixture.db().context().add(&mut link).await.unwrap();
    }
    let run = context(t0());
    let draw = fixture
        .host
        .insert_from_source(&run, Some(dance), None, 5, InsertPosition::End, EntryTiming::Normal, None);
    assert_eq!(draw.await.unwrap(), 2);
    let drawn: Vec<i64> = fixture.playlist().snapshot().iter().filter_map(|e| e.media_item_id).collect();
    assert_eq!(drawn.len(), 2);
    assert_eq!(drawn.into_iter().collect::<HashSet<_>>(), also);
    fixture.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn insert_positions_fixed_times_source_picks_and_errors_behave_as_specified() {
    let fixture = Fixture::new().await;
    let host = &fixture.host;
    let initial = fixture.append_music(3).await;
    let run = context(t0());
    let insert = |id, path, position, timing, at| host.insert_media(&run, id, path, position, timing, at);
    use EntryTiming::{Hard, Normal, Soft};
    use InsertPosition::{End, Next, Top};
    let (hard_at, soft_at) = (t0().plus(minutes(5)), t0().plus(minutes(30)));
    insert(Some(fixture.jingle.id), None, Top, Hard, Some(hard_at)).await.unwrap();
    insert(None, Some("/m/010.flac"), Next, Normal, None).await.unwrap();
    insert(None, Some("/srv/hors-base/promo.wav"), End, Soft, Some(soft_at))
        .await
        .unwrap();
    let list = fixture.playlist().snapshot();
    let expected = ["Top horaire", "Titre 10", &initial[0], &initial[1], &initial[2], "promo"];
    assert_eq!(fixture.titles(), expected);
    assert_eq!(
        (list[0].timing, list[0].fixed_time_utc, list[0].kind),
        (Hard, Some(hard_at), ItemKind::Jingle)
    );
    assert_eq!((list[5].timing, list[5].kind), (Soft, ItemKind::Other));
    assert!(
        list.iter()
            .all(|e| e.note.as_deref() == Some("action") || initial.contains(&e.title))
    );

    let draw = |category, count| host.insert_from_source(&run, Some(category), None, count, End, Normal, None);
    assert_eq!(draw(fixture.music, 3).await.unwrap(), 3);
    let added = &fixture.playlist().snapshot()[6..];
    assert!(
        added
            .iter()
            .all(|e| e.kind == ItemKind::Music && e.note.as_deref() == Some("action"))
    );
    let ids: HashSet<Option<i64>> = added.iter().map(|e| e.media_item_id).collect();
    assert_eq!(ids.len(), 3);
    let waiting = list.iter().map(|e| e.media_item_id).filter(Option::is_some);
    assert!(
        waiting.into_iter().all(|id| !ids.contains(&id)),
        "pas de doublon avec ce qui attend deja"
    );
    assert_eq!(
        draw(fixture.jingles, 5).await.unwrap(),
        0,
        "le seul jingle est deja en attente dans la playlist"
    );
    assert_eq!(draw(9999, 1).await.unwrap(), 0);

    let unknown = insert(Some(123_456), None, Next, Normal, None).await.unwrap_err().to_string();
    assert!(unknown.contains("introuvable"), "{unknown}");

    let incidents = fixture.incidents();
    host.log(&run, "Warning", "attention").await.unwrap();
    host.log(&run, "Info", "simple info").await.unwrap();
    let raised: Vec<_> = incidents
        .lock()
        .unwrap()
        .iter()
        .map(|i| (i.kind.clone(), i.message.clone()))
        .collect();
    assert_eq!(raised, [("action".to_owned(), "attention".to_owned())]);
    host.set_mode(&run, PlayoutMode::Assist).await.unwrap();
    assert_eq!(fixture.service().engine().mode(), PlayoutMode::Assist);
    fixture.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn runner_loads_definitions_fires_a_timed_event_and_the_startup_trigger() {
    let fixture = Fixture::new().await;
    let events = EventService::new(fixture.db());
    let top = format!(
        "InsertMedia id={} position=Top timing=Hard; InsertFromSource category={} count=2",
        fixture.jingle.id, fixture.music
    );
    let list = ActionListDto {
        id: 0,
        station_id: fixture.station,
        name: "Top".into(),
        xml: xml(&top),
    };
    events.save_list(&list).await.unwrap();
    fixture.save_event("Top horaire", "RunList name=Top").await;
    fixture.save_startup("SetMode mode=Auto; Log level=Info message=démarré").await;

    let clock = Arc::new(ManualClock::new(t0().plus(minutes(30))));
    let runner = fixture.runner(&clock, None);
    let results = Arc::<Mutex<Vec<ActionRunResult>>>::default();
    let seen = Arc::clone(&results);
    runner.engine().executed().subscribe(move |r| seen.lock().unwrap().push(r.clone()));
    runner.start().await.unwrap();
    {
        let results = results.lock().unwrap();
        let startup: Vec<_> = results.iter().filter(|r| r.context.trigger == TriggerKind::Startup).collect();
        assert!(startup.len() == 1 && startup[0].executed == 2, "{results:?}");
    }
    let upcoming = runner.engine().upcoming();
    assert_eq!(upcoming.len(), 1);
    assert_eq!(upcoming[0].fire_utc, Some(t0().plus(minutes(58))), "avance de 2 min sur 11:00");

    clock.set(t0().plus(minutes(58)));
    assert_eq!(runner.engine().tick().await, 1);
    let list = fixture.playlist().snapshot();
    assert_eq!(list.len(), 3);
    assert_eq!(list[0].title, "Top horaire");
    let eleven = t0().plus(minutes(60));
    assert_eq!(list[0].fixed_time_utc, Some(eleven), "heure nominale, pas heure de tir");
    assert!(list[1..].iter().all(|e| e.kind == ItemKind::Music));

    fixture.process.flushed().await;
    assert_eq!(events.get_events(fixture.station).await.unwrap()[0].last_fired_utc, Some(eleven));
    runner.dispose().await;
    fixture.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn insert_list_loads_the_planned_hour_of_a_separate_list_once_and_links_playlist_ids() {
    let fixture = Fixture::new().await;
    let initial = fixture.append_music(2).await;
    let list = fixture.log_list("PUB15", "Écran pub H15", 15).await;
    let spot = |i: i32| LogEntryRow {
        source_label: Some("PUB15".into()),
        ..fixture.row(i, &format!("Spot {}", i + 1), None)
    };
    let hour = fixture.log_hour(list, 0, vec![spot(0), spot(1)]).await;

    let at = t0().plus(minutes(15));
    assert_eq!(fixture.insert_list("pub15", EntryTiming::Hard, Some(at), at).await, 2);
    let lines = fixture.playlist().snapshot();
    assert_eq!(fixture.titles(), [&initial[0], "Spot 1", "Spot 2", &initial[1]]);
    assert_eq!((lines[1].timing, lines[1].fixed_time_utc), (EntryTiming::Hard, Some(at)));
    assert_eq!(lines[2].timing, EntryTiming::Normal);
    assert_eq!(lines[1].note.as_deref(), Some("PUB15"));
    assert_eq!(fixture.hour_state(hour).await, 1, "inseree : ne sera pas rejouee");
    let mut db = fixture.db().context();
    let rows = db
        .query::<LogEntryRow>()
        .filter("`LogHourId` = ?", params![hour])
        .order_by("`Position`");
    let linked: Vec<Option<i64>> = rows.to_list().await.unwrap().iter().map(|r| r.playlist_entry_id).collect();
    drop(db);
    // Les identifiants de la playlist, pas ceux des copies avant insertion.
    assert_eq!(linked, [Some(lines[1].id), Some(lines[2].id)]);

    assert_eq!(fixture.insert_list("PUB15", EntryTiming::Normal, None, at).await, 0, "deja inseree");
    assert_eq!(fixture.insert_list("INCONNUE", EntryTiming::Normal, None, t0()).await, 0);
    fixture.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn insert_list_does_not_insert_a_screen_integrated_in_the_main_hour_twice() {
    // Complement ADR-0011 du 2026-09-30 : l'heure principale porte deja les lignes de PUB15, l'heure de l'ecran est integree ; l'evenement de :15 ne l'insere pas une
    // seconde fois et ce n'est pas une erreur. PUB45, sans copie : insere.
    let fixture = Fixture::new().await;
    fixture.append_music(2).await;
    let pub15 = fixture.log_list("PUB15", "Ecran pub H15", 15).await;
    let pub45 = fixture.log_list("PUB45", "Ecran pub H45", 45).await;
    let main = vec![
        fixture.row(0, "Titre avant", None),
        fixture.row(1, "Spot 1", Some(pub15)),
        fixture.row(2, "Spot 2", Some(pub15)),
    ];
    fixture.log_hour(0, 1, main).await;
    let spots = vec![fixture.row(0, "Spot 1", None), fixture.row(1, "Spot 2", None)];
    let screen = fixture.log_hour(pub15, INTEGRATED_STATE, spots).await;
    // Integree sans copie : incoherent.
    fixture
        .log_hour(pub45, INTEGRATED_STATE, vec![fixture.row(0, "Spot H45", None)])
        .await;
    let before = fixture.titles();

    let quarter = t0().plus(minutes(15));
    let already = fixture.insert_list("PUB15", EntryTiming::Normal, None, quarter).await;
    assert_eq!(already, 2, "les deux lignes deja dans l'heure principale : pas une erreur");
    assert_eq!(fixture.titles(), before, "aucune seconde insertion");
    assert_eq!(fixture.hour_state(screen).await, INTEGRATED_STATE);

    // Etat integre sans copie dans l'heure principale : l'ecran passe quand meme par son evenement, groupe au poste.
    assert_eq!(
        fixture
            .insert_list("PUB45", EntryTiming::Normal, None, t0().plus(minutes(45)))
            .await,
        1
    );
    let list = fixture.playlist().snapshot();
    let inserted = list.iter().find(|e| e.title == "Spot H45").unwrap();
    assert_eq!(inserted.screen.as_deref(), Some("Ecran pub H45"));
    assert_eq!(inserted.note.as_deref(), Some("PUB45"));

    // Moteur d'actions : le retour > 0 n'est pas une erreur « liste inconnue ou sans heure planifiee ».
    let host = ServerActionHost::new(Arc::clone(fixture.service()), fixture.db());
    let clock: Arc<dyn Clock> = Arc::new(ManualClock::new(quarter));
    let engine = ActionEngine::new(Arc::new(host), clock, TimeZone::UTC, ActionEngineOptions::default());
    let result = engine.run(&actions("InsertList list=PUB15"), &context(quarter)).await;
    assert!(result.success(), "{:?}", result.errors);
    drop(engine);
    fixture.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn insert_list_inserts_nothing_once_the_screen_is_removed_from_its_hour() {
    // « Retirer l'écran de cette heure » (contrat 1.29) : l'heure de l'ecran est videe dans sa liste ; son evenement passe et n'insere rien.
    let fixture = Fixture::new().await;
    fixture.append_music(2).await;
    let pub15 = fixture.log_list("PUB15", "Ecran pub H15", 15).await;
    let main = vec![
        fixture.row(0, "Titre avant", None),
        fixture.row(1, "Spot 1", Some(pub15)),
        fixture.row(2, "Spot 2", Some(pub15)),
    ];
    let main = fixture.log_hour(0, 0, main).await;
    let spots = vec![fixture.row(0, "Spot 1", None), fixture.row(1, "Spot 2", None)];
    fixture.log_hour(pub15, INTEGRATED_STATE, spots).await;

    // Un spot retire depuis l'heure : une copie reste, l'evenement ne fait toujours aucune insertion.
    let mut db = fixture.db().context();
    let copies = db
        .query::<LogEntryRow>()
        .filter("`ScreenListId` = ? AND `LogHourId` = ?", params![pub15, main])
        .order_by("`Position`");
    let first = copies.first().await.unwrap().unwrap().id;
    drop(db);
    let scheduling = SchedulingService::new(fixture.db().clone());
    let (before_the_hour, author) = (t0().minus(minutes(60)), Author::new("test", None));
    scheduling
        .remove_screen_line_from_hour(fixture.station, t0(), pub15, first, before_the_hour, author)
        .await
        .unwrap();
    let before = fixture.titles();
    let quarter = t0().plus(minutes(15));
    let left = fixture.insert_list("PUB15", EntryTiming::Normal, None, quarter).await;
    assert_eq!(left, 1, "la copie restante est dans l'heure : pas de seconde insertion");
    assert_eq!(fixture.titles(), before);

    let removal = scheduling
        .remove_screen_from_hour(fixture.station, t0(), pub15, before_the_hour, author)
        .await
        .unwrap();
    assert_eq!(removal.removed, ["Spot 2"]);
    let left = fixture.insert_list("PUB15", EntryTiming::Normal, None, quarter).await;
    assert_eq!(left, 0, "l'ecran retire n'est pas reinsere");
    assert_eq!(fixture.titles(), before);
    fixture.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn operator_insertions_are_manual_and_actions_are_not() {
    let fixture = Fixture::new().await;
    let host = &fixture.host;
    let music = fixture.some_music(1).await[0].id;
    let run = context(t0());
    let (end, normal) = (InsertPosition::End, EntryTiming::Normal);
    // Action ou evenement, commande Insert d'un poste, glisser-deposer d'un poste.
    host.insert_media(&run, Some(music), None, end, normal, None).await.unwrap();
    host.insert_media_as(Some(music), None, end, normal, None, EntryOrigin::Manual)
        .await
        .unwrap();
    host.insert_media_at(&run, music, 99).await.unwrap();
    let first = fixture.playlist().with(|list| list[0].clone());
    first.set_status(EntryStatus::Played);
    fixture.playlist().recycle(first.id());
    use EntryOrigin::{Manual, Other};
    let origins: Vec<EntryOrigin> = fixture.playlist().snapshot().iter().map(|e| e.origin).collect();
    assert_eq!(origins, [Other, Manual, Manual, Manual]);
    fixture.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_operator_insertion_reads_the_air_state_after_the_database_and_just_before_inserting() {
    // Complement ADR-0008 du 2026-11-15 : ici, la ligne en tete devient « engagee » pendant la lecture en base ; l'insertion la respecte.
    let fixture = Fixture::new().await;
    let music = fixture.some_music(1).await[0].id;
    let playlist = fixture.playlist();
    playlist.clear();
    let line = |title: &str, path: &str| PlaylistEntry {
        title: title.into(),
        artist: "A".into(),
        file_path: path.into(),
        duration_ms: 180_000,
        cues: CuePointsDto {
            cue_out_ms: Some(180_000),
            ..Default::default()
        },
        ..Default::default()
    };
    let next = playlist.append(line("Suivant", "/m/s.flac")).id();
    playlist.append(line("Après", "/m/a.flac"));
    let mut lines_when_read = None;
    let context = || {
        lines_when_read = Some(playlist.snapshot().len());
        PlaylistEditContext {
            is_committed: Some(Arc::new(move |id| id == next)),
            ..PlaylistEditContext::idle(DateTime::utc_now())
        }
    };
    let insert = fixture
        .host
        .insert_by_operator(Some(music), None, Some(0), InsertPosition::Next, context);
    let verdict = insert.await.unwrap();
    assert_eq!(lines_when_read, Some(2), "lu avant que la ligne entre, apres la lecture en base");
    let moved = "placé après « Suivant », qui est déjà en train de partir à l'antenne";
    assert_eq!(verdict.moved.as_deref(), Some(moved));
    let lines = playlist.snapshot();
    assert_eq!(lines.len(), 3);
    assert_eq!((lines[0].title.as_str(), lines[2].title.as_str()), ("Suivant", "Après"));
    assert_eq!(lines[1].media_item_id, Some(music));
    fixture.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn server_safety_actions_fill_gaps_and_silences_with_music_only_even_with_a_jingle_emergency_category() {
    // Complement ADR-0011 / ADR-0015 du 2026-09-29 : une categorie de secours de jingles ne donne jamais un jingle, la musique prend le relais.
    let fixture = Fixture::new().await;
    let options = AirFillOptions {
        emergency_category_id: Some(fixture.jingles),
        seed: Some(3),
        ..Default::default()
    };
    let playlist = Arc::clone(fixture.playlist());
    let fill = Arc::new(AirFillService::new(fixture.station, "ACT", playlist, fixture.db(), options));
    let safety = ServerAirSafetyActions::new(Arc::clone(fixture.service()), Arc::clone(&fill), None);

    let top = t0().plus(minutes(60));
    let half = TimeSpan::from_secs(30);
    let request = GapFillRequest {
        gap: half,
        gap_start_utc: top.minus(half),
        hard_time_utc: top,
    };
    let gap = fill.pick_gap_filler(&request).await.unwrap().expect("un titre");
    assert_eq!(gap.entries.len(), 1);
    assert_eq!(gap.entries[0].kind, ItemKind::Music);
    assert_ne!(gap.entries[0].media_item_id, Some(fixture.jingle.id));
    assert!(gap.entries[0].air_length() >= half, "le plus court qui couvre le trou");
    assert_eq!(gap.source.as_deref(), Some("toute la musique"));
    assert!(
        fixture.titles().is_empty(),
        "le bouche-trou est rendu a l'automation, qui l'insere elle-meme"
    );

    assert_eq!(safety.emergency_fill(3).await.unwrap(), 3);
    let list = fixture.playlist().snapshot();
    assert_eq!(list.len(), 3);
    let note = Some("secours : toute la musique");
    assert!(
        list.iter().all(|e| e.kind == ItemKind::Music && e.note.as_deref() == note),
        "{list:?}"
    );
    fixture.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn runner_with_a_free_hour_on_air_shifts_a_timed_event_and_never_runs_its_cut() {
    // Complement ADR-0011 du 2026-11-17 : l'assemblage de la station passe les evenements par la garde ; une liaison passe telle quelle.
    let fixture = Fixture::new().await;
    let incidents = fixture.incidents();
    let cut = format!("InsertMedia id={} position=Top timing=Hard; PlayNext", fixture.jingle.id);
    fixture.save_event("Top horaire", &cut).await;
    fixture.save_startup("SetMode mode=Assist").await;
    let asked = Arc::new(AtomicI32::new(0));
    let count = Arc::clone(&asked);
    let free_hour: FreeHourOnAir = Arc::new(move || {
        count.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(Some(t0())) })
    });
    let clock = Arc::new(ManualClock::new(t0().plus(minutes(30))));
    let runner = fixture.runner(&clock, Some(free_hour));
    runner.start().await.unwrap();
    assert_eq!(
        fixture.service().engine().mode(),
        PlayoutMode::Assist,
        "une liaison passe telle quelle"
    );
    assert_eq!(
        asked.load(Ordering::SeqCst),
        0,
        "la question ne se pose que pour une action d'evenement qui couperait"
    );

    clock.set(t0().plus(minutes(58)));
    assert_eq!(runner.engine().tick().await, 1);
    let list = fixture.playlist().snapshot();
    let top = list.iter().find(|e| e.title == "Top horaire").unwrap();
    assert_eq!(
        (top.timing, top.fixed_time_utc),
        (EntryTiming::Normal, None),
        "sans heure fixe : il ne coupe pas l'heure libre"
    );
    assert_eq!(asked.load(Ordering::SeqCst), 2, "l'insertion a heure fixe et PlayNext");
    let messages: Vec<String> = incidents.lock().unwrap().iter().map(|i| i.message.clone()).collect();
    let about = "Événement « Top horaire » de 11:00 pendant l'heure libre de 10 h";
    assert!(
        messages.iter().any(|m| m.contains(about) && m.contains("passe sans heure fixe")),
        "{messages:?}"
    );
    assert!(
        messages.iter().any(|m| m.contains("« PlayNext » n'est pas exécuté")),
        "{messages:?}"
    );
    runner.dispose().await;
    fixture.stop().await;
}
