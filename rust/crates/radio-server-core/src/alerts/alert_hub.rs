//! Porte de `Alerts/AlertHub.cs`.

use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::TimeDelta;
use indexmap::IndexMap;
use radio_contracts::{DateTime, text};
use radio_server_data::{AlertWebhookRow, DbError, RadioDb, ServerSettingsStore, Station, params};
use radio_server_encoders::UtcNow;
use tokio::sync::{Notify, watch};
use tokio::task::JoinHandle;
use tokio::time::sleep;
use tokio_util::sync::{CancellationToken, DropGuard};

use super::discord_alert_message::{self as message, Embed};
use super::{
    AlertGrouper, AlertRule, AlertSignal, AlertStationInfo, DiscordSendOutcome, DiscordWebhookClient, DiscordWebhookUrl, alert_events,
};
use crate::error::db_error_name;
use crate::grid_time::find_time_zone;
use crate::support::{lock, round_trip};

/// Reglages de l'[`AlertHub`] ; les valeurs par defaut sont celles de la production, les tests les raccourcissent.
#[derive(Clone)]
pub struct AlertHubOptions {
    /// Periode de la boucle : lecture des signaux, regroupement.
    pub tick: Duration,
    /// Relecture des webhooks (ceux changes par un autre processus).
    pub reload_every: Duration,
    /// Signaux en attente de la boucle ; au-dela, le plus ancien est ecarte.
    pub signal_capacity: usize,
    /// Messages en attente par webhook ; au-dela, le plus ancien est ecarte.
    pub queue_capacity: usize,
    pub max_attempts: usize,
    /// Attente avant le 2e, le 3e, le 4e essai.
    pub backoff: Vec<Duration>,
    /// Un 429 qui demande d'attendre plus longtemps : le message en cours est abandonne, la pause reste respectee.
    pub max_hold_on_rate_limit: Duration,
    /// Apres un refus definitif (webhook supprime, jeton faux), silence vers ce webhook pour ne pas insister aupres de Discord.
    pub pause_after_rejection: Duration,
    /// Ecart entre deux envois d'un meme webhook.
    pub min_spacing: Duration,
    /// Embeds par message Discord : quelques-uns restent sous sa limite de 6 000 caracteres.
    pub max_embeds_per_message: usize,
    /// A l'arret du serveur, temps laisse aux messages en attente.
    pub flush_on_stop: Duration,
    /// Attente de la premiere lecture des webhooks au demarrage ; la boucle continue de toute facon.
    pub first_load_wait: Duration,
    /// Horloge du regroupement.
    pub utc_now: UtcNow,
}

impl Default for AlertHubOptions {
    fn default() -> Self {
        AlertHubOptions {
            tick: Duration::from_secs(1),
            reload_every: Duration::from_secs(30),
            signal_capacity: 1024,
            queue_capacity: 64,
            max_attempts: 4,
            backoff: [1, 3, 10].map(Duration::from_secs).to_vec(),
            max_hold_on_rate_limit: Duration::from_secs(120),
            pause_after_rejection: Duration::from_secs(600),
            min_spacing: Duration::from_millis(500),
            max_embeds_per_message: 5,
            flush_on_stop: Duration::from_secs(3),
            first_load_wait: Duration::from_secs(5),
            utc_now: Arc::new(DateTime::utc_now),
        }
    }
}

/// Etat d'envoi d'un webhook dans ce processus (page d'administration).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AlertWebhookStatus {
    pub last_success_utc: Option<DateTime>,
    pub last_failure_utc: Option<DateTime>,
    pub last_failure: Option<String>,
    pub sent: u64,
    pub abandoned: u64,
    pub queued: usize,
}

struct Config {
    webhooks: Vec<(AlertWebhookRow, Option<DiscordWebhookUrl>)>,
    /// Par code en majuscules.
    stations: IndexMap<String, AlertStationInfo>,
}

