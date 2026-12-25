//! Planification, listes d'actions, moteur d'actions sur une horloge manuelle (`ActionSections.cs`).

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use radio_audio::TimeSpan;
use radio_automation::actions::*;
use radio_automation::{AutomationIncident, Clock, DateTimeSpans, EntryTiming, ManualClock, PlayoutMode};
use radio_contracts::{ArgumentError, DateTime, DateTimeKind, InsertPosition, ScheduleKind, TriggerKind};

use crate::common::ms;
use crate::draws::{ZONES, around, ticks};
use crate::lines::{Lines, Rng, esc, esc_file, join, or_dash, unesc};

fn schedule(r: &mut Rng) -> EventSchedule {
    use ScheduleKind::*;
    let kind = r.pick(&[Once, Daily, Daily, Weekly]);
    let near = around(r);
    let once_local = (!r.one(6)).then(|| {
        let at = near.plus(ms(i64::from(r.range(-2, 12)) * 3_600_000));
        DateTime::new(at.naive(), DateTimeKind::Unspecified)
    });
    let days_mask = if r.one(4) { 0 } else { r.below(128) };
    let hours_mask = if r.one(3) {
        0
    } else {
        let any = r.below(1 << 24);
        r.pick(&[1 << 2, 1 << 1 | 1 << 3, any])
    };
    let sixty = if r.one(5) { "60" } else { "2" };
    let minutes = r.pick(&["0", "", "15,45", " 30 ; 5", "59 0 59", sixty, "+7"]).to_owned();
    let second = r.pick(&[0, 0, 30, 75, -3]);
    let day = |r: &mut Rng| {
        r.one(3)
            .then(|| near.naive().date() + chrono::Duration::days(r.range(-3, 9).into()))
    };
    let from_date = day(r);
    let to_date = day(r);
    EventSchedule {
        kind,
        once_local,
        days_mask,
        hours_mask,
        minutes,
        second,
        from_date,
        to_date,
        lead_seconds: r.pick(&[0, 60, -5]),
    }
}

fn or_error(result: Result<String, ArgumentError>) -> String {
    result.unwrap_or_else(|e| format!("ERREUR {e}"))
}

#[test]
fn schedules() {
    let mut o = Lines::open("schedule");
    let r = &mut Rng::new(31);
    for _ in 0..600 {
        let s = schedule(r);
        let after = around(r);
        let zone = r.pick(&ZONES);
        let occurrences = || {
            let (mut next, mut at) = (Vec::new(), Some(after));
            for _ in 0..4 {
                let Some(from) = at else { break };
                at = s.next_nominal_utc(from, zone)?;
                next.push(ticks(at));
            }
            Ok(format!("{} {}", next.join(" "), ticks(at.map(|n| s.fire_time_utc(n)))))
        };
        o.add(format!("{} | {}", or_error(occurrences()), or_error(s.describe())));
    }
    o.finish();
}

#[test]
fn masks() {
    let mut o = Lines::open("masks");
    for text in o.inputs("heures ", " -> ") {
        let mask = EventSchedule::parse_hours_mask(Some(&text)).map(|m| m.to_string());
        o.add(format!("heures {text} -> {}", or_error(mask)));
    }
    for text in o.inputs("jours ", " -> ") {
        let mask = EventSchedule::parse_days_mask(Some(&text)).map(|m| m.to_string());
        o.add(format!("jours {text} -> {}", or_error(mask)));
    }
    o.finish();
}

fn both_ways(text: &str) -> Result<String, ArgumentError> {
    let list = ActionList::parse_text(text, Some("n&<\"é\n"))?;
    let xml = list.to_xml()?;
    let same = ActionList::from_xml(&xml)?.to_xml()? == xml;
    Ok(format!("{}\t{xml}\t{}\t{list}", list.to_text(), if same { "=" } else { "autre" }))
}

#[test]
fn texts() {
    let mut o = Lines::open("actions");
    for text in o.inputs("texte\t", "\t") {
        o.add(format!("texte\t{text}\t{}", esc_file(&or_error(both_ways(&unesc(&text))))));
    }
    for xml in o.inputs("xml\t", "\t") {
        let line = |result| format!("xml\t{xml}\t{}", esc_file(&or_error(result)));
        let read = ActionList::from_xml(&unesc(&xml));
        // texte de la bibliotheque XML : seul le refus compte
        let actual = if o.peek() == Some(&format!("xml\t{xml}\tERREUR XML")) && read.is_err() {
            line(Err(ArgumentError("XML".to_owned())))
        } else {
            line(read.and_then(|l| Ok(format!("{}\t{}\t{}", l.to_xml()?, l.to_text(), or_dash(l.name.as_deref())))))
        };
        o.add(actual);
    }
    o.finish();
}

