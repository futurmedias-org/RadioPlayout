//! Porte de `EventServiceTests.cs` : validation, prochaine occurrence, import et export XML.

use chrono::NaiveDate;
use radio_automation::actions::EventSchedule;
use radio_contracts::{ActionListDto, DateTime, EventDto, EventScheduleDto, ScheduleKind, TimeZone, TriggerBindingDto, TriggerKind};
use radio_server_core::actions::{EventService, ImportedDefinitions, StationActionDefinitions};
use radio_server_data::{EventRow, RadioDb, Station, params};

use crate::common::{TestDatabase, invalid, malformed};
use crate::xml;

const PARIS: TimeZone = TimeZone::Europe__Paris;

struct Fixture {
    database: TestDatabase,
    station: i32,
    service: EventService,
}

async fn station(db: &RadioDb, code: &str) -> i32 {
    let mut station = Station {
        code: code.into(),
        name: code.into(),
        time_zone: "Europe/Paris".into(),
        ..Default::default()
    };
    db.context().add(&mut station).await.unwrap();
    station.id
}

impl Fixture {
    async fn new() -> Self {
        let database = TestDatabase::new().await;
        let station = station(&database.db, "RADIO").await;
        let service = EventService::new(&database.db);
        Fixture {
            database,
            station,
            service,
        }
    }

    fn event(&self, name: &str, schedule: EventScheduleDto, actions_xml: String) -> EventDto {
        EventDto {
            id: 0,
            station_id: self.station,
            name: name.into(),
            is_enabled: true,
            schedule,
            actions_xml,
            last_fired_utc: None,
            next_utc: None,
        }
    }

    fn binding(&self, kind: TriggerKind, key: &str, name: Option<&str>, actions: &str) -> TriggerBindingDto {
        TriggerBindingDto {
            id: 0,
            station_id: self.station,
            kind,
            key: key.into(),
            name: name.map(str::to_owned),
            is_enabled: true,
            actions_xml: xml(actions),
        }
    }

    async fn save_list(&self, name: &str, actions: &str) {
        let list = ActionListDto {
            id: 0,
            station_id: self.station,
            name: name.into(),
            xml: xml(actions),
        };
        self.service.save_list(&list).await.unwrap();
    }

    async fn save(&self, event: &EventDto) -> EventDto {
        self.service.save_event(event, None).await.unwrap()
    }
}

fn daily(hour: i32, minute: i32, lead: i32) -> EventScheduleDto {
    EventSchedule::daily_at(hour, minute, 0, lead).to_dto()
}

#[tokio::test]
async fn event_round_trip_with_next_occurrence_and_validation() {
    let fixture = Fixture::new().await;
    let service = &fixture.service;
    let flash = fixture.event(
        "Flash",
        daily(12, 0, 60),
        xml("InsertMedia id=7 position=Top timing=Hard; PlayNext"),
    );
    let saved = service.save_event(&flash, Some("marc")).await.unwrap();
    assert!(saved.id > 0);
    let next = saved.next_utc.expect("prochaine occurrence");
    assert_eq!(next.in_zone(PARIS).naive().format("%H:%M:%S").to_string(), "12:00:00");

    // Mise a jour par nom : pas de doublon.
    let update = EventDto {
        id: 0,
        schedule: daily(13, 0, 0),
        is_enabled: false,
        ..saved
    };
    fixture.save(&update).await;
    let all = service.get_events(fixture.station).await.unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].schedule.hours_mask, 1 << 13);
    assert_eq!(all[0].next_utc, None, "desactive");

    let refused = async |event: EventDto| invalid(service.save_event(&event, None).await);
    let teleport = "<ActionList version=\"1\"><Teleport/></ActionList>";
    let text = refused(fixture.event("Bad", daily(1, 0, 0), teleport.into())).await;
    assert!(text.contains("Teleport"), "{text}");
    let bad_minutes = EventScheduleDto {
        minutes: "0,61".into(),
        ..daily(1, 0, 0)
    };
    malformed(service.save_event(&fixture.event("Bad", bad_minutes, xml("PlayNext")), None).await);
    let without_date = EventScheduleDto {
        kind: ScheduleKind::Once,
        once_local: None,
        days_mask: 0,
        hours_mask: 0,
        ..daily(0, 0, 0)
    };
    refused(fixture.event("Bad", without_date, xml("PlayNext"))).await;

    assert!(service.delete_event(fixture.station, "Flash").await.unwrap());
    assert!(!service.delete_event(fixture.station, "Flash").await.unwrap());
}

#[tokio::test]
async fn bindings_lists_and_definitions_load_for_the_engine() {
    let fixture = Fixture::new().await;
    let service = &fixture.service;
    fixture.save_list("Habillage", "InsertMedia id=1; PlayNext").await;
    let top = fixture.binding(TriggerKind::Button, "TOP", Some("Bouton top"), "RunList name=Habillage");
    let news = fixture.binding(TriggerKind::ItemEnd, "News", None, "SetMode mode=Auto");
    service.save_binding(&top).await.unwrap();
    service.save_binding(&news).await.unwrap();
    let hourly = EventSchedule::hourly("0", 0, 0).to_dto();
    fixture.save(&fixture.event("Top", hourly, xml("RunList name=Habillage"))).await;

    let definitions = service.load_definitions(fixture.station).await.unwrap();
    assert_eq!(definitions.time_zone, PARIS);
    assert_eq!(definitions.events.len(), 1);
    assert_eq!(definitions.events[0].actions.to_text(), "RunList name=Habillage");
    assert_eq!(definitions.bindings.len(), 2);
    assert_eq!(definitions.lists.len(), 1);
    assert_eq!(definitions.lists[0].name.as_deref(), Some("Habillage"));

    let empty_key = fixture.binding(TriggerKind::Button, " ", None, "PlayNext");
    invalid(service.save_binding(&empty_key).await);
    let first = service.get_bindings(fixture.station).await.unwrap()[0].id;
    assert!(service.delete_binding(fixture.station, first).await.unwrap());
    assert_eq!(service.get_bindings(fixture.station).await.unwrap().len(), 1);
}

