//! Evenements a heure fixe pendant une heure libre (complement ADR-0011 du 2026-11-17) : `FreeHourOnAirTests.Events_at_a_fixed_time_*`, avec les vrais moteurs
//! d'actions et d'antenne en temps simule. Trois evenements : un fondu a H:30 (au milieu de l'emission), l'ecran PUB50 « à heure fixe » a H:50, un jingle a heure fixe
//! a Y:01 (pendant le debordement).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use chrono::TimeDelta;
use radio_audio::TimeSpan;
use radio_automation::actions::{
    ActionContext, ActionEngine, ActionEngineOptions, ActionFailure, ActionHost, ActionList, EventSchedule, ScheduledEvent,
};
use radio_automation::{AutomationEngine, EntryEventKind, EntryTiming, PlaylistEntry, PlayoutMode};
use radio_contracts::{DateTime, IncidentDto, InsertPosition};
use radio_server_core::actions::{FreeHourEventHost, FreeHourOnAir};
use radio_server_core::grid_time::floor_hour;
use radio_server_core::scheduling::log_loader::LoaderPlaylist as _;
use radio_server_core::scheduling::scheduling_mapping;
use radio_server_data::{LogEntryRow, LogHourRow, LogList, RadioDb, params};

use crate::air::AirSimulation;
use crate::data::paris;
use crate::free_hour_setup::{Day, Setup, assert_near, end_of, h, min, planned_at, sec, synthetic, y};
use crate::support::MemoryStore;

type Done = Result<(), ActionFailure>;

const SCREEN: &str = "Écran pub H50";
const JINGLE: &str = "Jingle d'événement";

/// Hote d'actions du rejeu : il insere en tete de ce qui reste, comme `ServerActionHost` (ecran pour l'heure de l'evenement, timing), et commande le moteur.
struct SimHost {
    db: RadioDb,
    store: Arc<MemoryStore>,
    engine: Arc<AutomationEngine>,
}

impl SimHost {
    fn insert(&self, entries: Vec<PlaylistEntry>) {
        let playlist = self.store.playlist();
        let top = playlist.with(|list| list.iter().position(|e| e.is_pending()).unwrap_or(list.len()));
        for (i, entry) in entries.into_iter().enumerate() {
            playlist.insert(top + i, entry);
        }
    }
}

#[async_trait]
impl ActionHost for SimHost {
    async fn insert_media(
        &self,
        _: &ActionContext,
        _: Option<i64>,
        _: Option<&str>,
        _: InsertPosition,
        timing: EntryTiming,
        fixed_time_utc: Option<DateTime>,
    ) -> Done {
        self.insert(vec![PlaylistEntry {
            timing,
            fixed_time_utc,
            note: Some("action".into()),
            ..synthetic(JINGLE, "jev", 8000)
        }]);
        Ok(())
    }

    async fn insert_from_source(
        &self,
        _: &ActionContext,
        _: Option<i32>,
        _: Option<i32>,
        _: i32,
        _: InsertPosition,
        _: EntryTiming,
        _: Option<DateTime>,
    ) -> Result<i32, ActionFailure> {
        Ok(0)
    }

    async fn insert_list(
        &self,
        run: &ActionContext,
        list: &str,
        _: InsertPosition,
        timing: EntryTiming,
        fixed_time_utc: Option<DateTime>,
    ) -> Result<i32, ActionFailure> {
        let mut db = self.db.context();
        let list = db.query::<LogList>().filter("`Code` = ?", params![list]).first().await?.unwrap();
        let filter = "`LogListId` = ? AND `HourStartUtc` = ?";
        let hour = db
            .query::<LogHourRow>()
            .filter(filter, params![list.id, floor_hour(run.nominal_utc)]);
        let hour = hour.first().await?.unwrap();
        let rows = db.query::<LogEntryRow>().filter("`LogHourId` = ?", params![hour.id]);
        let rows = rows.order_by("`Position`").to_list().await?;
        let line = |(i, row): (usize, &LogEntryRow)| PlaylistEntry {
            note: Some(list.code.clone()),
            screen: Some(list.name.clone()),
            timing: if i == 0 { timing } else { EntryTiming::Normal },
            fixed_time_utc: fixed_time_utc.filter(|_| i == 0),
            ..scheduling_mapping::to_playlist_entry(row)
        };
        self.insert(rows.iter().enumerate().map(line).collect());
        Ok(rows.len() as i32)
    }