type Log = Arc<Mutex<Vec<String>>>;

struct Host(Log);

impl Host {
    fn say(&self, what: String) -> Result<(), ActionFailure> {
        let broken = what.contains("panne");
        self.0.lock().unwrap().push(format!("    {}", esc(&what)));
        if broken { Err("panne simulée".into()) } else { Ok(()) }
    }
}

/// Un booleen comme .NET l'ecrit.
fn yes(value: bool) -> &'static str {
    if value { "True" } else { "False" }
}

#[async_trait]
impl ActionHost for Host {
    async fn insert_media(
        &self,
        _run: &ActionContext,
        id: Option<i64>,
        path: Option<&str>,
        position: InsertPosition,
        timing: EntryTiming,
        at: Option<DateTime>,
    ) -> Result<(), ActionFailure> {
        self.say(format!("media {} {} {position} {timing} {}", or_dash(id), or_dash(path), ticks(at)))
    }

    async fn insert_from_source(
        &self,
        _run: &ActionContext,
        category: Option<i32>,
        folder: Option<i32>,
        count: i32,
        position: InsertPosition,
        timing: EntryTiming,
        at: Option<DateTime>,
    ) -> Result<i32, ActionFailure> {
        let (category, folder) = (or_dash(category), or_dash(folder));
        self.say(format!("source {category} {folder} {count} {position} {timing} {}", ticks(at)))?;
        Ok(count / 2)
    }

    async fn insert_list(
        &self,
        run: &ActionContext,
        list: &str,
        position: InsertPosition,
        timing: EntryTiming,
        at: Option<DateTime>,
    ) -> Result<i32, ActionFailure> {
        let nominal = run.nominal_utc.ticks();
        self.say(format!("liste {list} {position} {timing} {} {nominal}", ticks(at)))?;
        Ok(if list.len() > 2 { 0 } else { 3 })
    }

    async fn play_next(&self, _run: &ActionContext) -> Result<(), ActionFailure> {
        self.say("next".to_owned())
    }

    async fn fade(&self, _run: &ActionContext, fade: Option<TimeSpan>) -> Result<(), ActionFailure> {
        self.say(format!("fade {}", or_dash(fade.map(|f| f.ticks()))))
    }

    async fn stop(&self, _run: &ActionContext, fade: bool) -> Result<(), ActionFailure> {
        self.say(format!("stop {}", yes(fade)))
    }

    async fn skip_next(&self, _run: &ActionContext) -> Result<(), ActionFailure> {
        self.say("skip".to_owned())
    }

    async fn resume(&self, _run: &ActionContext) -> Result<(), ActionFailure> {
        self.say("resume".to_owned())
    }

    async fn set_mode(&self, _run: &ActionContext, mode: PlayoutMode) -> Result<(), ActionFailure> {
        self.say(format!("mode {mode}"))
    }

    async fn trigger_cart(&self, _run: &ActionContext, page: Option<&str>, index: i32) -> Result<(), ActionFailure> {
        self.say(format!("cart {} {index}", or_dash(page)))
    }

    async fn stop_carts(&self, _run: &ActionContext, fade: bool) -> Result<(), ActionFailure> {
        self.say(format!("carts {}", yes(fade)))
    }

    async fn log(&self, _run: &ActionContext, level: &str, message: &str) -> Result<(), ActionFailure> {
        self.say(format!("log {level} {message}"))
    }
}

const LISTS: [&str; 13] = [
    "PlayNext",
    "InsertMedia id=7 timing=Hard; PlayNext",
    "InsertMedia id=7 offset=30 timing=Soft; Log message=panne; Fade seconds=1.5",
    "InsertFromSource category=3 count=4",
    "InsertList list=H1 timing=Hard",
    "InsertList list=H45",
    "InsertHook count=4 position=Top",
    "RunList name=a",
    "RunList name=B; Stop",
    "RunList name=inconnue; Resume",
    "TriggerCart index=2; StopCarts fade=false; SetMode mode=Live",
    "Log",
    "RunList name=a; RunList name=A",
];

