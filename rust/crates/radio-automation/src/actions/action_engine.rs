//! Porte de `ActionEngine.cs`.

use std::error::Error;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use radio_audio::TimeSpan;
use radio_contracts::text::eq_ignore_case;
use radio_contracts::{ArgumentError, DateTime, InsertPosition, TimeZone, TriggerKind};
use tokio::runtime::Handle;
use tokio::task::JoinHandle;
use tracing::Instrument;

use crate::actions::action_model::{ActionList, PlayoutAction};
use crate::actions::event_schedule::{ScheduledEvent, TriggerBinding};
use crate::automation_engine::{AutomationIncident, EntryEvent, EntryEventKind};
use crate::clock::{Clock, DateTimeSpans};
use crate::event::Event;
use crate::playlist_model::{EntryTiming, PlaylistEntry, PlayoutMode};
use crate::sync::lock;

/// Panne inattendue d'une action : son texte va dans les erreurs de la liste.
pub type ActionFailure = Box<dyn Error + Send + Sync>;

/// Ce que les actions peuvent faire (`IActionHost` en C#). Implemente par le serveur (antenne headless) et par le client (studio local).
///
/// Aucune methode ne doit echouer pour un motif metier (element introuvable, cartwall absent) : elle journalise et retourne. Une panne inattendue est isolee par le moteur : les
/// actions suivantes s'executent, l'antenne n'est jamais touchee. Laisser tomber le futur l'annule (`CancellationToken` en C#).
///
/// `run` dit ce qui a declenche la liste ; [`ActionContext::on_schedule`] reconnait un evenement tire a son heure.
#[async_trait]
pub trait ActionHost: Send + Sync {
    #[allow(clippy::too_many_arguments)]
    async fn insert_media(
        &self,
        run: &ActionContext,
        media_item_id: Option<i64>,
        file_path: Option<&str>,
        position: InsertPosition,
        timing: EntryTiming,
        fixed_time_utc: Option<DateTime>,
    ) -> Result<(), ActionFailure>;

    /// Insere un element de la mediatheque a une position precise de la playlist (glisser-deposer) ; bornee a la zone en attente.
    async fn insert_media_at(&self, run: &ActionContext, media_item_id: i64, _index: i32) -> Result<(), ActionFailure> {
        self.insert_media(run, Some(media_item_id), None, InsertPosition::Next, EntryTiming::Normal, None)
            .await
    }

    /// Insere un element « extraits à venir » (hooks des `count` prochains titres, montes par l'automation, ADR-0029). Par defaut : `insert_media` avec le chemin `hook:N`.
    async fn insert_hook(
        &self,
        run: &ActionContext,
        count: i32,
        position: InsertPosition,
        timing: EntryTiming,
        fixed_time_utc: Option<DateTime>,
    ) -> Result<(), ActionFailure> {
        let path = format!("{}{}", PlaylistEntry::HOOK_SCHEME, count.clamp(1, 10));
        self.insert_media(run, None, Some(&path), position, timing, fixed_time_utc).await
    }

    /// Retourne le nombre d'elements inseres.
    #[allow(clippy::too_many_arguments)]
    async fn insert_from_source(
        &self,
        run: &ActionContext,
        category_id: Option<i32>,
        virtual_folder_id: Option<i32>,
        count: i32,
        position: InsertPosition,
        timing: EntryTiming,
        fixed_time_utc: Option<DateTime>,
    ) -> Result<i32, ActionFailure>;

    /// Insere les lignes planifiees d'une liste de log separee pour l'heure nominale (`run.nominal_utc`). Retourne le nombre de lignes inserees, ou deja presentes dans l'heure
    /// principale quand l'ecran y est integre par un creneau Ecran (pas de seconde insertion) ; 0 = liste inconnue ou heure non planifiee.
    async fn insert_list(
        &self,
        run: &ActionContext,
        list: &str,
        position: InsertPosition,
        timing: EntryTiming,
        fixed_time_utc: Option<DateTime>,
    ) -> Result<i32, ActionFailure>;