    async fn play_next(&self, _: &ActionContext) -> Done {
        self.engine.play_next();
        Ok(())
    }

    async fn fade(&self, _: &ActionContext, fade: Option<TimeSpan>) -> Done {
        self.engine.fade_current(fade);
        Ok(())
    }

    async fn stop(&self, _: &ActionContext, _: bool) -> Done {
        self.engine.fade_current(Some(TimeSpan::from_secs(1)));
        Ok(())
    }

    async fn skip_next(&self, _: &ActionContext) -> Done {
        self.engine.skip_next();
        Ok(())
    }

    async fn resume(&self, _: &ActionContext) -> Done {
        self.engine.resume_at_current_time(None, false);
        Ok(())
    }

    async fn set_mode(&self, _: &ActionContext, mode: PlayoutMode) -> Done {
        self.engine.set_mode(mode);
        Ok(())
    }

    async fn trigger_cart(&self, _: &ActionContext, _: Option<&str>, _: i32) -> Done {
        Ok(())
    }

    async fn stop_carts(&self, _: &ActionContext, _: bool) -> Done {
        Ok(())
    }

    async fn log(&self, _: &ActionContext, _: &str, _: &str) -> Done {
        Ok(())
    }
}

struct World {
    s: Setup,
    sim: AirSimulation,
    incidents: Arc<Mutex<Vec<IncidentDto>>>,
}

impl World {
    /// L'heure H vient d'etre chargee et part, les trois evenements sont poses, l'hote est derriere la garde des evenements.
    async fn new(free: bool) -> Self {
        let mut s = Setup::new(Day {
            before: 1,
            after: 3,
            hard_at_ms: Some(38_000),
            free,
            ..Default::default()
        })
        .await;
        s.add_screen().await;
        s.load(h(), min(5)).await;
        let sim = s.air(h());
        let host = SimHost {
            db: s.st.db().clone(),
            store: s.store.clone(),
            engine: sim.engine.clone(),
        };
        let (loader, store, station) = (s.loader.clone(), s.store.clone(), s.st.station_id);
        let on_air: FreeHourOnAir = Arc::new(move || {
            let (loader, store) = (loader.clone(), store.clone());
            Box::pin(async move { Ok(loader.free_hour_on_air(station, &*store).await?) })
        });
        let incidents = Arc::new(Mutex::new(Vec::new()));
        let into = incidents.clone();
        let sink = Arc::new(move |i| into.lock().unwrap().push(i));
        let host = Arc::new(FreeHourEventHost::new(Arc::new(host), on_air, sink, paris(), sim.clock.clone()));
        let options = ActionEngineOptions {
            poll: Duration::from_secs(3600),
            ..Default::default()
        };
        let actions = Arc::new(ActionEngine::new(host, sim.clock.clone(), paris(), options));
        let event = |id, name: &str, at: DateTime, lead_seconds, text| ScheduledEvent {
            id,
            name: name.into(),
            schedule: EventSchedule::once(at.in_zone(paris()), lead_seconds),
            actions: ActionList::parse_text(text, None).unwrap(),
            ..Default::default()
        };
        let events = vec![
            event(1, "Coupure de :30", h() + min(30), 0, "Fade seconds=1"),
            event(
                2,
                "Écran PUB50",
                h() + min(50),
                60,
                "InsertList list=PUB50 position=Top timing=Hard",
            ),
            event(
                3,
                "Jingle de :01",
                y() + min(1),
                60,
                "InsertMedia file=sim:8000/jev position=Top timing=Hard",
            ),
        ];
        actions.set_events(events).unwrap();
        s.actions = Some(actions);
        sim.engine.play_next();
        World { s, sim, incidents }
    }