fn list(r: &mut Rng, name: Option<&str>) -> ActionList {
    ActionList::parse_text(r.pick(&LISTS), name).unwrap()
}

fn observe(engine: &ActionEngine, log: &Log) {
    let into = log.clone();
    engine.incident().subscribe(move |i: &AutomationIncident| {
        let line = format!("    incident {} {} {}", i.kind, i.message, i.at_utc.ticks());
        into.lock().unwrap().push(line);
    });
    let into = log.clone();
    engine.event_fired().subscribe(move |(event, at): &(ScheduledEvent, DateTime)| {
        into.lock().unwrap().push(format!("    tir {} {}", event.name, at.ticks()));
    });
    let into = log.clone();
    engine.executed().subscribe(move |x: &ActionRunResult| {
        let c = &x.context;
        into.lock().unwrap().push(format!(
            "    fait {} {} {} {} {} {} {} {}",
            or_dash(x.list_name.as_deref()),
            c.trigger,
            c.key,
            c.fired_utc.ticks(),
            c.nominal_utc.ticks(),
            or_dash(c.source_name.as_deref()),
            x.executed,
            x.errors.join(" / ")
        ));
    });
}

/// Le moteur d'actions sur une horloge manuelle : evenements dus, rates, recharges ; liaisons ; listes imbriquees.
#[tokio::test]
async fn scheduler() {
    let mut o = Lines::open("scheduler");
    let r = &mut Rng::new(33);
    let log = Log::default();
    let say = |line: String| log.lock().unwrap().push(line);
    for _ in 0..80 {
        let clock = Arc::new(ManualClock::new(around(r)));
        let zone = r.pick(&ZONES);
        let engine = ActionEngine::new(Arc::new(Host(log.clone())), clock.clone(), zone, ActionEngineOptions::default());
        say(format!("moteur {}", clock.utc_now().ticks()));
        observe(&engine, &log);
        engine.set_lists([Some("A"), Some("b"), Some("a"), None].map(|name| list(r, name)).into());
        let binding = |r: &mut Rng, id: i64| TriggerBinding {
            id,
            kind: r.pick(&[TriggerKind::Button, TriggerKind::Gpio]),
            key: r.pick(&["*", "F1", "f2"]).to_owned(),
            name: (!r.one(2)).then(|| "liaison".to_owned()),
            is_enabled: !r.one(5),
            actions: {
                let name = (!r.one(2)).then(|| format!("l{id}"));
                list(r, name.as_deref())
            },
        };
        engine.set_bindings((0..4).map(|id| binding(r, id)).collect());
        let event = |r: &mut Rng, k: i64| {
            let mut schedule = schedule(r);
            if schedule.minutes == "60" {
                schedule.minutes = "3".to_owned();
            }
            ScheduledEvent {
                id: k + 1,
                name: format!("e{k}"),
                is_enabled: !r.one(6),
                schedule,
                actions: list(r, Some(&format!("e{k}"))),
            }
        };
        let events: Vec<_> = (0..4).map(|k| event(r, k)).collect();
        engine.set_events(events.clone()).unwrap();
        for _ in 0..12 {
            clock.set(clock.utc_now().plus(ms(1000 * r.pick(&[1, 30, 59, 61, 600, 1800, 3600, 7300]))));
            match r.below(8) {
                0 => engine.set_events(events.clone()).unwrap(),
                1 => {
                    let done = engine.trigger(TriggerKind::Button, r.pick(&["F1", "F2", "x"])).await;
                    say(format!("  liaison {}", done.len()));
                }
                2 => {
                    let done = engine.fire_event(r.pick(&["E1", "e9"])).await;
                    say(format!("  main {}", or_dash(done.map(|d| d.executed))));
                }
                _ => {}
            }
            let fired = engine.tick().await;
            let upcoming = engine.upcoming();
            let upcoming = upcoming
                .iter()
                .map(|u| format!("{}:{}:{}", u.event.id, ticks(u.next_nominal_utc), ticks(u.fire_utc)));
            say(format!("  {} {fired} {}", clock.utc_now().ticks(), join(upcoming, " ")));
        }
    }
    for line in log.lock().unwrap().drain(..) {
        o.add(line);
    }
    o.finish();
}
