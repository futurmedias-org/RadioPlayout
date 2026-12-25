use std::future::Future;
use std::net::{Ipv4Addr, SocketAddr};
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::FutureExt;
use indexmap::IndexMap;
use radio_automation::{Clock, SystemClock};
use radio_server_data::RadioDb;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::Instrument;

use super::icecast_status::{IcecastStatusMonitor, IcecastStatusSample, SourceMonitor};
use super::secours_model::{SecoursFactory, SecoursOptions, SecoursStationInfo};
use super::secours_reader::SecoursReader;
use super::secours_runtime::StreamSecoursFactory;
use super::secours_station::SecoursStation;
use crate::support::lock;

/// Le journal dit quelle station parle : « [CODE] » devant ses lignes, meme quand le secours n'en couvre qu'une.
fn station_span(code: &str) -> tracing::Span {
    tracing::error_span!("station", station = code)
}

/// Une lecture de la base jamais plus longue : la boucle reprend vite si la base s'est figee.
const READ_LIMIT: Duration = Duration::from_secs(5);
const REPORT_EVERY: Duration = Duration::from_secs(60);
/// Sans tour des decisions depuis ce delai, la boucle est figee.
const ALIVE_LIMIT: Duration = Duration::from_secs(30);

/// Le processus de secours (« radio-server secours », ADR-0051) : un [`SecoursStation`] par station couverte, deux boucles qui ne s'attendent pas. Boucle des lectures :
/// instantane toutes les secondes, stations toutes les 3 s, heures du log toutes les 30 s ; une base lente ou absente n'y coute qu'un avertissement, le dernier
/// instantane reste. Boucle des decisions : un tour par station au rythme du sondage d'Icecast. La base fournie est en lecture seule ([`RadioDb::read_only`]).
///
/// A creer dans un runtime tokio ; [`start`](Self::start), puis [`dispose`](Self::dispose) avant la fin du runtime.
pub struct SecoursService {
    core: Arc<Core>,
    loops: Mutex<Vec<JoinHandle<()>>>,
}

struct Core {
    reader: SecoursReader,
    options: Arc<SecoursOptions>,
    factory: Arc<dyn SecoursFactory>,
    monitor: Arc<dyn SourceMonitor>,
    clock: Arc<dyn Clock>,
    stations: Mutex<IndexMap<i32, Covered>>,
    stop: CancellationToken,
    beat: Mutex<Instant>,
    ready: AtomicBool,
}

#[derive(Clone)]
struct Covered {
    station: Arc<SecoursStation>,
    /// Un tour est en cours : la boucle n'en lance pas un second.
    busy: Arc<AtomicBool>,
}

/// Pourquoi une lecture n'a rien rendu.
enum Unread {
    Stopping,
    Failed(String),
}

impl SecoursService {
    pub fn new(read_only: &RadioDb, options: SecoursOptions) -> Self {
        let (options, clock): (_, Arc<dyn Clock>) = (Arc::new(options), Arc::new(SystemClock));
        let factory = Arc::new(StreamSecoursFactory::new(Arc::clone(&options), Arc::clone(&clock)));
        let monitor = Arc::new(IcecastStatusMonitor::new(options.poll_interval));
        Self::with(read_only, options, factory, monitor, clock)
    }

    pub fn with(
        read_only: &RadioDb,
        options: Arc<SecoursOptions>,
        factory: Arc<dyn SecoursFactory>,
        monitor: Arc<dyn SourceMonitor>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        SecoursService {
            core: Arc::new(Core {
                reader: SecoursReader::new(read_only),
                options,
                factory,
                monitor,
                clock,
                stations: Mutex::default(),
                stop: CancellationToken::new(),
                beat: Mutex::new(Instant::now()),
                ready: AtomicBool::new(false),
            }),
            loops: Mutex::default(),
        }
    }

    pub fn stations(&self) -> Vec<Arc<SecoursStation>> {
        self.core.covered().into_iter().map(|c| c.station).collect()
    }

    /// Faux tant que la base n'a jamais repondu : un pod neuf sans instantane ne remplace pas l'ancien (sonde /healthz/ready).
    pub fn is_ready(&self) -> bool {
        self.core.is_ready()
    }

    /// Vrai tant que la boucle des decisions tourne (sonde /healthz/live). Une base absente ne compte pas : le secours sert justement a ce moment-la.
    pub fn is_alive(&self) -> bool {
        self.core.is_alive()
    }

    /// Un second appel ne fait rien.
    pub fn start(&self) {
        let mut loops = lock(&self.loops);
        if loops.is_empty() && !self.core.stop.is_cancelled() {
            *lock(&self.core.beat) = Instant::now();
            loops.push(tokio::spawn(Arc::clone(&self.core).read_loop()));
            loops.push(tokio::spawn(Arc::clone(&self.core).tick_loop()));
        }
    }

