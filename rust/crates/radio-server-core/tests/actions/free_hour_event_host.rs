//! Porte de `FreeHourEventHostTests.cs` (complement ADR-0011 du 2026-11-17), sur le vrai moteur d'actions : seul un evenement tire a son heure est adapte, et seulement
//! quand une heure libre est a l'antenne ; une liaison, « tirer maintenant » ou une erreur de lecture laissent l'action passer comme avant.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use radio_audio::TimeSpan;
use radio_automation::actions::{
    ActionContext, ActionEngine, ActionEngineOptions, ActionFailure, ActionHost, EventSchedule, ScheduledEvent, TriggerBinding,
};
use radio_automation::{Clock, DateTimeSpans, EntryTiming, ManualClock, PlayoutMode};
use radio_contracts::{DateTime, IncidentDto, InsertPosition, TimeZone, TriggerKind};
use radio_server_core::actions::{FreeHourEventHost, FreeHourOnAir};

use crate::actions;

type Done = Result<(), ActionFailure>;

#[derive(Default)]
struct Recorder(Mutex<Vec<String>>);

impl Recorder {
    fn add(&self, call: impl Into<String>) -> Done {
        self.0.lock().unwrap().push(call.into());
        Ok(())
    }

    /// Les appels depuis la derniere lecture.
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut self.0.lock().unwrap())
    }
}

fn hour(at: Option<DateTime>) -> String {
    at.map(|t| t.naive().format("%H:%M").to_string()).unwrap_or_default()
}

#[async_trait]
impl ActionHost for Recorder {
    async fn insert_media(
        &self,
        _: &ActionContext,
        _: Option<i64>,
        _: Option<&str>,
        position: InsertPosition,
        timing: EntryTiming,
        at: Option<DateTime>,
    ) -> Done {
        self.add(format!("InsertMedia {position} {timing} {}", hour(at)))
    }

    async fn insert_from_source(
        &self,
        _: &ActionContext,
        _: Option<i32>,
        _: Option<i32>,
        count: i32,
        position: InsertPosition,
        timing: EntryTiming,
        at: Option<DateTime>,
    ) -> Result<i32, ActionFailure> {
        self.add(format!("InsertFromSource {position} {timing} {}", hour(at)))?;
        Ok(count)
    }

    async fn insert_list(
        &self,
        _: &ActionContext,
        list: &str,
        position: InsertPosition,
        timing: EntryTiming,
        at: Option<DateTime>,
    ) -> Result<i32, ActionFailure> {
        self.add(format!("InsertList {list} {position} {timing} {}", hour(at)))?;
        Ok(2)
    }

    async fn play_next(&self, _: &ActionContext) -> Done {
        self.add("PlayNext")
    }

    async fn fade(&self, _: &ActionContext, _: Option<TimeSpan>) -> Done {
        self.add("Fade")
    }

    async fn stop(&self, _: &ActionContext, _: bool) -> Done {
        self.add("Stop")
    }

    async fn skip_next(&self, _: &ActionContext) -> Done {
        self.add("SkipNext")
    }

    async fn resume(&self, _: &ActionContext) -> Done {
        self.add("Resume")
    }

    async fn set_mode(&self, _: &ActionContext, mode: PlayoutMode) -> Done {
        self.add(format!("SetMode {mode}"))
    }

    async fn trigger_cart(&self, _: &ActionContext, _: Option<&str>, _: i32) -> Done {
        self.add("TriggerCart")
    }

    async fn stop_carts(&self, _: &ActionContext, _: bool) -> Done {
        self.add("StopCarts")
    }

    async fn log(&self, _: &ActionContext, _: &str, _: &str) -> Done {
        self.add("Log")
    }
}

const EVERYTHING: &str = "InsertList list=PUB15 position=Top timing=Hard; InsertList list=PUB45 position=Next timing=Soft; \
    InsertMedia file=sim:1000/j position=Top timing=Hard; InsertFromSource category=1 count=1 position=Next timing=Normal; \
    PlayNext; Fade; Stop; SkipNext; Resume; SetMode mode=Live; Log level=Info message=x";

fn t0() -> DateTime {
    DateTime::utc(2026, 11, 17, 20, 0, 0)
}