/// Ce que le moteur recoit, sans les identifiants ni la station.
fn content(definitions: &StationActionDefinitions) -> Vec<String> {
    let events = definitions.events.iter();
    let events = events.map(|e| format!("{} {:?} {}", e.name, e.schedule, e.actions.to_xml().unwrap()));
    let bindings = definitions.bindings.iter();
    let bindings = bindings.map(|b| format!("{:?} {} {:?} {}", b.kind, b.key, b.name, b.actions.to_xml().unwrap()));
    let lists = definitions.lists.iter().map(|l| format!("{:?} {}", l.name, l.to_xml().unwrap()));
    events.chain(bindings).chain(lists).collect()
}

#[tokio::test]
async fn export_then_import_with_replace_reproduces_the_definitions_exactly() {
    let fixture = Fixture::new().await;
    let service = &fixture.service;
    fixture.save_list("Habillage", "InsertMedia id=1 timing=Soft; PlayNext").await;
    let gpio = fixture.binding(TriggerKind::Gpio, "gpi1:3:up", Some("Micro"), "Fade seconds=1.5");
    service.save_binding(&gpio).await.unwrap();
    let weekly = EventScheduleDto {
        kind: ScheduleKind::Weekly,
        once_local: None,
        days_mask: EventSchedule::days_mask_of(&[1, 5]),
        hours_mask: EventSchedule::hours_mask_of(&[7, 8, 9]),
        minutes: "0,30".into(),
        second: 5,
        from_date: NaiveDate::from_ymd_opt(2026, 9, 1),
        to_date: NaiveDate::from_ymd_opt(2026, 12, 31),
        lead_seconds: 90,
    };
    let journal = "InsertMedia id=42 position=Top timing=Hard; Log level=Warning message=\"Journal lancé\"";
    fixture.save(&fixture.event("Journal", weekly, xml(journal))).await;
    let new_year = EventSchedule::once(DateTime::utc(2027, 1, 1, 0, 0, 0), 0).to_dto();
    let wishes = "InsertMedia file=/srv/audio/voeux.wav position=Top timing=Hard";
    fixture.save(&fixture.event("Voeux", new_year, xml(wishes))).await;

    let exported = service.export_xml(fixture.station).await.unwrap();
    for part in [
        "<RadioEvents version=\"1\" station=\"RADIO\"",
        "<Event name=\"Journal\"",
        "lead=\"90\"",
        "<Binding kind=\"Gpio\" key=\"gpi1:3:up\"",
        "<List name=\"Habillage\"",
    ] {
        assert!(exported.contains(part), "{part} absent de {exported}");
    }

    // Import sur une station vierge : memes definitions.
    let before = service.load_definitions(fixture.station).await.unwrap();
    let other = station(&fixture.database.db, "B").await;
    let counts = ImportedDefinitions {
        events: 2,
        bindings: 1,
        lists: 1,
    };
    assert_eq!(service.import_xml(other, &exported, false).await.unwrap(), counts);
    let after = service.load_definitions(other).await.unwrap();
    assert_eq!(content(&after), content(&before));

    // Reimport sans remplacement : les evenements et listes du meme nom sont remplaces, les liaisons ajoutees (pas de cle naturelle) ; avec : tout est remis a plat.
    service.import_xml(other, &exported, false).await.unwrap();
    assert_eq!(service.get_events(other).await.unwrap().len(), 2);
    assert_eq!(service.get_bindings(other).await.unwrap().len(), 2);
    service.import_xml(other, &exported, true).await.unwrap();
    assert_eq!(service.get_bindings(other).await.unwrap().len(), 1);

    let unknown =
        "<RadioEvents version=\"1\"><Event name=\"x\" kind=\"Daily\"><ActionList version=\"1\"><Nope/></ActionList></Event></RadioEvents>";
    malformed(service.import_xml(other, unknown, false).await);
    assert_eq!(service.get_events(other).await.unwrap().len(), 2, "import refuse : rien ne change");
}

#[tokio::test]
async fn a_last_fire_is_written_on_its_event_only() {
    let fixture = Fixture::new().await;
    let fired = fixture.save(&fixture.event("A", daily(1, 0, 0), xml("PlayNext"))).await;
    fixture.save(&fixture.event("B", daily(2, 0, 0), xml("PlayNext"))).await;
    fixture.service.mark_fired(fired.id, DateTime::utc(2026, 11, 1, 1, 0, 0)).await;
    let mut db = fixture.database.db.context();
    let rows = db.query::<EventRow>().order_by("`Name`").to_list().await.unwrap();
    let marks: Vec<Option<DateTime>> = rows.iter().map(|r| r.last_fired_utc).collect();
    assert_eq!(marks, [Some(DateTime::utc(2026, 11, 1, 1, 0, 0)), None]);
    drop(db);
    // Un evenement supprime entre-temps ne gene personne.
    fixture.service.mark_fired(987_654, DateTime::utc(2026, 11, 1, 1, 0, 0)).await;
    let mut db = fixture.database.db.context();
    assert_eq!(
        db.query::<EventRow>()
            .filter("`LastFiredUtc` IS NOT NULL", params![])
            .count()
            .await
            .unwrap(),
        1
    );
}
