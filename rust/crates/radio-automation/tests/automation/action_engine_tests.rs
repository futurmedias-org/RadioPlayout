use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use radio_audio::TimeSpan;
use radio_automation::actions::*;
use radio_automation::*;
use radio_contracts::{DateTime, InsertPosition, ItemKind, ScheduleKind, TimeZone, TriggerKind};

use crate::common::{assert_contains, secs, wait_until};

/// Hote bouchonne : enregistre les appels, peut echouer sur commande.
#[derive(Default)]
struct FakeActionHost {
    calls: Mutex<Vec<String>>,
    fail_on: Option<&'static str>,
}

impl FakeActionHost {
    fn record(&self, call: String) -> Result<(), ActionFailure> {
        self.calls.lock().unwrap().push(call.clone());
        match self.fail_on {
            Some(prefix) if call.starts_with(prefix) => Err(format!("panne simulée sur {call}").into()),
            _ => Ok(()),
        }
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

fn time(utc: Option<DateTime>) -> String {
    utc.map_or_else(String::new, |t| t.naive().format("%H:%M:%S").to_string())
}

#[async_trait]
impl ActionHost for FakeActionHost {
    async fn insert_media(
        &self,
        _run: &ActionContext,
        media_item_id: Option<i64>,
        file_path: Option<&str>,
        position: InsertPosition,
        timing: EntryTiming,
        fixed_time_utc: Option<DateTime>,
    ) -> Result<(), ActionFailure> {
        let what = media_item_id.map_or_else(|| file_path.unwrap_or("").to_owned(), |id| id.to_string());
        self.record(format!("insert:{what}:{position}:{timing}:{}", time(fixed_time_utc)))
    }

    async fn insert_from_source(
        &self,
        _run: &ActionContext,
        category_id: Option<i32>,
        _virtual_folder_id: Option<i32>,
        count: i32,
        position: InsertPosition,
        _timing: EntryTiming,
        _fixed_time_utc: Option<DateTime>,
    ) -> Result<i32, ActionFailure> {
        let category = category_id.map_or_else(String::new, |id| id.to_string());
        self.record(format!("source:{category}:{count}:{position}"))?;
        Ok(count - 1) // un de moins que demande : signale sans panne
    }

    async fn insert_list(
        &self,
        _run: &ActionContext,
        list: &str,
        position: InsertPosition,
        timing: EntryTiming,
        fixed_time_utc: Option<DateTime>,
    ) -> Result<i32, ActionFailure> {
        self.record(format!("list:{list}:{position}:{timing}:{}", time(fixed_time_utc)))?;
        Ok(if list.eq_ignore_ascii_case("EMPTY") { 0 } else { 3 })
    }

    async fn play_next(&self, _run: &ActionContext) -> Result<(), ActionFailure> {
        self.record("playnext".to_owned())
    }

    async fn fade(&self, _run: &ActionContext, fade: Option<TimeSpan>) -> Result<(), ActionFailure> {
        self.record(format!("fade:{}", fade.map_or_else(String::new, |f| f.total_seconds().to_string())))
    }

    async fn stop(&self, _run: &ActionContext, fade: bool) -> Result<(), ActionFailure> {
        self.record(format!("stop:{fade}"))
    }

    async fn skip_next(&self, _run: &ActionContext) -> Result<(), ActionFailure> {
        self.record("skip".to_owned())
    }

    async fn resume(&self, _run: &ActionContext) -> Result<(), ActionFailure> {
        self.record("resume".to_owned())
    }

    async fn set_mode(&self, _run: &ActionContext, mode: PlayoutMode) -> Result<(), ActionFailure> {
        self.record(format!("mode:{mode}"))
    }

    async fn trigger_cart(&self, _run: &ActionContext, page: Option<&str>, index: i32) -> Result<(), ActionFailure> {
        self.record(format!("cart:{}:{index}", page.unwrap_or("")))
    }

    async fn stop_carts(&self, _run: &ActionContext, fade: bool) -> Result<(), ActionFailure> {
        self.record(format!("stopcarts:{fade}"))
    }

    async fn log(&self, _run: &ActionContext, level: &str, message: &str) -> Result<(), ActionFailure> {
        self.record(format!("log:{level}:{message}"))
    }
}

struct Bench {
    engine: ActionEngine,
    host: Arc<FakeActionHost>,
    clock: Arc<ManualClock>,
    incidents: Arc<Mutex<Vec<AutomationIncident>>>,
}

fn t0() -> DateTime {
    DateTime::utc(2026, 9, 21, 10, 0, 0)
}

fn after(seconds: i32) -> DateTime {
    t0().plus(secs(f64::from(seconds)))
}

fn build(start: DateTime, host: FakeActionHost) -> Bench {
    let (host, clock) = (Arc::new(host), Arc::new(ManualClock::new(start)));
    let engine = ActionEngine::new(host.clone(), clock.clone(), TimeZone::Europe__Paris, ActionEngineOptions::default());
    let incidents = Arc::new(Mutex::new(Vec::new()));
    let into = incidents.clone();
    engine
        .incident()
        .subscribe(move |i: &AutomationIncident| into.lock().unwrap().push(i.clone()));
    Bench {
        engine,
        host,
        clock,
        incidents,
    }
}

fn list(text: &str) -> ActionList {
    ActionList::parse_text(text, None).unwrap()
}

fn named(text: &str, name: &str) -> ActionList {
    ActionList::parse_text(text, Some(name)).unwrap()
}

fn event(id: i64, name: &str, schedule: EventSchedule, actions: &str) -> ScheduledEvent {
    ScheduledEvent {
        id,
        name: name.to_owned(),
        is_enabled: true,
        schedule,
        actions: named(actions, name),
    }
}

fn hourly(minutes: &str) -> EventSchedule {
    EventSchedule::hourly(minutes, 0, 0)
}

fn context(trigger: TriggerKind) -> ActionContext {
    ActionContext {
        trigger,
        key: "test".to_owned(),
        fired_utc: t0(),
        nominal_utc: t0(),
        source_name: Some("test".to_owned()),
        on_schedule: false,
    }
}

#[tokio::test]
async fn timed_event_fires_once_at_its_time_with_the_nominal_time_for_hard_inserts() {
    let b = build(t0(), FakeActionHost::default());
    // 12:05 Paris = 10:05 UTC, avance 60 s : tir a 10:04, insertion Hard a 10:05
    let schedule = EventSchedule::daily_at(12, 5, 0, 60);
    let flash = event(1, "Flash", schedule, "InsertMedia id=7 position=Top timing=Hard; PlayNext");
    b.engine.set_events(vec![flash]).unwrap();
    assert_eq!(b.engine.upcoming()[0].fire_utc, Some(after(240)));

    b.clock.set(after(239));
    assert_eq!(b.engine.tick().await, 0);
    b.clock.set(after(240));
    assert_eq!(b.engine.tick().await, 1);
    assert_eq!(b.host.calls(), ["insert:7:Top:Hard:10:05:00", "playnext"]);
    b.clock.set(after(250));
    assert_eq!(b.engine.tick().await, 0, "pas de double tir");
    assert_eq!(b.engine.upcoming()[0].next_nominal_utc, Some(after(86_400 + 300)));
}

#[tokio::test]
async fn missed_event_beyond_the_window_is_reported_and_skipped_never_replayed() {
    let b = build(t0(), FakeActionHost::default());
    b.engine.set_events(vec![event(1, "Pub", hourly("15"), "PlayNext")]).unwrap();
    // La boucle a ete bloquee : l'occurrence de 10:15 est ratee de 5 min
    b.clock.set(after(20 * 60));
    assert_eq!(b.engine.tick().await, 1);
    assert!(b.host.calls().is_empty());
    {
        let incidents = b.incidents.lock().unwrap();
        assert_eq!(incidents.len(), 1);
        assert_eq!(incidents[0].kind, "evenement-rate");
        assert_contains(Some(&incidents[0].message), "Pub");
        assert_contains(Some(&incidents[0].message), "10:15:00");
    }
    assert_eq!(b.engine.upcoming()[0].next_nominal_utc, Some(after(75 * 60)));

    b.clock.set(after(75 * 60 + 30)); // 30 s de retard, dans la fenetre : tire normalement
    b.engine.tick().await;
    assert_eq!(b.host.calls(), ["playnext"]);
}

#[tokio::test]
async fn reloading_definitions_keeps_the_last_fired_occurrence_and_disabled_events_have_no_next() {
    let b = build(t0(), FakeActionHost::default());
    let a = event(1, "A", hourly("0"), "PlayNext");
    let off = ScheduledEvent {
        is_enabled: false,
        ..event(2, "B", hourly("0"), "PlayNext")
    };
    b.engine.set_events(vec![a.clone()]).unwrap();
    b.clock.set(after(3600));
    b.engine.tick().await;
    b.engine.set_events(vec![a, off]).unwrap();
    let up = b.engine.upcoming();
    let next = |name: &str| up.iter().find(|u| u.event.name == name).unwrap().next_nominal_utc;
    let why = "11:00 deja tire, pas de second tir apres rechargement";
    assert_eq!(next("A"), Some(after(7200)), "{why}");
    assert_eq!(next("B"), None);
    assert_eq!(b.engine.tick().await, 0);
}

/// Correction du C# : l'evenement illisible faisait perdre tous ceux qui le suivaient.
#[tokio::test]
async fn an_unreadable_schedule_is_reported_and_the_other_events_stay() {
    let b = build(t0(), FakeActionHost::default());
    let events = vec![
        event(1, "A", hourly("0"), "PlayNext"),
        event(2, "Raté", hourly("75"), "PlayNext"),
        event(3, "C", hourly("30"), "PlayNext"),
    ];
    let refused = b.engine.set_events(events).unwrap_err().to_string();
    assert_eq!(refused, "Événement « Raté » : Minute invalide : 75");
    let up = b.engine.upcoming();
    let next: Vec<_> = up.iter().map(|u| (u.event.id, u.next_nominal_utc)).collect();
    assert_eq!(next, [(1, Some(t0())), (3, Some(after(1800))), (2, None)]);
}

/// Correction du C# : au second appel, deux evenements sans identifiant (pas encore enregistres) arretaient la mise en place.
#[tokio::test]
async fn events_without_an_identifier_can_be_replaced() {
    let b = build(t0(), FakeActionHost::default());
    let events = vec![event(0, "A", hourly("0"), "PlayNext"), event(0, "B", hourly("30"), "PlayNext")];
    b.engine.set_events(events.clone()).unwrap();
    b.engine.set_events(events).unwrap();
    assert_eq!(b.engine.upcoming().len(), 2);
}

#[tokio::test]
async fn startup_catches_up_an_occurrence_missed_within_the_window_only() {
    let b = build(after(30), FakeActionHost::default());
    let events = vec![event(1, "Top", hourly("0"), "PlayNext"), event(2, "Vieux", hourly("58"), "Stop")];
    b.engine.set_events(events).unwrap();
    b.engine.tick().await;
    let why = "10:00 a 30 s : rattrape ; 09:58 a 2 min 30 : ignore sans bruit au demarrage";
    assert_eq!(b.host.calls(), ["playnext"], "{why}");
    assert!(b.incidents.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bindings_fire_on_button_item_end_by_kind_or_id_and_mode_change() {
    let b = build(t0(), FakeActionHost::default());
    let binding = |kind, key: &str, actions| TriggerBinding {
        kind,
        key: key.to_owned(),
        actions: list(actions),
        ..Default::default()
    };
    b.engine.set_bindings(vec![
        binding(TriggerKind::Button, "JINGLE", "TriggerCart page=JINGLES index=0"),
        binding(TriggerKind::ItemEnd, "News", "SetMode mode=Auto; PlayNext"),
        binding(TriggerKind::ItemEnd, "id:42", "Log level=Info message=fin42"),
        binding(TriggerKind::ItemStart, "*", "Log level=Info message=start"),
        binding(TriggerKind::ModeChanged, "Live", "StopCarts"),
        TriggerBinding {
            is_enabled: false,
            ..binding(TriggerKind::Button, "OFF", "Stop")
        },
    ]);
    let results = b.engine.trigger(TriggerKind::Button, "jingle").await;
    assert_eq!(results.iter().map(|r| r.executed).collect::<Vec<_>>(), [1]);
    for (kind, key, why) in [
        (TriggerKind::Button, "OFF", "liaison desactivee"),
        (TriggerKind::Button, "inconnu", "cle inconnue"),
        (TriggerKind::Rest, "jingle", "autre type de declencheur"),
    ] {
        assert!(b.engine.trigger(kind, key).await.is_empty(), "{why}");
    }

    let news = PlaylistEntry {
        id: 1,
        media_item_id: Some(42),
        kind: ItemKind::News,
        title: "Journal".to_owned(),
        ..Default::default()
    };
    let entry_event = |kind, at_utc, played| EntryEvent {
        kind,
        entry: news.clone(),
        at_utc,
        played,
        note: None,
    };
    b.engine.on_entry_event(&entry_event(EntryEventKind::Started, t0(), TimeSpan::ZERO));
    b.engine
        .on_entry_event(&entry_event(EntryEventKind::Ended, after(180), secs(180.0)));
    b.engine.on_mode_changed(PlayoutMode::Live);
    let expected = [
        "cart:JINGLES:0",
        "log:Info:start",
        "mode:Auto",
        "playnext",
        "log:Info:fin42",
        "stopcarts:true",
    ];
    let host = b.host.clone();
    let done = move || expected.iter().all(|call| host.calls().iter().any(|c| c == call));
    wait_until(done, 3.0, "toutes les liaisons executees");
    let calls = b.host.calls();
    let index = |call: &str| calls.iter().position(|c| c == call).unwrap();
    assert!(index("mode:Auto") < index("playnext"), "ordre de la liste");
}

#[tokio::test]
async fn named_lists_run_nested_with_loop_protection_and_missing_list_is_an_error() {
    let b = build(t0(), FakeActionHost::default());
    b.engine.set_lists(vec![
        named("PlayNext; RunList name=B", "A"),
        named("SetMode mode=Auto; RunList name=A", "B"),
    ]);
    let all = list("RunList name=A; RunList name=Inconnue; Fade");
    let r = b.engine.run(&all, &context(TriggerKind::Rest)).await;
    assert_eq!(b.host.calls(), ["playnext", "mode:Auto", "fade:"]);
    assert_eq!(r.errors.len(), 2);
    assert!(r.errors.iter().any(|e| e.contains("boucle") && e.contains('A')));
    assert!(r.errors.iter().any(|e| e.contains("Inconnue")));
    assert!(!r.success());
}

#[tokio::test]
async fn host_failure_is_isolated_the_following_actions_still_run() {
    let host = FakeActionHost {
        fail_on: Some("insert:"),
        ..Default::default()
    };
    let b = build(t0(), host);
    let results = Arc::new(Mutex::new(Vec::new()));
    let into = results.clone();
    b.engine
        .executed()
        .subscribe(move |r: &ActionRunResult| into.lock().unwrap().push(r.clone()));
    let all = named(
        "InsertMedia id=1; PlayNext; InsertFromSource category=3 count=2; SetMode mode=Live",
        "Test",
    );
    let r = b.engine.run(&all, &context(TriggerKind::Button)).await;
    assert_eq!(
        b.host.calls(),
        ["insert:1:Next:Normal:", "playnext", "source:3:2:Next", "mode:Live"]
    );
    assert_eq!(r.executed, 3, "l'insertion en panne ne compte pas");
    assert_eq!(r.errors.len(), 2);
    assert_contains(Some(&r.errors[0]), "InsertMedia");
    assert_contains(Some(&r.errors[0]), "panne simulée");
    assert_contains(Some(&r.errors[1]), "1/2");
    let results = results.lock().unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].list_name.as_deref(), Some("Test"));
}

#[tokio::test]
async fn manual_fire_runs_the_event_now_and_unknown_name_returns_null() {
    let b = build(t0(), FakeActionHost::default());
    let schedule = EventSchedule::daily_at(12, 5, 0, 0);
    b.engine
        .set_events(vec![event(1, "Flash", schedule, "InsertMedia id=7 timing=Hard")])
        .unwrap();
    assert!(b.engine.fire_event("flash").await.is_some());
    let why = "heure nominale = maintenant pour un tir manuel";
    assert_eq!(b.host.calls(), ["insert:7:Next:Hard:10:00:00"], "{why}");
    assert!(b.engine.fire_event("rien").await.is_none());
}

/// Un evenement tire a son heure le dit a l'hote, un tir a la main non : c'est ce qui remplace le contexte ambiant du C#.
#[tokio::test]
async fn the_run_context_tells_a_scheduled_fire_from_a_manual_one() {
    let b = build(t0(), FakeActionHost::default());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let into = seen.clone();
    b.engine
        .executed()
        .subscribe(move |r: &ActionRunResult| into.lock().unwrap().push(r.context.on_schedule));
    let schedule = EventSchedule::new(ScheduleKind::Daily);
    b.engine.set_events(vec![event(1, "Top", schedule, "PlayNext")]).unwrap();
    assert_eq!(b.engine.tick().await, 1);
    b.engine.fire_event("Top").await.unwrap();
    assert_eq!(*seen.lock().unwrap(), [true, false]);
}

// Action InsertList : syntaxe texte et XML, execution avec l'heure nominale, liste vide signalee.

#[test]
fn insert_list_parses_from_text_and_xml_and_round_trips() {
    let l = list("InsertList list=PUB15 timing=Hard offset=900; PlayNext");
    let expected = PlayoutAction::InsertList {
        list: "PUB15".to_owned(),
        position: InsertPosition::Next,
        timing: EntryTiming::Hard,
        offset_seconds: 900,
    };
    assert_eq!(l.actions[0], expected);
    let back = ActionList::from_xml(&l.to_xml().unwrap()).unwrap();
    assert_eq!(back.actions[0], l.actions[0]);
    assert!(
        l.to_text()
            .starts_with("InsertList list=PUB15 position=Next timing=Hard offsetSeconds=900")
    );
    let missing = ActionList::parse_text("InsertList timing=Hard", None).unwrap_err();
    assert_contains(Some(&missing.0), "list");
}

#[tokio::test]
async fn engine_passes_the_nominal_time_plus_offset_and_reports_an_empty_list() {
    let b = build(t0(), FakeActionHost::default());
    let hard = list("InsertList list=PUB15 timing=Hard offset=900");
    let ok = b.engine.run(&hard, &context(TriggerKind::Button)).await;
    assert!(ok.success());
    assert_eq!(b.host.calls(), ["list:PUB15:Next:Hard:10:15:00"]);
    let empty = b.engine.run(&list("InsertList list=EMPTY"), &context(TriggerKind::Button)).await;
    assert!(!empty.success());
    assert_eq!(empty.errors.len(), 1);
    assert_contains(Some(&empty.errors[0]), "EMPTY");
}