/// Alertes Discord du processus qui fait tourner l'antenne (ADR-0053). [`raise`](Self::raise) ne fait qu'une ecriture dans une file bornee : aucun
/// appelant (thread d'automation, detecteur de silence, boucle de station) n'attend jamais le reseau, la base ou Discord. Une boucle de fond lit la file,
/// filtre par webhook, regroupe ([`AlertGrouper`]) et passe les messages a une tache par webhook, chacune avec sa file bornee : un webhook en panne ne
/// retarde pas les autres. Delai court, respect de 429 et Retry-After, quelques nouveaux essais puis abandon journalise. Les webhooks sont gardes en
/// memoire : une base coupee n'empeche pas d'annoncer qu'elle est coupee. L'adresse d'un webhook ne va jamais au journal : seulement son nom.
///
/// [`start`](Self::start) et [`dispose`](Self::dispose) s'appellent dans un runtime tokio. L'abandonner arrete tout sans attendre.
pub struct AlertHub {
    shared: Arc<Shared>,
    running: Mutex<Option<JoinHandle<Turns>>>,
    /// Arrete la boucle et les envois si l'objet est abandonne sans `dispose`.
    _abandoned: DropGuard,
}

struct Shared {
    db: RadioDb,
    client: Arc<DiscordWebhookClient>,
    options: AlertHubOptions,
    signals: Mutex<VecDeque<AlertSignal>>,
    dropped_signals: AtomicU64,
    workers: Mutex<IndexMap<i32, Arc<Worker>>>,
    config: Mutex<Option<Arc<Config>>>,
    first_load: watch::Sender<bool>,
    refresh: AtomicBool,
    reload_failed: AtomicBool,
    closed: AtomicBool,
    /// Fin de la boucle.
    stop: CancellationToken,
    /// Fin de tout, envois compris.
    abandoned: CancellationToken,
}

/// Etat de la boucle seule.
#[derive(Default)]
struct Turns {
    applied: Option<Arc<Config>>,
    reported_invalid: HashSet<i32>,
    reported_dropped: u64,
    groupers: IndexMap<i32, AlertGrouper>,
}

impl AlertHub {
    /// Ecart sous lequel deux demarrages ne font qu'un message.
    pub const RESTART_WINDOW: TimeDelta = TimeDelta::minutes(5);

    pub fn new(db: &RadioDb, client: Arc<DiscordWebhookClient>, options: AlertHubOptions) -> Self {
        let abandoned = CancellationToken::new();
        let shared = Arc::new(Shared {
            db: db.clone(),
            client,
            options,
            signals: Mutex::new(VecDeque::new()),
            dropped_signals: AtomicU64::new(0),
            workers: Mutex::new(IndexMap::new()),
            config: Mutex::new(None),
            first_load: watch::Sender::new(false),
            refresh: AtomicBool::new(false),
            reload_failed: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            stop: abandoned.child_token(),
            abandoned: abandoned.clone(),
        });
        AlertHub {
            shared,
            running: Mutex::new(None),
            _abandoned: abandoned.drop_guard(),
        }
    }

    /// Client d'envoi (bouton « Envoyer un test »).
    pub fn client(&self) -> &Arc<DiscordWebhookClient> {
        &self.shared.client
    }

    /// Signaux ecartes depuis le demarrage : file pleine (tests, diagnostic).
    pub fn dropped_signals(&self) -> u64 {
        self.shared.dropped_signals.load(Ordering::Acquire)
    }

    /// Note un signal. Ne bloque jamais : appelable depuis n'importe quel fil.
    pub fn raise(&self, signal: AlertSignal) {
        let shared = &self.shared;
        if shared.closed.load(Ordering::Acquire) {
            return;
        }
        let mut signals = lock(&shared.signals);
        if signals.len() >= shared.options.signal_capacity {
            signals.pop_front();
            shared.dropped_signals.fetch_add(1, Ordering::AcqRel);
        }
        signals.push_back(signal);
    }

    /// Relit les webhooks au prochain tour (modification depuis l'administration de ce processus).
    pub fn refresh(&self) {
        self.shared.refresh.store(true, Ordering::Release);
    }

    pub fn status_of(&self, webhook_id: i32) -> Option<AlertWebhookStatus> {
        let worker = lock(&self.shared.workers).get(&webhook_id).cloned()?;
        Some(worker.status())
    }