    fn messages(&self) -> Vec<String> {
        self.incidents.lock().unwrap().iter().map(|i| i.message.clone()).collect()
    }

    /// Departs des spots de l'ecran.
    fn spots(&self) -> Vec<DateTime> {
        let events = self.sim.events();
        let started = events
            .iter()
            .filter(|e| e.kind == EntryEventKind::Started && e.entry.screen.as_deref() == Some(SCREEN));
        started.map(|e| e.at_utc).collect()
    }
}

#[tokio::test]
async fn events_at_a_fixed_time_never_cut_a_free_hour_they_are_shifted_or_skipped_with_a_trace() {
    let mut w = World::new(true).await;
    w.s.run(&mut w.sim, y() + min(10)).await;

    let end = end_of(&w.sim, w.s.show().id);
    assert_eq!(end.kind, EntryEventKind::Ended, "jamais coupee");
    assert_near(
        end.at_utc,
        y() + sec(200),
        1000,
        "l'emission passe en entier, le fondu de :30 saute",
    );
    let spots = w.spots();
    assert_eq!(spots.len(), 4, "l'ecran de :50 passe en entier");
    assert_near(
        spots[0],
        end.at_utc,
        10_000,
        "decale apres l'emission (et le jingle de :01, insere devant lui)",
    );
    let events = w.sim.events();
    let started = |title: &str| events.iter().any(|e| e.kind == EntryEventKind::Started && e.entry.title == title);
    assert!(started(JINGLE), "le jingle de :01 passe, sans heure fixe");
    let cut = events
        .iter()
        .find(|e| e.kind == EntryEventKind::Cut && e.at_utc > h() + sec(1) && e.at_utc < spots[0]);
    assert!(cut.is_none(), "rien n'est coupe depuis le top de l'heure libre : {cut:?}");
    assert_eq!(w.sim.silent_blocks, []);

    let messages = w.messages();
    for start in [
        "Événement « Coupure de :30 » de 12:30 pendant l'heure libre de 12 h : « Fade » n'est pas exécuté : il couperait l'heure libre, qui passe en entier.",
        "Événement « Écran PUB50 » de 12:50 pendant l'heure libre de 12 h : l'écran « PUB50 » passe sans heure fixe",
        "Événement « Jingle de :01 » de 13:01 pendant l'heure libre de 12 h : l'élément inséré passe sans heure fixe",
    ] {
        assert!(messages.iter().any(|m| m.starts_with(start)), "{start}\n{messages:#?}");
    }
    // L'heure suivante reprend apres l'ecran et le jingle : la garde les compte dans la fin de l'heure libre.
    let resume_at = end.at_utc + TimeDelta::seconds(4 * 30 + 8);
    let rows = w.s.rows(y()).await;
    let started = w.s.start_of_row(&w.sim, planned_at(&rows, resume_at).id).await;
    assert_near(started.unwrap(), resume_at, 1000, "la ligne prevue a la fin de l'ecran");
}

#[tokio::test]
async fn events_at_a_fixed_time_still_cut_an_ordinary_hour_as_before() {
    let mut w = World::new(false).await;
    w.s.run(&mut w.sim, h() + min(52)).await;
    let end = end_of(&w.sim, w.s.show().id);
    assert_near(end.at_utc, h() + min(30), 3000, "le fondu de :30 coupe l'heure ordinaire");
    assert_near(w.spots()[0], h() + min(50), 100, "l'ecran a heure fixe part a son heure");
    let messages = w.messages();
    assert!(!messages.iter().any(|m| m.contains("pendant l'heure libre")), "{messages:#?}");
}