    /// Attend la fin des tours en cours, puis arrete les stations.
    pub async fn dispose(&self) {
        self.core.stop.cancel();
        let loops = std::mem::take(&mut *lock(&self.loops));
        for task in loops {
            if let Err(error) = task.await {
                tracing::warn!("Secours : arret : {error}");
            }
        }
        let stations = std::mem::take(&mut *lock(&self.core.stations));
        for covered in stations.into_values() {
            let station = covered.station;
            station.dispose().instrument(station_span(&station.info().code)).await;
        }
    }
}

impl Drop for SecoursService {
    fn drop(&mut self) {
        self.core.stop.cancel();
    }
}

impl Core {
    fn covered(&self) -> Vec<Covered> {
        lock(&self.stations).values().cloned().collect()
    }

    fn is_ready(&self) -> bool {
        self.ready.load(Ordering::Acquire)
    }

    fn is_alive(&self) -> bool {
        lock(&self.beat).elapsed() < ALIVE_LIMIT
    }

    /// Faux : le service s'arrete.
    async fn pause(&self, time: Duration) -> bool {
        self.stop.run_until_cancelled(tokio::time::sleep(time)).await.is_some()
    }

    // ------------------------------------------------------------------ lectures

    async fn read_loop(self: Arc<Self>) {
        let (mut next_stations, mut next_plan) = (Instant::now(), Instant::now());
        let mut next_report = Instant::now() + REPORT_EVERY;
        let mut last_error: Option<String> = None;
        loop {
            // Une panique sur une station ne prive pas les autres de leur instantane pour toujours.
            let turn = AssertUnwindSafe(self.read(&mut next_stations, &mut next_plan)).catch_unwind();
            match turn.await.unwrap_or_else(|_| Err(Unread::Failed("lecture interrompue".to_owned()))) {
                Ok(()) => {
                    self.ready.store(true, Ordering::Release);
                    if last_error.take().is_some() {
                        tracing::info!("Secours : base de nouveau lisible");
                    }
                }
                Err(Unread::Stopping) => return,
                Err(Unread::Failed(error)) => {
                    // Base absente ou schema plus ancien que cette image (migration pas encore passee) : on garde le dernier instantane, et on le dit une fois.
                    if last_error.as_ref() != Some(&error) {
                        tracing::warn!("Secours : base illisible, dernier instantane garde : {error}");
                    }
                    last_error = Some(error);
                }
            }
            if Instant::now() >= next_report {
                next_report = Instant::now() + REPORT_EVERY;
                self.report();
            }
            if !self.pause(self.options.snapshot_interval).await {
                return;
            }
        }
    }

    async fn read(self: &Arc<Self>, next_stations: &mut Instant, next_plan: &mut Instant) -> Result<(), Unread> {
        let now = Instant::now();
        if now >= *next_stations {
            *next_stations = now + self.options.stations_interval;
            self.refresh_stations().await?;
        }
        let plan_due = now >= *next_plan;
        if plan_due {
            *next_plan = now + self.options.plan_interval;
        }
        for Covered { station, .. } in self.covered() {
            self.read_live(&station).await?;
            if plan_due {
                self.read_plan(&station).await?;
            }
        }
        Ok(())
    }

    async fn read_live(&self, station: &SecoursStation) -> Result<(), Unread> {
        let live = self.reader.read_live(station.info().id, self.clock.utc_now());
        station.update_live(Arc::new(self.bounded(live).await?));
        Ok(())
    }

    async fn read_plan(&self, station: &SecoursStation) -> Result<(), Unread> {
        let plan = self.reader.read_plan(station.info(), self.clock.utc_now(), self.options.log_hours);
        station.update_plan(Arc::new(self.bounded(plan).await?));
        Ok(())
    }

    async fn bounded<T, E: ToString>(&self, read: impl Future<Output = Result<T, E>>) -> Result<T, Unread> {
        match self.stop.run_until_cancelled(tokio::time::timeout(READ_LIMIT, read)).await {
            None => Err(Unread::Stopping),
            Some(Err(_)) => Err(Unread::Failed("A task was canceled.".to_owned())),
            Some(Ok(Err(error))) => Err(Unread::Failed(error.to_string())),
            Some(Ok(Ok(value))) => Ok(value),
        }
    }

    async fn refresh_stations(self: &Arc<Self>) -> Result<(), Unread> {
        let codes = self.options.station_codes.as_deref();
        let infos = self.bounded(self.reader.read_stations(codes)).await?;
        let gone: Vec<Covered> = {
            let mut stations = lock(&self.stations);
            let is_gone = |id: &i32| !infos.iter().any(|info| info.id == *id);
            let ids: Vec<i32> = stations.keys().copied().filter(is_gone).collect();
            ids.iter().filter_map(|id| stations.shift_remove(id)).collect()
        };
        for Covered { station, .. } in gone {
            tracing::info!("Secours {} : station desactivee ou retiree, secours arrete", station.info().code);
            station.dispose().instrument(station_span(&station.info().code)).await;
        }
        for info in infos {
            if lock(&self.stations).contains_key(&info.id) {
                continue;
            }
            let (id, code) = (info.id, info.code.clone());
            let station = Arc::new(self.station(info));
            self.read_live(&station).await?;
            self.read_plan(&station).await?;
            let busy = Arc::new(AtomicBool::new(false));
            lock(&self.stations).insert(id, Covered { station, busy });
            tracing::info!("Secours {code} : station couverte");
        }
        Ok(())
    }

