//! Porte de `Actions/StationActionsRunner.cs`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use radio_automation::actions::{ActionEngine, ActionEngineOptions, ActionHost};
use radio_automation::{Clock, Subscription};
use radio_contracts::{DateTime, IncidentDto, TimeZone};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::Instrument;

use super::event_service::EventService;
use super::free_hour_event_host::{FreeHourEventHost, FreeHourOnAir};
use crate::error::Result;
use crate::station_playout_service::StationPlayoutService;
use crate::support::lock;

#[derive(Clone)]
pub struct StationActionsOptions {
    /// Les definitions se relisent en base a ce rythme : la ligne de commande et l'API les modifient sans prevenir.
    pub reload_every: Duration,
    pub engine: ActionEngineOptions,
    /// Heure libre a l'antenne : un evenement tire a son heure ne la coupe jamais ([`FreeHourEventHost`]). `None` = les actions telles quelles (pas de chargement
    /// automatique).
    pub free_hour_on_air: Option<FreeHourOnAir>,
}

impl Default for StationActionsOptions {
    fn default() -> Self {
        StationActionsOptions {
            reload_every: Duration::from_secs(60),
            engine: ActionEngineOptions::default(),
            free_hour_on_air: None,
        }
    }
}

/// Assemble le moteur d'actions d'une station cote serveur : definitions chargees depuis la base, puis relues, effets sur la playlist, declencheurs branches sur
/// l'automation (debut et fin d'element, changement de mode), incidents remontes au service d'antenne, dernier tir ecrit en differe.
pub struct StationActionsRunner {
    core: Arc<Core>,
    reload_every: Duration,
    stop: CancellationToken,
    reloader: Mutex<Option<JoinHandle<()>>>,
    subscriptions: Mutex<Option<(Subscription, Subscription)>>,
}

struct Core {
    service: Arc<StationPlayoutService>,
    events: EventService,
    engine: Arc<ActionEngine>,
    last_reload_utc: Mutex<DateTime>,
    last_counts: Mutex<Option<(usize, usize, usize)>>,
}

impl StationActionsRunner {
    /// A creer dans un runtime tokio.
    pub fn new(
        service: Arc<StationPlayoutService>,
        events: EventService,
        host: Arc<dyn ActionHost>,
        zone: TimeZone,
        clock: Arc<dyn Clock>,
        options: StationActionsOptions,
    ) -> Self {
        let host = match options.free_hour_on_air {
            Some(free_hour) => {
                let incidents = Arc::clone(&service);
                let incident = Arc::new(move |i| incidents.raise_incident(i));
                Arc::new(FreeHourEventHost::new(host, free_hour, incident, zone, Arc::clone(&clock)))
            }
            None => host,
        };
        let engine = Arc::new(ActionEngine::new(host, clock, zone, options.engine));
        let incidents = Arc::clone(&service);
        engine.incident().subscribe(move |i| {
            incidents.raise_incident(IncidentDto {
                at_utc: i.at_utc,
                kind: i.kind.clone(),
                message: i.message.clone(),
                entry_id: i.entry_id,
                source: "server".to_owned(),
            });
        });
        let (writer, marks) = (Arc::clone(service.writer()), events.clone());
        engine.event_fired().subscribe(move |(event, nominal)| {
            let (marks, id, nominal) = (marks.clone(), event.id, *nominal);
            writer.enqueue(format!("event-fired:{id}:{}", nominal.ticks()), move |_| {
                let marks = marks.clone();
                Box::pin(async move {
                    marks.mark_fired(id, nominal).await;
                    Ok(())
                })
            });
        });
        let failures = Arc::clone(&service);
        engine.executed().subscribe(move |run| {
            if !run.success() {
                let name = run.list_name.as_ref().or(run.context.source_name.as_ref());
                let name = name.map(String::as_str).unwrap_or_default();
                failures.raise_incident(IncidentDto {
                    at_utc: run.context.fired_utc,
                    kind: "action".to_owned(),
                    message: format!("{name} : {}", run.errors.join(" ; ")),
                    entry_id: None,
                    source: "server".to_owned(),
                });
            }
        });
        StationActionsRunner {
            core: Arc::new(Core {
                service,
                events,
                engine,
                last_reload_utc: Mutex::default(),
                last_counts: Mutex::default(),
            }),
            reload_every: options.reload_every,
            stop: CancellationToken::new(),
            reloader: Mutex::new(None),
            subscriptions: Mutex::new(None),
        }
    }