    /// Lance la boucle ; attend la premiere lecture des webhooks, le temps d'annoncer le demarrage du serveur, jamais plus de quelques secondes.
    pub async fn start(&self) {
        {
            let mut running = lock(&self.running);
            if running.is_some() || self.shared.closed.load(Ordering::Acquire) {
                return;
            }
            *running = Some(tokio::spawn(Arc::clone(&self.shared).run()));
        }
        let mut loaded = self.shared.first_load.subscribe();
        // Delai passe : la boucle continue, les signaux attendent les webhooks.
        drop(tokio::time::timeout(self.shared.options.first_load_wait, loaded.wait_for(|done| *done)).await);
    }

    /// Annonce le demarrage du serveur (une fois par demarrage). Un serveur qui redemarre en boucle ne fait pas un message par redemarrage : la date du
    /// dernier message est gardee en base, les redemarrages de moins de [`RESTART_WINDOW`](Self::RESTART_WINDOW) sont comptes et resumes au message
    /// suivant.
    pub async fn raise_server_started(&self, station_code: Option<&str>, version: &str, stations_on_air: usize) {
        let now = (self.shared.options.utc_now)();
        let skipped = match self.note_start(station_code, now).await {
            Ok(Start::Close(count)) => {
                tracing::info!("Alertes : redémarrage rapproché, pas d'annonce ({count} depuis la dernière)");
                return;
            }
            Ok(Start::Announce(skipped)) => skipped,
            Err(error) => {
                tracing::debug!(
                    "Alertes : date du dernier démarrage illisible ({}), annonce quand même",
                    db_error_name(&error)
                );
                0
            }
        };
        let stations = match station_code {
            Some(_) => String::new(),
            None => format!(" {stations_on_air} station(s) à l'antenne."),
        };
        let others = if skipped > 0 {
            format!(" {skipped} autre(s) redémarrage(s) depuis le message précédent.")
        } else {
            String::new()
        };
        let detail = format!("Serveur démarré, version {version}.{stations}{others}");
        self.raise(AlertSignal::occurred(&alert_events::SERVER_STARTED, station_code, Some(&detail)).at(now));
    }

    async fn note_start(&self, station_code: Option<&str>, now: DateTime) -> Result<Start, DbError> {
        let store = ServerSettingsStore::new(&self.shared.db);
        let key = ServerSettingsStore::alerts_last_start_key(station_code);
        let stored = store.get(&key).await?.unwrap_or_default();
        let mut skipped = 0;
        if let [date, count] = stored.split('|').collect::<Vec<_>>()[..]
            && let Some(last) = DateTime::parse(date)
            && let Some(count) = text::parse_int(count)
        {
            skipped = count;
            // Une date plus loin dans l'avenir vient d'une horloge fausse : la suivre ferait taire tous les demarrages jusque-la.
            if (now - last).abs() < Self::RESTART_WINDOW {
                skipped += 1;
                store.set(&key, &format!("{date}|{skipped}")).await?;
                return Ok(Start::Close(skipped));
            }
        }
        store.set(&key, &format!("{}|0", round_trip(now))).await?;
        Ok(Start::Announce(skipped))
    }

    /// Arret : plus aucun signal accepte, un dernier tour, puis quelques secondes pour ce qui est en file. L'arret de l'antenne n'est jamais retenu plus
    /// que [`AlertHubOptions::flush_on_stop`] par Discord.
    pub async fn dispose(&self) {
        let shared = &self.shared;
        if shared.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        shared.stop.cancel();
        let running = lock(&self.running).take();
        let mut turns = match running {
            Some(running) => running.await.unwrap_or_default(),
            None => Turns::default(),
        };
        shared.turn(&mut turns);
        let workers = shared.workers_snapshot();
        for w in &workers {
            w.complete();
        }
        let mut tasks: Vec<_> = workers.iter().filter_map(|w| lock(&w.run).take()).collect();
        let all = async {
            for task in &mut tasks {
                drop(task.await);
            }
        };
        tokio::pin!(all);
        if tokio::time::timeout(shared.options.flush_on_stop, &mut all).await.is_err() {
            shared.abandoned.cancel();
            // Un envoi annule rend la main aussitot ; sinon il finira seul.
            drop(tokio::time::timeout(Duration::from_millis(500), &mut all).await);
        }
        shared.abandoned.cancel();
    }
}