    fn station(&self, info: SecoursStationInfo) -> SecoursStation {
        let (reader, clock, id) = (self.reader.clone(), Arc::clone(&self.clock), info.id);
        let refresh = Arc::new(move || {
            let (reader, now) = (reader.clone(), clock.utc_now());
            async move { Ok(reader.read_live(id, now).await?) }.boxed()
        });
        SecoursStation::new(
            info,
            Arc::clone(&self.options),
            Arc::clone(&self.factory),
            Arc::clone(&self.clock),
            Some(refresh),
        )
    }

    fn report(&self) {
        for Covered { station, .. } in self.covered() {
            let encoder = station
                .output_status()
                .map_or_else(|| "aucun".to_owned(), |status| status.state.to_string());
            let relays: String = station
                .relay_statuses()
                .iter()
                .map(|r| format!(", relais {} {}", r.name, r.state))
                .collect();
            tracing::info!("Secours {} : {}, encodeur {encoder}{relays}", station.info().code, station.state());
        }
    }

    // ------------------------------------------------------------------ decisions

    async fn tick_loop(self: Arc<Self>) {
        // Un peu plus vite que le sondage : un releve neuf est vu tout de suite.
        let period = (self.options.poll_interval / 5).max(Duration::from_millis(10));
        loop {
            *lock(&self.beat) = Instant::now();
            for Covered { station, busy } in self.covered() {
                if busy.swap(true, Ordering::AcqRel) {
                    continue; // son tour precedent tourne encore : aucune station n'attend une autre
                }
                // Pas encore de sortie locale connue : le tour la cherche dans l'instantane ; rien d'autre ne se decide sans releve.
                let sample = match station.primary() {
                    Some(primary) => self.monitor.latest(&primary.host, primary.port),
                    None => IcecastStatusSample::unreachable(self.clock.utc_now(), Some("pas de sortie locale")),
                };
                tokio::spawn(async move {
                    let turn = station.tick(&sample).instrument(station_span(&station.info().code));
                    match AssertUnwindSafe(turn).catch_unwind().await {
                        Ok(Ok(())) => {}
                        Ok(Err(error)) => tracing::error!("Secours {} : tour en echec : {error}", station.info().code),
                        Err(_) => tracing::error!("Secours {} : tour en echec", station.info().code),
                    }
                    busy.store(false, Ordering::Release);
                });
            }
            if !self.pause(period).await {
                return;
            }
        }
    }
}

/// Sondes du pod de secours : /healthz/live et /healthz/ready, rien d'autre (HTTP/1.0 minimal, pas de serveur web dans ce processus). Fermees avec cet objet.
pub struct SecoursHealthEndpoint {
    port: u16,
    stop: CancellationToken,
}

impl SecoursHealthEndpoint {
    /// Dans un runtime tokio. Port 0 : un port libre.
    pub async fn open(port: u16, service: &SecoursService) -> std::io::Result<Self> {
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, port))).await?;
        let port = listener.local_addr()?.port();
        let (stop, core) = (CancellationToken::new(), Arc::clone(&service.core));
        let stopped = stop.clone();
        tokio::spawn(async move {
            let accept = async {
                loop {
                    match listener.accept().await {
                        Ok((client, _)) => {
                            let core = Arc::clone(&core);
                            tokio::spawn(async move { tokio::time::timeout(Duration::from_secs(2), serve(client, &core)).await });
                        }
                        // Trop de fichiers ouverts, client deja parti : la sonde suivante doit encore trouver le port.
                        Err(error) => {
                            tracing::debug!("Sonde du secours : {error}");
                            tokio::time::sleep(Duration::from_millis(100)).await;
                        }
                    }
                }
            };
            stopped.run_until_cancelled(accept).await;
        });
        Ok(SecoursHealthEndpoint { port, stop })
    }

    pub fn port(&self) -> u16 {
        self.port
    }
}

impl Drop for SecoursHealthEndpoint {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

async fn serve(mut client: TcpStream, core: &Core) -> std::io::Result<()> {
    let mut buffer = [0; 1024];
    let read = client.read(&mut buffer).await?;
    let request = String::from_utf8_lossy(&buffer[..read]);
    let first = request.split('\n').next().unwrap_or_default();
    let (status, body) = match first.split(' ').nth(1).unwrap_or_default() {
        "/healthz/live" if core.is_alive() => ("200 OK", "ok"),
        "/healthz/live" => ("503 Service Unavailable", "boucle figee"),
        "/healthz/ready" if core.is_ready() => ("200 OK", "ok"),
        "/healthz/ready" => ("503 Service Unavailable", "base jamais lue"),
        _ => ("404 Not Found", "introuvable"),
    };
    let length = body.len();
    let answer = format!("HTTP/1.0 {status}\r\nContent-Type: text/plain\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}");
    client.write_all(answer.as_bytes()).await?;
    client.shutdown().await
}