    pub fn engine(&self) -> &Arc<ActionEngine> {
        &self.core.engine
    }

    pub fn last_reload_utc(&self) -> DateTime {
        *lock(&self.core.last_reload_utc)
    }

    /// Charge les definitions, branche les declencheurs, demarre la boucle et tire le declencheur Startup.
    pub async fn start(&self) -> Result<()> {
        self.reload().await?;
        // Liens faibles : l'automation survit au moteur d'actions.
        let automation = self.core.service.engine();
        let engine = Arc::downgrade(&self.core.engine);
        let entries = automation.entry_event().subscribe(move |e| {
            if let Some(engine) = engine.upgrade() {
                engine.on_entry_event(e);
            }
        });
        let engine = Arc::downgrade(&self.core.engine);
        let modes = automation.mode_changed().subscribe(move |mode| {
            if let Some(engine) = engine.upgrade() {
                engine.on_mode_changed(*mode);
            }
        });
        *lock(&self.subscriptions) = Some((entries, modes));
        self.core.engine.start();
        let (core, stop, every) = (Arc::clone(&self.core), self.stop.clone(), self.reload_every);
        *lock(&self.reloader) = Some(tokio::spawn(
            async move {
                let reloads = async {
                    loop {
                        tokio::time::sleep(every).await;
                        if let Err(error) = core.reload().await {
                            tracing::warn!("Definitions d'actions non rechargees (base ?) : {error}");
                        }
                    }
                };
                stop.run_until_cancelled(reloads).await;
            }
            .in_current_span(),
        ));
        self.core.engine.on_startup().await;
        Ok(())
    }

    pub async fn reload(&self) -> Result<()> {
        self.core.reload().await
    }

    /// Arrete les relectures, les declencheurs et la boucle ; la liste en cours est annulee.
    pub async fn dispose(&self) {
        self.stop.cancel();
        if let Some((entries, modes)) = lock(&self.subscriptions).take() {
            self.core.service.engine().entry_event().unsubscribe(entries);
            self.core.service.engine().mode_changed().unsubscribe(modes);
        }
        let reloader = lock(&self.reloader).take();
        if let Some(reloader) = reloader {
            _ = reloader.await;
        }
        self.core.engine.stop().await;
    }
}

impl Drop for StationActionsRunner {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

impl Core {
    async fn reload(&self) -> Result<()> {
        let definitions = self.events.load_definitions(self.service.station_id()).await?;
        let counts = (definitions.events.len(), definitions.bindings.len(), definitions.lists.len());
        self.engine.set_lists(definitions.lists);
        self.engine.set_bindings(definitions.bindings);
        // En C#, un evenement illisible arretait la relecture, et le demarrage de la station.
        if let Err(error) = self.engine.set_events(definitions.events) {
            tracing::warn!("Actions station {} : {error}", self.service.station_code());
        }
        *lock(&self.last_reload_utc) = DateTime::utc_now();
        // Relu chaque minute : une ligne quand les nombres changent, pas a chaque relecture.
        if lock(&self.last_counts).replace(counts) != Some(counts) {
            tracing::info!(
                "Actions station {} : {} evenement(s), {} liaison(s), {} liste(s)",
                self.service.station_code(),
                counts.0,
                counts.1,
                counts.2
            );
        }
        Ok(())
    }
}