enum Start {
    /// Trop pres du precedent : ce qui a ete compte depuis l'annonce.
    Close(i32),
    /// A annoncer, avec ce qui a ete compte depuis l'annonce precedente.
    Announce(i32),
}

impl Shared {
    async fn run(self: Arc<Self>) -> Turns {
        let mut turns = Turns::default();
        let mut next_reload = Instant::now();
        let mut reload: Option<JoinHandle<()>> = None;
        while !self.stop.is_cancelled() {
            let due = Instant::now() >= next_reload || self.refresh.load(Ordering::Acquire);
            if due && reload.as_ref().is_none_or(JoinHandle::is_finished) {
                self.refresh.store(false, Ordering::Release);
                next_reload = Instant::now() + self.options.reload_every;
                // Hors de la boucle : une base lente ne retarde pas les alertes.
                let shared = Arc::clone(&self);
                reload = Some(tokio::spawn(async move {
                    shared.stop.run_until_cancelled(shared.reload()).await;
                }));
            }
            self.turn(&mut turns);
            if self.stop.run_until_cancelled(sleep(self.options.tick)).await.is_none() {
                break;
            }
        }
        turns
    }

    /// Un tour : webhooks a jour, signaux distribues, messages dus mis en file. Tant que les webhooks ne sont pas connus, les signaux attendent.
    fn turn(self: &Arc<Self>, turns: &mut Turns) {
        let Some(config) = lock(&self.config).clone() else { return };
        self.apply(turns, &config);
        let workers = self.workers_snapshot();
        let signals = std::mem::take(&mut *lock(&self.signals));
        for signal in signals {
            for w in &workers {
                if w.rule().matches(signal.event, signal.station_code.as_deref())
                    && let Some(grouper) = turns.groupers.get_mut(&w.id)
                {
                    grouper.feed(&signal);
                }
            }
        }
        let now = (self.options.utc_now)();
        for w in &workers {
            let Some(grouper) = turns.groupers.get_mut(&w.id) else { continue };
            for notice in grouper.tick(now) {
                let code = notice.station_code.as_deref().unwrap_or_default();
                w.enqueue(message::build(&notice, config.stations.get(&text::upper(code))));
            }
        }
        let dropped = self.dropped_signals.load(Ordering::Acquire);
        if dropped != turns.reported_dropped {
            tracing::warn!("Alertes : {} signal(aux) écarté(s), file pleine", dropped - turns.reported_dropped);
            turns.reported_dropped = dropped;
        }
    }

    fn workers_snapshot(&self) -> Vec<Arc<Worker>> {
        lock(&self.workers).values().cloned().collect()
    }

    async fn reload(&self) {
        match self.read_config().await {
            Ok(config) => {
                *lock(&self.config) = Some(Arc::new(config));
                if self.reload_failed.swap(false, Ordering::AcqRel) {
                    tracing::info!("Alertes : webhooks de nouveau lisibles");
                }
            }
            Err(error) => {
                // Base coupee, migration pas encore passee : les webhooks connus continuent de servir, l'antenne n'en sait rien.
                if !self.reload_failed.swap(true, Ordering::AcqRel) {
                    tracing::warn!(
                        "Alertes : webhooks illisibles ({}) ; on garde ceux déjà connus",
                        db_error_name(&error)
                    );
                }
            }
        }
        self.first_load.send_replace(true);
    }

    async fn read_config(&self) -> Result<Config, DbError> {
        let mut db = self.db.context();
        let rows = db
            .query::<AlertWebhookRow>()
            .filter("`IsEnabled` = ?", params![true])
            .to_list()
            .await?;
        let stations = db
            .query::<Station>()
            .columns::<(String, String, String)>("`Code`, `Name`, `TimeZone`")
            .await?;
        let info = |(code, name, zone): (String, String, String)| {
            let time_zone = find_time_zone(Some(&zone));
            (text::upper(&code), AlertStationInfo { code, name, time_zone })
        };
        let with_url = |row: AlertWebhookRow| {
            let url = DiscordWebhookUrl::parse(Some(&row.url));
            (row, url)
        };
        Ok(Config {
            webhooks: rows.into_iter().map(with_url).collect(),
            stations: stations.into_iter().map(info).collect(),
        })
    }