    async fn play_next(&self, run: &ActionContext) -> Result<(), ActionFailure>;
    async fn fade(&self, run: &ActionContext, fade: Option<TimeSpan>) -> Result<(), ActionFailure>;
    async fn stop(&self, run: &ActionContext, fade: bool) -> Result<(), ActionFailure>;
    async fn skip_next(&self, run: &ActionContext) -> Result<(), ActionFailure>;
    async fn resume(&self, run: &ActionContext) -> Result<(), ActionFailure>;
    async fn set_mode(&self, run: &ActionContext, mode: PlayoutMode) -> Result<(), ActionFailure>;
    async fn trigger_cart(&self, run: &ActionContext, page: Option<&str>, index: i32) -> Result<(), ActionFailure>;
    async fn stop_carts(&self, run: &ActionContext, fade: bool) -> Result<(), ActionFailure>;
    async fn log(&self, run: &ActionContext, level: &str, message: &str) -> Result<(), ActionFailure>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionContext {
    pub trigger: TriggerKind,
    pub key: String,
    pub fired_utc: DateTime,
    pub nominal_utc: DateTime,
    pub source_name: Option<String>,
    /// Evenement tire a son heure par la boucle, pas a la main. En C#, `EventFired` precede ces listes-la seulement, dans le meme flot.
    pub on_schedule: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionRunResult {
    pub list_name: Option<String>,
    pub context: ActionContext,
    pub executed: i32,
    pub errors: Vec<String>,
}

impl ActionRunResult {
    pub fn success(&self) -> bool {
        self.errors.is_empty()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActionEngineOptions {
    /// Un evenement rate de plus que cette duree (arret, blocage) n'est pas rejoue : incident et occurrence suivante.
    pub missed_window: TimeSpan,
    pub poll: Duration,
    pub max_list_depth: i32,
}

impl Default for ActionEngineOptions {
    fn default() -> Self {
        ActionEngineOptions {
            missed_window: TimeSpan::from_secs(60),
            poll: Duration::from_millis(250),
            max_list_depth: 8,
        }
    }
}

/// Prochaine occurrence d'un evenement ; sans heure : desactive ou termine.
#[derive(Clone, Debug, PartialEq)]
pub struct UpcomingEvent {
    pub event: ScheduledEvent,
    pub next_nominal_utc: Option<DateTime>,
    pub fire_utc: Option<DateTime>,
}

/// Moteur d'Actions : evenements horodates (event scheduler) et liaisons declencheur -> actions (bouton, raccourci, GPIO, REST, debut / fin d'element, silence, demarrage, mode).
/// Pilote par une horloge injectable : [`tick`](Self::tick) est appelable directement dans les tests. Les listes s'executent une a la fois, dans l'ordre ; chaque action est isolee.
///
/// Laisser tomber un futur du moteur annule la liste en cours. Se cree dans un runtime tokio : les declencheurs venus d'autres threads y lancent leurs listes.
pub struct ActionEngine {
    shared: Arc<Shared>,
    runtime: Handle,
    timer: Mutex<Option<JoinHandle<()>>>,
}

struct Shared {
    host: Arc<dyn ActionHost>,
    clock: Arc<dyn Clock>,
    zone: TimeZone,
    options: ActionEngineOptions,
    gate: Mutex<Gate>,
    run_lock: tokio::sync::Mutex<()>,
    executed: Event<ActionRunResult>,
    incident: Event<AutomationIncident>,
    event_fired: Event<(ScheduledEvent, DateTime)>,
}

#[derive(Default)]
struct Gate {
    events: Vec<Scheduled>,
    bindings: Vec<TriggerBinding>,
    lists: Vec<ActionList>,
}

struct Scheduled {
    event: ScheduledEvent,
    next_nominal_utc: Option<DateTime>,
    last_nominal_utc: Option<DateTime>,
}

struct Due {
    event: ScheduledEvent,
    nominal: DateTime,
    missed: bool,
}

impl ActionEngine {
    /// Panique hors d'un runtime tokio.
    pub fn new(host: Arc<dyn ActionHost>, clock: Arc<dyn Clock>, zone: TimeZone, options: ActionEngineOptions) -> Self {
        ActionEngine {
            shared: Arc::new(Shared {
                host,
                clock,
                zone,
                options,
                gate: Mutex::default(),
                run_lock: tokio::sync::Mutex::new(()),
                executed: Event::new(),
                incident: Event::new(),
                event_fired: Event::new(),
            }),
            runtime: Handle::current(),
            timer: Mutex::new(None),
        }
    }

    pub fn time_zone(&self) -> TimeZone {
        self.shared.zone
    }

    /// Apres chaque execution de liste (journal, tests, API).
    pub fn executed(&self) -> &Event<ActionRunResult> {
        &self.shared.executed
    }

    pub fn incident(&self) -> &Event<AutomationIncident> {
        &self.shared.incident
    }

    /// Un evenement a ete declenche (avant execution) : heure nominale, pour marquer la derniere execution en base.
    pub fn event_fired(&self) -> &Event<(ScheduledEvent, DateTime)> {
        &self.shared.event_fired
    }

    // ------------------------------------------------------------------
    // Definitions
    // ------------------------------------------------------------------

    /// Remplace les evenements. Les prochaines occurrences sont recalculees ; un evenement deja connu garde sa derniere occurrence tiree (pas de double tir).
    ///
    /// Un evenement a la planification illisible est garde sans occurrence, les autres sont tous en place ; l'erreur dit lequel, a journaliser par l'appelant. En C#, il faisait
    /// perdre tous ceux qui le suivaient.
    pub fn set_events(&self, events: Vec<ScheduledEvent>) -> Result<(), ArgumentError> {
        let now = self.shared.clock.utc_now();
        let mut gate = lock(&self.shared.gate);
        let previous = std::mem::take(&mut gate.events);
        let earliest = now.minus(self.shared.options.missed_window);
        let mut refused = Vec::new();
        for event in events {
            let known = previous.iter().find(|s| event.id != 0 && s.event.id == event.id);
            let last_nominal_utc = known.and_then(|s| s.last_nominal_utc);
            let after = last_nominal_utc.filter(|last| *last > earliest).unwrap_or(earliest);
            let mut next_nominal_utc = None;
            if event.is_enabled {
                match event.schedule.next_nominal_utc(after, self.shared.zone) {
                    Ok(next) => next_nominal_utc = next,
                    Err(error) => refused.push(format!("Événement « {} » : {error}", event.name)),
                }
            }
            gate.events.push(Scheduled {
                event,
                next_nominal_utc,
                last_nominal_utc,
            });
        }
        if refused.is_empty() {
            Ok(())
        } else {
            Err(ArgumentError(refused.join(" | ")))
        }
    }

    pub fn set_bindings(&self, bindings: Vec<TriggerBinding>) {
        lock(&self.shared.gate).bindings = bindings;
    }

    /// Listes nommees ; a nom egal (casse indifferente), la derniere gagne.
    pub fn set_lists(&self, lists: Vec<ActionList>) {
        let mut gate = lock(&self.shared.gate);
        gate.lists.clear();
        gate.lists
            .extend(lists.into_iter().filter(|l| l.name.as_ref().is_some_and(|n| !n.is_empty())));
    }

    /// Tous les evenements, par heure de tir ; ceux qui n'en ont plus viennent a la fin.
    pub fn upcoming(&self) -> Vec<UpcomingEvent> {
        let row = |s: &Scheduled| UpcomingEvent {
            event: s.event.clone(),
            next_nominal_utc: s.next_nominal_utc,
            fire_utc: s.next_nominal_utc.map(|n| s.event.schedule.fire_time_utc(n)),
        };
        let mut rows: Vec<_> = lock(&self.shared.gate).events.iter().map(row).collect();
        rows.sort_by_key(|r| (r.fire_utc.is_none(), r.fire_utc));
        rows
    }

    // ------------------------------------------------------------------
    // Boucle
    // ------------------------------------------------------------------

    pub fn start(&self) {
        let mut timer = lock(&self.timer);
        if timer.is_some() {
            return;
        }
        let shared = self.shared.clone();
        *timer = Some(
            self.runtime.spawn(
                async move {
                    loop {
                        shared.tick().await;
                        tokio::time::sleep(shared.options.poll).await;
                    }
                }
                .in_current_span(),
            ),
        );
    }

    /// Arrete la boucle et attend sa fin ; la liste en cours est annulee. Les declencheurs externes restent possibles.
    pub async fn stop(&self) {
        let timer = lock(&self.timer).take();
        if let Some(timer) = timer {
            timer.abort();
            _ = timer.await;
        }
    }

    /// Execute les evenements dus. Retourne le nombre d'evenements tires (rates compris).
    pub async fn tick(&self) -> usize {
        self.shared.tick().await
    }

    /// Tire un evenement a la main, tout de suite (heure nominale = maintenant). `None` : nom inconnu.
    pub async fn fire_event(&self, name: &str) -> Option<ActionRunResult> {
        let event = lock(&self.shared.gate)
            .events
            .iter()
            .find(|s| eq_ignore_case(&s.event.name, name))
            .map(|s| s.event.clone())?;
        let now = self.shared.clock.utc_now();
        let context = ActionContext {
            trigger: TriggerKind::Time,
            key: event.name.clone(),
            fired_utc: now,
            nominal_utc: now,
            source_name: Some(event.name.clone()),
            on_schedule: false,
        };
        Some(self.run(&event.actions, &context).await)
    }

    // ------------------------------------------------------------------
    // Declencheurs externes
    // ------------------------------------------------------------------

    /// Execute les liaisons dont la cle correspond. Retourne les resultats (vide si aucune liaison).
    pub async fn trigger(&self, kind: TriggerKind, key: &str) -> Vec<ActionRunResult> {
        self.shared.trigger(kind, key).await
    }

    /// A brancher sur `AutomationEngine::entry_event` : ItemStart / ItemEnd avec les cles `*`, nom du type, `id:N`.
    pub fn on_entry_event(&self, event: &EntryEvent) {
        let kind = match event.kind {
            EntryEventKind::Started => TriggerKind::ItemStart,
            EntryEventKind::Ended | EntryEventKind::Cut => TriggerKind::ItemEnd,
            EntryEventKind::Skipped | EntryEventKind::Interrupted => return,
        };
        if !lock(&self.shared.gate).bindings.iter().any(|b| b.is_enabled && b.kind == kind) {
            return;
        }
        let shared = self.shared.clone();
        let item_kind = event.entry.kind.to_string();
        let media_item_id = event.entry.media_item_id;
        self.runtime.spawn(
            async move {
                shared.trigger(kind, &item_kind).await;
                if let Some(id) = media_item_id {
                    shared.trigger(kind, &format!("id:{id}")).await;
                }
            }
            .in_current_span(),
        );
    }

    pub fn on_mode_changed(&self, mode: PlayoutMode) {
        self.trigger_apart(TriggerKind::ModeChanged, mode.to_string());
    }

    pub fn on_silence(&self) {
        self.trigger_apart(TriggerKind::Silence, "*".to_owned());
    }

    pub async fn on_startup(&self) -> Vec<ActionRunResult> {
        self.shared.trigger(TriggerKind::Startup, "*").await
    }

    fn trigger_apart(&self, kind: TriggerKind, key: String) {
        let shared = self.shared.clone();
        self.runtime
            .spawn(async move { shared.trigger(kind, &key).await }.in_current_span());
    }

    // ------------------------------------------------------------------
    // Execution
    // ------------------------------------------------------------------

    pub async fn run(&self, list: &ActionList, context: &ActionContext) -> ActionRunResult {
        self.shared.run(list, context).await
    }
}

impl Drop for ActionEngine {
    fn drop(&mut self) {
        if let Some(timer) = lock(&self.timer).take() {
            timer.abort();
        }
    }
}

impl Shared {
    async fn tick(&self) -> usize {
        let now = self.clock.utc_now();
        let mut due = Vec::new();
        for s in &mut lock(&self.gate).events {
            while let Some(nominal) = s.next_nominal_utc {
                let fire = s.event.schedule.fire_time_utc(nominal);
                if fire > now {
                    break;
                }
                due.push(Due {
                    event: s.event.clone(),
                    nominal,
                    missed: now.since(fire) > self.options.missed_window,
                });
                s.last_nominal_utc = Some(nominal);
                // La planification a deja ete verifiee par `set_events` : elle ne peut plus etre refusee.
                s.next_nominal_utc = s.event.schedule.next_nominal_utc(nominal, self.zone).unwrap_or_default();
            }
        }
        let count = due.len();
        for Due { event, nominal, missed } in due {
            if missed {
                let late = now.since(nominal).ticks().unsigned_abs() / TimeSpan::TICKS_PER_SECOND as u64;
                let message = format!(
                    "Événement « {} » prévu à {} UTC non exécuté (retard {:02}:{:02}:{:02})",
                    event.name,
                    nominal.naive().format("%H:%M:%S"),
                    late / 3600 % 24,
                    late / 60 % 60,
                    late % 60
                );
                self.incident.raise(&AutomationIncident {
                    at_utc: now,
                    kind: "evenement-rate".to_owned(),
                    message,
                    entry_id: None,
                });
                continue;
            }
            let context = ActionContext {
                trigger: TriggerKind::Time,
                key: event.name.clone(),
                fired_utc: now,
                nominal_utc: nominal,
                source_name: Some(event.name.clone()),
                on_schedule: true,
            };
            let fired = (event, nominal);
            self.event_fired.raise(&fired);
            self.run(&fired.0.actions, &context).await;
        }
        count
    }

    async fn trigger(&self, kind: TriggerKind, key: &str) -> Vec<ActionRunResult> {
        let matches = |b: &&TriggerBinding| b.is_enabled && b.kind == kind && b.matches(key);
        let bindings: Vec<_> = lock(&self.gate).bindings.iter().filter(matches).cloned().collect();
        let now = self.clock.utc_now();
        let mut results = Vec::with_capacity(bindings.len());
        for binding in bindings {
            let context = ActionContext {
                trigger: kind,
                key: key.to_owned(),
                fired_utc: now,
                nominal_utc: now,
                source_name: Some(binding.name.unwrap_or_else(|| format!("{kind}:{}", binding.key))),
                on_schedule: false,
            };
            results.push(self.run(&binding.actions, &context).await);
        }
        results
    }

    async fn run(&self, list: &ActionList, context: &ActionContext) -> ActionRunResult {
        let _one_at_a_time = self.run_lock.lock().await;
        let mut errors = Vec::new();
        let executed = self.run_inner(list, context, &mut errors, 0, &mut Vec::new()).await;
        let (trigger, key) = (context.trigger, &context.key);
        if errors.is_empty() {
            let name = list.name.as_ref().or(context.source_name.as_ref()).map_or("", |n| n);
            tracing::info!("Actions {name} ({trigger} {key}) : {executed} action(s) executee(s)");
        } else {
            let name = list.name.as_deref().unwrap_or("");
            tracing::warn!(
                "Actions {name} ({trigger} {key}) : {} erreur(s) : {}",
                errors.len(),
                errors.join(" | ")
            );
        }
        let result = ActionRunResult {
            list_name: list.name.clone(),
            context: context.clone(),
            executed,
            errors,
        };
        self.executed.raise(&result);
        result
    }

    /// `stack` : listes nommees en cours, pour refuser les boucles. Futur alloue : une liste peut en contenir une autre.
    fn run_inner<'a>(
        &'a self,
        list: &'a ActionList,
        context: &'a ActionContext,
        errors: &'a mut Vec<String>,
        depth: i32,
        stack: &'a mut Vec<String>,
    ) -> Pin<Box<dyn Future<Output = i32> + Send + 'a>> {
        Box::pin(async move {
            let mut executed = 0;
            for action in &list.actions {
                if let PlayoutAction::RunList { name } = action {
                    let sub = lock(&self.gate)
                        .lists
                        .iter()
                        .rev()
                        .find(|l| l.name.as_ref().is_some_and(|n| eq_ignore_case(n, name)))
                        .cloned();
                    match sub {
                        None => errors.push(format!("RunList : liste « {name} » inconnue")),
                        Some(_) if depth + 1 >= self.options.max_list_depth || stack.iter().any(|s| eq_ignore_case(s, name)) => {
                            errors.push(format!("RunList : boucle ou profondeur excessive sur « {name} »"));
                        }
                        Some(sub) => {
                            stack.push(name.clone());
                            executed += self.run_inner(&sub, context, errors, depth + 1, stack).await;
                            stack.pop();
                        }
                    }
                    executed += 1; // une liste refusee compte aussi
                    continue;
                }
                match self.perform(action, context, errors).await {
                    Ok(()) => executed += 1,
                    Err(error) => {
                        tracing::warn!("Action {} en echec ({} {}) : {error}", action.kind(), context.trigger, context.key);
                        errors.push(format!("{} : {error}", action.kind()));
                    }
                }
            }
            executed
        })
    }

    async fn perform(&self, action: &PlayoutAction, run: &ActionContext, errors: &mut Vec<String>) -> Result<(), ActionFailure> {
        let host = self.host.as_ref();
        let fixed =
            |timing: EntryTiming, offset: i32| (timing != EntryTiming::Normal).then(|| run.nominal_utc.add_ms(1000 * i64::from(offset)));
        match action {
            PlayoutAction::InsertMedia {
                media_item_id,
                file_path,
                position,
                timing,
                offset_seconds,
            } => {
                let at = fixed(*timing, *offset_seconds);
                host.insert_media(run, *media_item_id, file_path.as_deref(), *position, *timing, at)
                    .await
            }
            PlayoutAction::InsertFromSource {
                category_id,
                virtual_folder_id,
                count,
                position,
                timing,
                offset_seconds,
            } => {
                let at = fixed(*timing, *offset_seconds);
                let inserted = host
                    .insert_from_source(run, *category_id, *virtual_folder_id, *count, *position, *timing, at)
                    .await?;
                if inserted < *count {
                    errors.push(format!("InsertFromSource : {inserted}/{count} élément(s) inséré(s)"));
                }
                Ok(())
            }
            PlayoutAction::InsertHook {
                count,
                position,
                timing,
                offset_seconds,
            } => {
                host.insert_hook(run, *count, *position, *timing, fixed(*timing, *offset_seconds))
                    .await
            }
            PlayoutAction::InsertList {
                list,
                position,
                timing,
                offset_seconds,
            } => {
                if host
                    .insert_list(run, list, *position, *timing, fixed(*timing, *offset_seconds))
                    .await?
                    == 0
                {
                    let hour = run.nominal_utc.naive().format("%H:%M");
                    errors.push(format!(
                        "InsertList : liste « {list} » inconnue ou sans heure planifiée à {hour} UTC"
                    ));
                }
                Ok(())
            }
            PlayoutAction::PlayNext => host.play_next(run).await,
            PlayoutAction::Fade { seconds } => host.fade(run, seconds.map(seconds_span).transpose()?).await,
            PlayoutAction::Stop { fade } => host.stop(run, *fade).await,
            PlayoutAction::SkipNext => host.skip_next(run).await,
            PlayoutAction::Resume => host.resume(run).await,
            PlayoutAction::SetMode { mode } => host.set_mode(run, *mode).await,
            PlayoutAction::TriggerCart { page, index } => host.trigger_cart(run, page.as_deref(), *index).await,
            PlayoutAction::StopCarts { fade } => host.stop_carts(run, *fade).await,
            PlayoutAction::Log { level, message } => host.log(run, level, message).await,
            PlayoutAction::RunList { .. } => unreachable!("traite par run_inner"),
        }
    }
}

/// `TimeSpan.FromSeconds`, qui refuse une duree indefinie ou demesuree.
fn seconds_span(seconds: f64) -> Result<TimeSpan, ArgumentError> {
    let ticks = seconds * TimeSpan::TICKS_PER_SECOND as f64;
    if ticks.is_nan() {
        return Err(ArgumentError(
            "TimeSpan does not accept floating point Not-a-Number values.".to_owned(),
        ));
    }
    if !(i64::MIN as f64..i64::MAX as f64).contains(&ticks) {
        return Err(ArgumentError("TimeSpan overflowed because the duration is too long.".to_owned()));
    }
    Ok(TimeSpan::from_secs_f64(seconds))
}