struct Fixture {
    engine: ActionEngine,
    inner: Arc<Recorder>,
    incidents: Arc<Mutex<Vec<IncidentDto>>>,
    asked: Arc<AtomicUsize>,
}

impl Fixture {
    /// L'evenement de :15 part a 20:14:30, l'heure ou le moteur est mis.
    fn new(text: &str, free_hour: FreeHourOnAir, timeout: Duration) -> Self {
        let inner = Arc::new(Recorder::default());
        let incidents = Arc::<Mutex<Vec<IncidentDto>>>::default();
        let asked = Arc::<AtomicUsize>::default();
        let clock = Arc::new(ManualClock::new(t0().plus(TimeSpan::from_secs(14 * 60))));
        let shared: Arc<dyn Clock> = clock.clone();
        let (sink, count) = (Arc::clone(&incidents), Arc::clone(&asked));
        let question: FreeHourOnAir = Arc::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
            free_hour()
        });
        let host = FreeHourEventHost::new(
            inner.clone(),
            question,
            Arc::new(move |i| sink.lock().unwrap().push(i)),
            TimeZone::UTC,
            shared.clone(),
        );
        let options = ActionEngineOptions {
            poll: Duration::from_secs(3600),
            ..Default::default()
        };
        let engine = ActionEngine::new(Arc::new(host.with_lookup_timeout(timeout)), shared, TimeZone::UTC, options);
        let event = ScheduledEvent {
            id: 1,
            name: "Écran de :15".into(),
            schedule: EventSchedule::hourly("15", 0, 30),
            actions: actions(text),
            ..Default::default()
        };
        engine.set_events(vec![event]).unwrap();
        engine.set_bindings(vec![TriggerBinding {
            id: 1,
            kind: TriggerKind::Button,
            key: "b".into(),
            name: Some("Bouton".into()),
            actions: actions(text),
            ..Default::default()
        }]);
        clock.set(t0().plus(TimeSpan::from_secs(14 * 60 + 30)));
        Fixture {
            engine,
            inner,
            incidents,
            asked,
        }
    }

    fn incidents(&self) -> Vec<String> {
        self.incidents.lock().unwrap().iter().map(|i| i.message.clone()).collect()
    }

    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }
}

fn answers(free: Option<DateTime>) -> FreeHourOnAir {
    Arc::new(move || Box::pin(async move { Ok(free) }))
}

fn unchanged(at: &str) -> Vec<String> {
    let inserts = ["InsertList PUB15 Top Hard", "InsertList PUB45 Next Soft", "InsertMedia Top Hard"];
    let inserts = inserts.into_iter().map(|c| format!("{c} {at}"));
    let rest = "InsertFromSource Next Normal |PlayNext|Fade|Stop|SkipNext|Resume|SetMode Live|Log";
    inserts.chain(rest.split('|').map(str::to_owned)).collect()
}

const DEFAULT: Duration = FreeHourEventHost::DEFAULT_LOOKUP_TIMEOUT;

#[tokio::test]
async fn a_timed_event_during_a_free_hour_is_shifted_or_skipped_and_says_so() {
    let fixture = Fixture::new(EVERYTHING, answers(Some(t0())), DEFAULT);
    assert_eq!(fixture.engine.tick().await, 1);
    let expected = [
        "InsertList PUB15 Top Normal ",
        "InsertList PUB45 Next Soft 20:15",
        "InsertMedia Top Normal ",
        "InsertFromSource Next Normal ",
        "SetMode Live",
        "Log",
    ];
    assert_eq!(fixture.inner.take(), expected);
    assert_eq!(
        fixture.asked(),
        7,
        "deux insertions a heure fixe et cinq coupures : rien d'autre ne pose la question"
    );
    let shifted = |what: &str| {
        format!("{what} passe sans heure fixe, à sa place dans la playlist (après la ligne à l'antenne) : il ne coupe pas l'heure libre.")
    };
    let mut expected = vec![shifted("l'écran « PUB15 »"), shifted("l'élément inséré")];
    for kind in ["PlayNext", "Fade", "Stop", "SkipNext", "Resume"] {
        expected.push(format!(
            "« {kind} » n'est pas exécuté : il couperait l'heure libre, qui passe en entier."
        ));
    }
    let expected: Vec<String> = expected
        .iter()
        .map(|what| format!("Événement « Écran de :15 » de 20:15 pendant l'heure libre de 20 h : {what}"))
        .collect();
    assert_eq!(fixture.incidents(), expected);
    assert!(fixture.incidents.lock().unwrap().iter().all(|i| i.kind == "programmation"));
}