    /// Met les taches d'envoi en accord avec les webhooks actifs ; l'etat de regroupement d'un webhook modifie est garde.
    fn apply(self: &Arc<Self>, turns: &mut Turns, config: &Arc<Config>) {
        if turns.applied.as_ref().is_some_and(|applied| Arc::ptr_eq(applied, config)) {
            return;
        }
        turns.applied = Some(Arc::clone(config));
        let mut wanted = HashSet::new();
        let mut workers = lock(&self.workers);
        for (row, url) in &config.webhooks {
            let Some(url) = url else {
                if turns.reported_invalid.insert(row.id) {
                    tracing::warn!(
                        "Alertes : webhook « {} » ignoré, son adresse enregistrée n'est pas valide",
                        row.name
                    );
                }
                continue;
            };
            wanted.insert(row.id);
            let rule = AlertRule::from_row(row);
            let delay = rule.group_delay;
            turns.groupers.entry(row.id).or_insert_with(|| AlertGrouper::new(delay)).delay = delay;
            match workers.get(&row.id) {
                Some(existing) => existing.update(row, url, rule),
                None => {
                    workers.insert(row.id, Worker::start(self, row, url, rule));
                }
            }
        }
        turns.groupers.retain(|id, _| wanted.contains(id));
        workers.retain(|id, worker| {
            let kept = wanted.contains(id);
            if !kept {
                worker.cancel();
            }
            kept
        });
    }
}

// ------------------------------------------------------------------ envoi d'un webhook

struct Worker {
    id: i32,
    client: Arc<DiscordWebhookClient>,
    options: AlertHubOptions,
    state: Mutex<WorkerState>,
    queue: Mutex<Queue>,
    /// Du nouveau dans la file, ou sa fermeture.
    changed: Notify,
    cancelled: CancellationToken,
    run: Mutex<Option<JoinHandle<()>>>,
}

#[derive(Default)]
struct Queue {
    embeds: VecDeque<Embed>,
    completed: bool,
}

struct WorkerState {
    name: String,
    url: DiscordWebhookUrl,
    rule: AlertRule,
    paused_until: Option<Instant>,
    status: AlertWebhookStatus,
}

impl Worker {
    fn start(hub: &Arc<Shared>, row: &AlertWebhookRow, url: &DiscordWebhookUrl, rule: AlertRule) -> Arc<Self> {
        let worker = Arc::new(Worker {
            id: row.id,
            client: Arc::clone(&hub.client),
            options: hub.options.clone(),
            state: Mutex::new(WorkerState {
                name: row.name.clone(),
                url: url.clone(),
                rule,
                paused_until: None,
                status: AlertWebhookStatus::default(),
            }),
            queue: Mutex::default(),
            changed: Notify::new(),
            cancelled: hub.abandoned.child_token(),
            run: Mutex::new(None),
        });
        let task = Arc::clone(&worker);
        *lock(&worker.run) = Some(tokio::spawn(async move {
            task.cancelled.run_until_cancelled(task.send_all()).await;
        }));
        worker
    }

    fn rule(&self) -> AlertRule {
        lock(&self.state).rule.clone()
    }

    fn status(&self) -> AlertWebhookStatus {
        let queued = lock(&self.queue).embeds.len();
        AlertWebhookStatus {
            queued,
            ..lock(&self.state).status.clone()
        }
    }

    fn update(&self, row: &AlertWebhookRow, url: &DiscordWebhookUrl, rule: AlertRule) {
        let mut state = lock(&self.state);
        state.rule = rule;
        state.name = row.name.clone();
        // Nouvelle adresse : la pause d'un refus portait sur l'ancienne.
        if state.url != *url {
            state.paused_until = None;
            state.url = url.clone();
        }
    }

    fn enqueue(&self, embed: Embed) {
        let mut queue = lock(&self.queue);
        if queue.completed {
            return;
        }
        let full = queue.embeds.len() >= self.options.queue_capacity;
        if full {
            queue.embeds.pop_front();
        }
        queue.embeds.push_back(embed);
        drop(queue);
        self.changed.notify_one();
        if full {
            self.note_abandon(1, "file pleine");
        }
    }

    fn complete(&self) {
        lock(&self.queue).completed = true;
        self.changed.notify_one();
    }

    fn cancel(&self) {
        self.complete();
        self.cancelled.cancel();
    }

    fn note_abandon(&self, messages: usize, reason: &str) {
        let name = {
            let mut state = lock(&self.state);
            state.status.abandoned += messages as u64;
            state.status.last_failure_utc = Some(DateTime::utc_now());
            state.status.last_failure = Some(reason.to_owned());
            state.name.clone()
        };
        tracing::warn!("Alertes : {messages} message(s) abandonné(s) pour le webhook « {name} » : {reason}");
    }

    /// Plusieurs embeds dans un message : moins de requetes dans une rafale, sous la limite de taille de Discord. `None` : file fermee et vide.
    async fn next_batch(&self) -> Option<Vec<Embed>> {
        loop {
            {
                let mut queue = lock(&self.queue);
                let mut batch: Vec<Embed> = Vec::new();
                let mut size = 0;
                while batch.len() < self.options.max_embeds_per_message
                    && let Some(next) = queue.embeds.front()
                    && (batch.is_empty() || size + next.size() <= message::MAX_MESSAGE_SIZE)
                {
                    size += next.size();
                    batch.extend(queue.embeds.pop_front());
                }
                if !batch.is_empty() {
                    return Some(batch);
                }
                if queue.completed {
                    return None;
                }
            }
            self.changed.notified().await;
        }
    }

    async fn send_all(&self) {
        while let Some(batch) = self.next_batch().await {
            self.send(&batch).await;
            sleep(self.options.min_spacing).await;
        }
    }

    async fn send(&self, batch: &[Embed]) {
        let o = &self.options;
        let json = message::payload(batch);
        let mut reason = "aucun essai".to_owned();
        for attempt in 1..=o.max_attempts {
            self.wait_pause().await;
            let url = lock(&self.state).url.clone();
            let result = self.client.send(&url, json.clone()).await;
            reason = result.reason;
            match result.outcome {
                DiscordSendOutcome::Sent => {
                    let mut state = lock(&self.state);
                    state.status.sent += batch.len() as u64;
                    state.status.last_success_utc = Some(DateTime::utc_now());
                    if let Some(quiet) = result.quiet_for {
                        state.paused_until = Some(Instant::now() + quiet);
                    }
                    return;
                }
                DiscordSendOutcome::Rejected => {
                    self.pause(&url, o.pause_after_rejection);
                    self.note_abandon(batch.len(), &reason);
                    return;
                }
                DiscordSendOutcome::RateLimited => {
                    let wait = result.retry_after.unwrap_or(Duration::from_secs(5));
                    self.pause(&url, wait);
                    if wait > o.max_hold_on_rate_limit {
                        self.note_abandon(batch.len(), &reason);
                        return;
                    }
                    // L'attente est celle de la pause, au tour suivant.
                }
                DiscordSendOutcome::Failed => {
                    let wait = o.backoff.get(attempt - 1).or(o.backoff.last());
                    if attempt < o.max_attempts
                        && let Some(wait) = wait
                    {
                        sleep(*wait).await;
                    }
                }
            }
        }
        self.note_abandon(batch.len(), &format!("après {} essais : {reason}", o.max_attempts));
    }

    /// Plus rien vers cette adresse pendant `wait`. L'administration a pu la changer pendant l'envoi : la pause ne porte pas sur la nouvelle.
    fn pause(&self, url: &DiscordWebhookUrl, wait: Duration) {
        let mut state = lock(&self.state);
        if state.url == *url {
            state.paused_until = Instant::now().checked_add(wait);
        }
    }

    async fn wait_pause(&self) {
        loop {
            let until = lock(&self.state).paused_until;
            let wait = until.map_or(Duration::ZERO, |until| until.saturating_duration_since(Instant::now()));
            if wait.is_zero() {
                return;
            }
            // Par petites tranches : une nouvelle adresse leve la pause d'un refus sans attendre sa fin.
            sleep(wait.min(Duration::from_secs(1))).await;
        }
    }
}