#[tokio::test]
async fn a_binding_or_a_manual_fire_after_a_timed_event_runs_as_before_even_during_a_free_hour() {
    let fixture = Fixture::new(EVERYTHING, answers(Some(t0())), DEFAULT);
    fixture.engine.tick().await;
    fixture.inner.take();
    fixture.incidents.lock().unwrap().clear();
    let before = fixture.asked();

    fixture.engine.trigger(TriggerKind::Button, "b").await;
    assert_eq!(fixture.inner.take(), unchanged("20:14"), "un bouton est un geste voulu");
    fixture.engine.fire_event("Écran de :15").await;
    assert_eq!(fixture.inner.take(), unchanged("20:14"), "« tirer maintenant » aussi");
    assert_eq!(
        fixture.asked(),
        before,
        "la question ne se pose pas hors d'un evenement tire a son heure"
    );
    assert!(fixture.incidents().is_empty());
}

#[tokio::test]
async fn without_a_free_hour_on_air_or_when_the_question_fails_a_timed_event_runs_exactly_as_before() {
    let failure: FreeHourOnAir = Arc::new(|| Box::pin(async { Err("base injoignable".into()) }));
    for question in [answers(None), failure] {
        let fixture = Fixture::new(EVERYTHING, question, DEFAULT);
        assert_eq!(fixture.engine.tick().await, 1);
        assert_eq!(fixture.inner.take(), unchanged("20:15"));
        assert!(fixture.incidents().is_empty());
    }
}

#[tokio::test]
async fn a_screen_placed_at_the_end_at_a_fixed_time_during_a_free_hour_goes_after_the_line_on_air_not_behind_the_next_hour() {
    // En position « fin », sans heure fixe, l'ecran se rangeait derriere l'heure suivante deja chargee et ses spots passaient tard, ou pas.
    let screens = "InsertList list=PUB15 position=End timing=Hard; InsertList list=PUB45 position=End timing=Normal";
    let fixture = Fixture::new(screens, answers(Some(t0())), DEFAULT);
    assert_eq!(fixture.engine.tick().await, 1);
    assert_eq!(
        fixture.inner.take(),
        ["InsertList PUB15 Top Normal ", "InsertList PUB45 End Normal "]
    );
    let incidents = fixture.incidents();
    assert!(
        incidents.len() == 1 && incidents[0].contains("l'écran « PUB15 » passe sans heure fixe"),
        "{incidents:?}"
    );

    let as_before = Fixture::new("InsertList list=PUB15 position=End timing=Hard", answers(None), DEFAULT);
    assert_eq!(as_before.engine.tick().await, 1);
    assert_eq!(as_before.inner.take(), ["InsertList PUB15 End Hard 20:15"]);
    assert!(as_before.incidents().is_empty());
}

#[tokio::test]
async fn a_question_that_does_not_answer_within_the_delay_lets_the_action_run_as_before_without_blocking_the_actions() {
    let never: FreeHourOnAir = Arc::new(|| Box::pin(std::future::pending()));
    let list = "PlayNext; InsertList list=PUB15 position=End timing=Hard";
    let fixture = Fixture::new(list, never, Duration::from_millis(150));
    let start = Instant::now();
    let fired = tokio::time::timeout(Duration::from_secs(10), fixture.engine.tick()).await;
    assert_eq!(fired.expect("question bornee"), 1);
    assert_eq!(fixture.inner.take(), ["PlayNext", "InsertList PUB15 End Hard 20:15"]);
    assert!(fixture.incidents().is_empty());
    assert!(
        start.elapsed() >= Duration::from_millis(300),
        "deux questions, chacune bornee a 150 ms"
    );
    assert!(DEFAULT <= Duration::from_secs(2));
}
