//! Porte de `Airchecks/AircheckArchiveService.cs`.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{Days, NaiveDate, TimeDelta};
use radio_contracts::text::{cmp_ordinal, eq_ignore_case};
use radio_contracts::time::span_ticks;
use radio_contracts::{DateTime, DateTimeKind};
use radio_server_data::{AircheckArchiveRow, DbError, RadioDb, Tracked, params};
use radio_server_encoders::{AircheckCatalog, AircheckLocalHour, RemoteSizes, UtcNow, same_path};
use reqwest::Client;
use tokio::io::AsyncRead;
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::s3_object_store::{LocalFingerprint, S3Body, SendError, UploadLimiter};
use super::{AircheckS3Settings, AircheckS3SettingsStore, AircheckStoreError, AircheckStoreFailure, S3ObjectInfo, S3ObjectStore};
use crate::error::db_error_name;
use crate::security::ServerSecretBox;
use crate::support::{lock, modified_utc};

/// Reglages de l'[`AircheckArchiveService`] ; les valeurs par defaut sont celles de la production, les tests les raccourcissent.
#[derive(Clone)]
pub struct AircheckArchiveOptions {
    /// Relecture des reglages en base (ceux changes par un autre processus ; tout de suite apres une modification dans ce processus).
    pub reload_every: TimeDelta,
    /// Tour de balayage du disque, cale sur les multiples de cette duree : un multiple tombe juste apres chaque heure ronde, dans tous les fuseaux.
    pub scan_every: TimeDelta,
    /// Ecart entre ce multiple et le balayage : le fichier de l'heure a eu le temps de se fermer (vidange de FFmpeg, 3 s au plus).
    pub scan_delay: TimeDelta,
    /// Un fichier plus recent que cela n'est jamais pris, meme s'il ne semble plus etre celui de l'heure.
    pub quiet_after_write: TimeDelta,
    /// Purge distante et inventaire du bucket.
    pub purge_every: TimeDelta,
    /// Premier inventaire apres le demarrage ou un changement de bucket : le temps de corriger une erreur.
    pub first_purge_delay: TimeDelta,
    /// Retard a partir duquel une panne devient un incident, une alerte, une metrique.
    pub late_after: TimeDelta,
    /// Sous cet espace libre, avec des fichiers en attente, on previent : le logger s'arrete de lui-meme sous 2 Go.
    pub low_disk_bytes: i64,
    /// Attente apres un echec du service : les essais suivants s'espacent, jusqu'au dernier palier.
    pub backoff: Vec<TimeDelta>,
    /// Un envoi en parties abandonne plus vieux que cela est rendu au service.
    pub abort_uploads_older_than: TimeDelta,
    /// A l'arret du serveur : ce qu'on laisse a l'envoi en cours pour se terminer proprement. L'arret de l'antenne n'attend jamais plus.
    pub stop_wait: Duration,
    pub utc_now: UtcNow,
    /// Tests : joindre un faux service sous une adresse quelconque.
    pub http: Option<Client>,
}

impl Default for AircheckArchiveOptions {
    fn default() -> Self {
        AircheckArchiveOptions {
            reload_every: TimeDelta::seconds(30),
            scan_every: TimeDelta::minutes(5),
            scan_delay: TimeDelta::seconds(30),
            quiet_after_write: TimeDelta::seconds(20),
            purge_every: TimeDelta::hours(6),
            first_purge_delay: TimeDelta::minutes(1),
            late_after: TimeDelta::hours(2),
            low_disk_bytes: 5 * 1024 * 1024 * 1024,
            backoff: [1, 2, 5, 10, 15].map(TimeDelta::minutes).to_vec(),
            abort_uploads_older_than: TimeDelta::hours(24),
            stop_wait: Duration::from_secs(3),
            utc_now: Arc::new(DateTime::utc_now),
            http: None,
        }
    }
}

/// Duree de conservation du logger, en jours, lue a chaque tour.
pub type RetentionDays = Arc<dyn Fn() -> i32 + Send + Sync>;
/// Ecrit un incident du logger ; ne bloque pas.
pub type IncidentWriter = Arc<dyn Fn(&str) + Send + Sync>;

/// Ce que le service a besoin de savoir d'une station a l'antenne ici.
#[derive(Clone)]
pub struct ArchiveStation {
    pub code: String,
    pub catalog: Arc<AircheckCatalog>,
    /// `None` : pas de logger (--no-logger) ; ses piges se lisent, mais rien n'est envoye ni efface.
    pub retention_days: Option<RetentionDays>,
    pub incident: Option<IncidentWriter>,
}

/// Etat du stockage S3 pour une station, vu de ce processus : page d'administration, alertes, export Prometheus. Jamais de secret, jamais de chemin de
/// bucket dans `problem`.
#[derive(Debug, Clone, PartialEq)]
pub struct AircheckArchiveStatus {
    pub station_code: String,
    pub active: bool,
    pub uploads: bool,
    pub pending_files: i32,
    pub pending_bytes: i64,
    pub oldest_pending_utc: Option<DateTime>,
    pub last_upload_utc: Option<DateTime>,
    pub last_upload_file: Option<String>,
    pub last_error_utc: Option<DateTime>,
    pub last_error: Option<String>,
    pub free_bytes: i64,
    pub remote_hours: i32,
    pub remote_bytes: i64,
    pub missing_hours: i32,
    pub late: bool,
    pub low_disk: bool,
    pub problem: Option<String>,
    pub uploaded_files: i64,
    pub uploaded_bytes: i64,
    pub failures: i64,
    pub retry_at_utc: Option<DateTime>,
}

/// Une pige distante a relayer : taille exacte, date du fichier d'origine, corps lu a la demande a partir de n'importe quelle position. L'API lui donne
/// exactement le traitement d'un fichier local (206, 416, If-Range) : le poste ne voit aucune difference et ne parle jamais au bucket.
pub struct AircheckRemoteRead {
    pub size_bytes: i64,
    pub last_write_utc: Option<DateTime>,
    store: S3ObjectStore,
    key: String,
}

impl AircheckRemoteRead {
    /// Les octets a partir de `offset`, jusqu'a la fin ; rien au-dela.
    pub async fn read_from(&self, offset: i64) -> Result<Box<dyn AsyncRead + Send + Unpin>, AircheckStoreError> {
        if offset >= self.size_bytes {
            return Ok(Box::new(tokio::io::empty()));
        }
        let body: S3Body = self.store.open_read(&self.key, offset).await?;
        Ok(Box::new(body))
    }
}

/// Heures connues en base et leur taille : page d'administration quand les reglages ont ete retires. Aucun etat de ce processus n'est necessaire.
pub async fn known_hours(db: &RadioDb) -> Result<(i32, i64), DbError> {
    let mut db = db.context();
    let sizes: Vec<i64> = db
        .rows(
            "SELECT `SizeBytes` FROM `AircheckArchive` WHERE `MissingSinceUtc` IS NULL",
            &params![],
        )
        .await?;
    Ok((sizes.len() as i32, sizes.iter().sum()))
}

type HourKey = (NaiveDate, i32);

#[derive(Debug, Clone)]
struct ArchivedHour {
    size_bytes: i64,
    etag: Option<String>,
    sha256: Option<String>,
    source_last_write_utc: Option<DateTime>,
    verified_at_utc: Option<DateTime>,
    local_deleted_at_utc: Option<DateTime>,
    missing_since_utc: Option<DateTime>,
}

fn close(a: DateTime, b: DateTime) -> bool {
    (a - b).abs() < TimeDelta::seconds(1)
}

impl ArchivedHour {
    fn from_row(row: AircheckArchiveRow) -> (HourKey, Self) {
        let hour = ArchivedHour {
            size_bytes: row.size_bytes,
            etag: row.e_tag,
            sha256: row.sha256,
            source_last_write_utc: row.source_last_write_utc,
            verified_at_utc: row.verified_at_utc,
            local_deleted_at_utc: row.local_deleted_at_utc,
            missing_since_utc: row.missing_since_utc,
        };
        ((row.local_date, row.hour), hour)
    }

    fn is_verified_copy_of(&self, local: &AircheckLocalHour) -> bool {
        self.verified_at_utc.is_some()
            && self.missing_since_utc.is_none()
            && self.size_bytes == local.size_bytes
            && self
                .source_last_write_utc
                .is_some_and(|written| close(written, local.last_write_utc))
    }
}

struct FileFailure {
    count: usize,
    first_utc: DateTime,
    next_utc: DateTime,
}

struct Station {
    handle: ArchiveStation,
    state: Mutex<StationState>,
}

#[derive(Default)]
struct StationState {
    index: HashMap<HourKey, ArchivedHour>,
    index_loaded: bool,
    visible: RemoteSizes,
    file_failures: HashMap<PathBuf, FileFailure>,
    queue: VecDeque<AircheckLocalHour>,
    pending: usize,
    pending_bytes: i64,
    oldest_pending_utc: Option<DateTime>,
    last_upload_utc: Option<DateTime>,
    last_upload_file: Option<String>,
    last_error_utc: Option<DateTime>,
    last_error: Option<String>,
    /// Echec du dernier inventaire ou de la derniere purge : a part, un envoi qui reussit n'en dit rien.
    purge_error: Option<String>,
    free_bytes: Option<i64>,
    late: bool,
    low_disk: bool,
    problem: Option<String>,
    reported_missing: usize,
    uploaded_files: i64,
    uploaded_bytes: i64,
    failures: i64,
}

impl StationState {
    fn set_index(&mut self, index: HashMap<HourKey, ArchivedHour>) {
        let present = index.iter().filter(|(_, h)| h.missing_since_utc.is_none());
        self.visible = Arc::new(present.map(|(key, h)| (*key, h.size_bytes)).collect());
        self.index = index;
    }

    fn missing(&self) -> usize {
        self.index.values().filter(|h| h.missing_since_utc.is_some()).count()
    }

    fn clear_error(&mut self) {
        self.last_error = None;
        self.last_error_utc = None;
    }
}

impl Station {
    fn local_date(&self, utc: DateTime) -> NaiveDate {
        self.handle.catalog.local_date(utc)
    }

    /// Ce que le logger garde encore : un jour plus ancien va etre efface.
    fn oldest_kept(&self, now: DateTime, retention_days: i32) -> NaiveDate {
        let today = self.local_date(now);
        let days = Days::new(u64::from(retention_days.unsigned_abs()));
        let limit = if retention_days >= 0 {
            today.checked_sub_days(days)
        } else {
            today.checked_add_days(days)
        };
        limit.unwrap_or(today)
    }

    async fn local_hours(&self) -> io::Result<Vec<AircheckLocalHour>> {
        let catalog = self.handle.catalog.clone();
        tokio::task::spawn_blocking(move || catalog.local_hours())
            .await
            .map_err(io::Error::other)?
    }

    fn known(&self, hour: &AircheckLocalHour) -> Option<ArchivedHour> {
        lock(&self.state).index.get(&(hour.date, hour.hour)).cloned()
    }
}

/// Le serveur s'arrete : le tour en cours est abandonne.
struct Stopped;

/// Ce que les autres taches lisent de la boucle.
#[derive(Default)]
struct Shared {
    /// Dans l'ordre d'arrivee ; un code n'y est qu'une fois, sans tenir compte de la casse.
    stations: Vec<Arc<Station>>,
    settings: Option<AircheckS3Settings>,
    store: Option<S3ObjectStore>,
    secret_problem: Option<String>,
    client_problem: Option<String>,
    active: bool,
    retry_at_utc: Option<DateTime>,
    /// Arrete l'envoi en cours quand les reglages changent.
    transfer: CancellationToken,
    logged_causes: HashSet<String>,
    logged_purge_causes: HashSet<String>,
}

/// Ce que la boucle est seule a connaitre.
#[derive(Default)]
struct Round {
    connection_key: Option<String>,
    location_key: Option<String>,
    activated_utc: Option<DateTime>,
    next_reload_utc: Option<DateTime>,
    next_scan_utc: Option<DateTime>,
    next_purge_utc: Option<DateTime>,
    consecutive_failures: usize,
    succeeded: usize,
    failed: bool,
    settings_unreadable: bool,
    index_unreadable: bool,
}

/// Une echeance jamais fixee est deja passee.
fn due(at: Option<DateTime>, now: DateTime) -> bool {
    at.is_none_or(|at| now >= at)
}

struct Inner {
    db: RadioDb,
    settings_store: AircheckS3SettingsStore,
    options: AircheckArchiveOptions,
    limiter: Arc<UploadLimiter>,
    wake: Notify,
    refresh: AtomicBool,
    stop: CancellationToken,
    shared: Mutex<Shared>,
    round: tokio::sync::Mutex<Round>,
}

/// Stockage S3 des piges (ADR-0057) : une tache de fond par processus, a cote de l'antenne, jamais dedans. Elle regarde les dossiers du logger sans lui
/// parler : rien n'a ete ajoute au logger, a sa pompe ni a sa rotation, un service S3 lent ou coupe ne peut donc rien leur faire. Un seul envoi a la
/// fois, a debit plafonne, le plus ancien d'abord, chacun son tour entre les stations.
///
/// Un fichier local n'est efface que si sa copie a ete verifiee (taille et empreinte), que la duree de conservation est passee, et qu'un dernier HEAD
/// trouve encore l'objet tel qu'on l'a verifie. Au moindre doute, on garde. La purge distante applique la retention du logger, aux seules cles de forme
/// reconnue sous le prefixe de la station.
///
/// [`dispose`](Self::dispose) l'arrete ; sans cet appel, la tache de fond continue.
pub struct AircheckArchiveService {
    inner: Arc<Inner>,
    task: Mutex<Option<JoinHandle<()>>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SendOutcome {
    Sent,
    Skipped,
    FileFailed,
    Blocked,
}

impl AircheckArchiveService {
    pub fn new(db: &RadioDb, secrets: Option<Arc<ServerSecretBox>>, options: AircheckArchiveOptions) -> Self {
        let inner = Inner {
            db: db.clone(),
            settings_store: AircheckS3SettingsStore::new(db, secrets),
            options,
            limiter: Arc::new(UploadLimiter::new(2_000_000)),
            wake: Notify::new(),
            refresh: AtomicBool::new(false),
            stop: CancellationToken::new(),
            shared: Mutex::default(),
            round: tokio::sync::Mutex::default(),
        };
        AircheckArchiveService {
            inner: Arc::new(inner),
            task: Mutex::default(),
        }
    }

    /// Lance la tache de fond (une seule fois).
    pub fn start(&self) {
        let mut task = lock(&self.task);
        if task.is_none() && !self.inner.stop.is_cancelled() {
            *task = Some(tokio::spawn(self.inner.clone().run()));
        }
    }

    /// Une station deja presente sous ce code est remplacee.
    pub fn attach(&self, station: ArchiveStation) {
        let added = Arc::new(Station {
            handle: station,
            state: Mutex::default(),
        });
        {
            let mut shared = lock(&self.inner.shared);
            let same = |s: &Arc<Station>| eq_ignore_case(&s.handle.code, &added.handle.code);
            match shared.stations.iter().position(same) {
                Some(at) => shared.stations[at] = added,
                None => shared.stations.push(added),
            }
        }
        self.inner.wake.notify_one();
    }

    pub fn detach(&self, code: &str) {
        lock(&self.inner.shared).stations.retain(|s| !eq_ignore_case(&s.handle.code, code));
    }

    /// Relit les reglages tout de suite : modification depuis l'administration de ce processus. Un envoi en cours s'arrete, il reprendra sous les
    /// nouveaux reglages.
    pub fn refresh(&self) {
        self.inner.refresh.store(true, Ordering::Release);
        lock(&self.inner.shared).transfer.cancel();
        self.inner.wake.notify_one();
    }

    fn station(&self, code: &str) -> Option<Arc<Station>> {
        let shared = lock(&self.inner.shared);
        shared.stations.iter().find(|s| eq_ignore_case(&s.handle.code, code)).cloned()
    }

    /// Heures listables pour le catalogue, en memoire ; `None` sans emplacement configure : si les reglages sont retires, ces heures ne sont plus
    /// accessibles (la page le dit).
    pub fn visible_hours(&self, code: &str) -> Option<RemoteSizes> {
        if !lock(&self.inner.shared)
            .settings
            .as_ref()
            .is_some_and(AircheckS3Settings::has_location)
        {
            return None;
        }
        let station = self.station(code)?;
        let visible = lock(&station.state).visible.clone();
        Some(visible)
    }

    pub fn status_of(&self, code: &str) -> Option<AircheckArchiveStatus> {
        self.station(code).map(|s| self.inner.describe(&s))
    }

    pub fn statuses(&self) -> Vec<AircheckArchiveStatus> {
        let mut statuses: Vec<_> = self.inner.stations().iter().map(|s| self.inner.describe(s)).collect();
        statuses.sort_by(|a, b| cmp_ordinal(&a.station_code, &b.station_code));
        statuses
    }

    /// Ouvre une pige distante pour la relayer. `None` : objet absent. Le corps n'est lu qu'a la demande.
    pub async fn open_remote(&self, code: &str, date: NaiveDate, hour: i32) -> Result<Option<AircheckRemoteRead>, AircheckStoreError> {
        let Some(station) = self.station(code) else { return Ok(None) };
        let (key, store) = {
            let shared = lock(&self.inner.shared);
            let Some(settings) = &shared.settings else { return Ok(None) };
            let Some(store) = &shared.store else {
                return Err(shared.no_store("Clé d'accès ou clé secrète manquante dans les réglages du stockage S3."));
            };
            let handle = &station.handle;
            (
                settings.key_for(&handle.code, date, &handle.catalog.stem_for(date, hour), handle.catalog.extension()),
                store.clone(),
            )
        };
        let Some(head) = store.head(&key).await? else { return Ok(None) };
        let known = lock(&station.state).index.get(&(date, hour)).and_then(|h| h.source_last_write_utc);
        Ok(Some(AircheckRemoteRead {
            size_bytes: head.size_bytes,
            last_write_utc: known.or(head.last_modified_utc),
            store,
            key,
        }))
    }

    /// Un tour complet, sans attendre : `force` ignore les echeances, `purge` demande l'inventaire.
    #[cfg(feature = "testing")]
    pub async fn cycle(&self, force: bool, purge: bool) {
        _ = self.inner.cycle(force, purge).await;
    }

    /// Arrete la tache de fond, sans attendre plus que [`AircheckArchiveOptions::stop_wait`].
    pub async fn dispose(&self) {
        self.inner.stop.cancel();
        let task = lock(&self.task).take();
        let store = lock(&self.inner.shared).store.take();
        let finish = async {
            if let Some(task) = task {
                // Une tache qui a panique est finie aussi.
                _ = task.await;
            }
            if let Some(store) = store {
                store.settled().await;
            }
        };
        _ = tokio::time::timeout(self.inner.options.stop_wait, finish).await;
    }
}

impl Shared {
    fn no_store(&self, otherwise: &str) -> AircheckStoreError {
        let reason = self
            .secret_problem
            .as_deref()
            .or(self.client_problem.as_deref())
            .unwrap_or(otherwise);
        AircheckStoreError::new(AircheckStoreFailure::Denied, reason, "cles")
    }
}

/// Nature d'une erreur du disque (`ex.GetType().Name`).
fn io_error_name(error: &io::Error) -> &'static str {
    match error.kind() {
        io::ErrorKind::NotFound => "DirectoryNotFoundException",
        io::ErrorKind::PermissionDenied => "UnauthorizedAccessException",
        _ => "IOException",
    }
}

impl Inner {
    fn now(&self) -> DateTime {
        (self.options.utc_now)()
    }

    fn stations(&self) -> Vec<Arc<Station>> {
        lock(&self.shared).stations.clone()
    }

    fn describe(&self, station: &Station) -> AircheckArchiveStatus {
        let shared = lock(&self.shared);
        let st = lock(&station.state);
        let error = st
            .last_error
            .as_ref()
            .or(st.purge_error.as_ref())
            .or(shared.secret_problem.as_ref());
        AircheckArchiveStatus {
            station_code: station.handle.code.clone(),
            active: shared.active,
            uploads: station.handle.retention_days.is_some(),
            pending_files: st.pending as i32,
            pending_bytes: st.pending_bytes,
            oldest_pending_utc: st.oldest_pending_utc,
            last_upload_utc: st.last_upload_utc,
            last_upload_file: st.last_upload_file.clone(),
            last_error_utc: st.last_error_utc,
            last_error: error.cloned(),
            free_bytes: st.free_bytes.unwrap_or(-1),
            remote_hours: st.visible.len() as i32,
            remote_bytes: st.visible.values().sum(),
            missing_hours: st.missing() as i32,
            late: st.late,
            low_disk: st.low_disk,
            problem: st.problem.clone(),
            uploaded_files: st.uploaded_files,
            uploaded_bytes: st.uploaded_bytes,
            failures: st.failures,
            retry_at_utc: shared.retry_at_utc.filter(|at| *at > self.now()),
        }
    }

    /// Une attente que l'arret du serveur interrompt.
    async fn unless_stopped<T>(&self, act: impl Future<Output = T>) -> Result<T, Stopped> {
        tokio::select! {
            biased;
            () = self.stop.cancelled() => Err(Stopped),
            done = act => Ok(done),
        }
    }

    // ------------------------------------------------------------------ boucle

    async fn run(self: Arc<Self>) {
        while self.cycle(false, false).await.is_ok() {
            let now = self.now();
            let later = now + self.options.reload_every;
            let wake = {
                let round = self.round.lock().await;
                let retry = lock(&self.shared).retry_at_utc;
                let next = [round.next_scan_utc, retry, round.next_purge_utc].into_iter().flatten();
                next.filter(|at| *at > now).fold(later, DateTime::min)
            };
            let delay = (wake - now).to_std().unwrap_or_default().max(Duration::from_millis(50));
            tokio::select! {
                biased;
                () = self.stop.cancelled() => return,
                () = self.wake.notified() => {}
                () = tokio::time::sleep(delay) => {}
            }
        }
    }

    /// Un tour complet, sans attendre : reglages, index, balayage, envois, conservation locale, inventaire et purge distante. `force` ignore les
    /// echeances (tests).
    async fn cycle(&self, force: bool, purge: bool) -> Result<(), Stopped> {
        let mut round = self.round.lock().await;
        let round = &mut *round;
        self.unless_stopped(self.reload(round, force || self.refresh.load(Ordering::Acquire)))
            .await?;
        let stations = self.stations();
        for station in &stations {
            self.unless_stopped(self.ensure_index(round, station)).await?;
        }
        let now = self.now();
        let (active, retry_at) = {
            let shared = lock(&self.shared);
            (shared.active, shared.retry_at_utc)
        };
        if active {
            // Apres une panne, le nouvel essai n'attend pas le balayage suivant.
            let retry_due = retry_at.is_some_and(|at| now >= at);
            if force || retry_due || due(round.next_scan_utc, now) {
                for station in &stations {
                    self.scan(station, now).await;
                }
                if due(round.next_scan_utc, now) {
                    round.next_scan_utc = Some(self.next_scan(now));
                }
                if force || due(retry_at, now) {
                    self.send_round(round, &stations).await?;
                }
            }
            if purge || (due(round.next_purge_utc, now) && due(lock(&self.shared).retry_at_utc, now)) {
                self.purge(round, &stations).await?;
            }
        }
        for station in &stations {
            self.evaluate(round, station, self.now());
        }
        Ok(())
    }

    async fn send_round(&self, round: &mut Round, stations: &[Arc<Station>]) -> Result<(), Stopped> {
        let (settings, store) = {
            let shared = lock(&self.shared);
            (shared.settings.clone(), shared.store.clone())
        };
        let (Some(settings), Some(store)) = (settings, store) else {
            let missing = lock(&self.shared).no_store("Clé d'accès ou clé secrète manquante : rien ne peut partir.");
            self.note_failure(round, &missing, stations);
            return Ok(());
        };
        round.succeeded = 0;
        round.failed = false;
        let connection = round.connection_key.clone();
        let completed = self.send_queues(round, stations).await?;
        if completed && round.connection_key == connection {
            self.expire_local(round, stations, &settings, &store).await?;
        }
        // Un tour qui n'a rien eu a demander au service ne prouve rien : la panne n'est finie qu'apres une reponse.
        if completed && round.succeeded > 0 && !round.failed {
            self.note_healthy(round);
        }
        // Plus rien a reessayer : retour au rythme du balayage.
        if completed && !round.failed {
            lock(&self.shared).retry_at_utc = None;
        }
        for station in stations {
            self.scan(station, self.now()).await;
        }
        Ok(())
    }

    fn next_scan(&self, now: DateTime) -> DateTime {
        let period = span_ticks(self.options.scan_every).max(1);
        DateTime::from_ticks((now.ticks() / period + 1) * period, DateTimeKind::Utc) + self.options.scan_delay
    }

    async fn reload(&self, round: &mut Round, force: bool) {
        let now = self.now();
        if !force && !due(round.next_reload_utc, now) {
            return;
        }
        round.next_reload_utc = Some(now + self.options.reload_every);
        // Avant la lecture : une modification faite pendant celle-ci demandera un autre tour.
        self.refresh.store(false, Ordering::Release);
        {
            let mut shared = lock(&self.shared);
            if shared.transfer.is_cancelled() {
                shared.transfer = CancellationToken::new();
            }
        }
        let loaded = match self.settings_store.load().await {
            Ok(loaded) => loaded,
            Err(error) => {
                // Base coupee : les reglages connus continuent de servir, l'antenne n'en sait rien.
                if !round.settings_unreadable {
                    tracing::warn!(
                        "Piges S3 : réglages illisibles ({}) ; on garde ceux déjà connus",
                        db_error_name(&error)
                    );
                }
                round.settings_unreadable = true;
                return;
            }
        };
        round.settings_unreadable = false;
        let settings = loaded.settings;
        lock(&self.shared).secret_problem = loaded.secret_problem;
        let usable = settings.as_ref().filter(|s| s.has_location() && s.has_credentials());
        let connection = usable.map(AircheckS3Settings::connection_key);
        if connection != round.connection_key {
            round.connection_key = connection;
            // Une lecture en cours sur l'ancien client le garde jusqu'a sa fin.
            let (store, problem) = match usable.map(|s| S3ObjectStore::new(s, self.options.http.clone())) {
                Some(Ok(store)) => (Some(store), None),
                Some(Err(error)) => {
                    tracing::warn!("Piges S3 : {error} (ArgumentException)");
                    (None, Some(error.message))
                }
                None => (None, None),
            };
            {
                let mut shared = lock(&self.shared);
                shared.store = store;
                shared.client_problem = problem;
            }
            self.clear_failures(round);
        }
        let location = settings.as_ref().map(AircheckS3Settings::location_key);
        if location != round.location_key {
            round.location_key = location;
            round.next_purge_utc = Some(now + self.options.first_purge_delay);
        }
        let mut shared = lock(&self.shared);
        let active = settings.as_ref().is_some_and(|s| s.enabled);
        if let Some(settings) = &settings {
            self.limiter.set_bytes_per_second(i64::from(settings.max_upload_mbps) * 125_000);
            if active && !shared.active {
                round.activated_utc = Some(now);
                round.next_scan_utc = Some(now);
                round.next_purge_utc = Some(now + self.options.first_purge_delay);
                tracing::info!("Piges S3 : envoi actif ({settings})");
            }
        }
        if !active && shared.active {
            tracing::info!("Piges S3 : envoi arrêté ; rien n'est effacé, ni ici ni dans le bucket");
        }
        shared.active = active;
        shared.settings = settings;
    }

    fn clear_failures(&self, round: &mut Round) {
        round.consecutive_failures = 0;
        let stations = {
            let mut shared = lock(&self.shared);
            shared.retry_at_utc = None;
            shared.logged_causes.clear();
            shared.stations.clone()
        };
        for station in stations {
            let mut st = lock(&station.state);
            st.file_failures.clear();
            st.clear_error();
        }
    }

    async fn index_of(&self, code: &str) -> Result<HashMap<HourKey, ArchivedHour>, DbError> {
        let mut db = self.db.context();
        let rows = db.query::<AircheckArchiveRow>().filter("`StationCode` = ?", params![code]);
        Ok(rows.to_list().await?.into_iter().map(ArchivedHour::from_row).collect())
    }

    async fn ensure_index(&self, round: &mut Round, station: &Station) {
        if lock(&station.state).index_loaded {
            return;
        }
        match self.index_of(&station.handle.code).await {
            Ok(index) => {
                let mut st = lock(&station.state);
                st.set_index(index);
                st.index_loaded = true;
                round.index_unreadable = false;
            }
            Err(error) => {
                if !round.index_unreadable {
                    tracing::warn!(
                        "Piges S3 : index illisible en base ({}) ; rien n'est envoyé ni effacé tant qu'il ne se relit pas",
                        db_error_name(&error)
                    );
                }
                round.index_unreadable = true;
            }
        }
    }

    // ------------------------------------------------------------------ balayage

    /// Ce qui attend d'etre envoye. Un fichier est pris s'il est ferme : ni celui que le logger ecrit, ni celui de l'heure locale en cours, ni un fichier
    /// qui vient de bouger. Un fichier plus vieux que la retention n'est plus envoye : la purge du logger va l'effacer.
    async fn scan(&self, station: &Station, now: DateTime) {
        let Some(retention) = &station.handle.retention_days else { return };
        if !lock(&station.state).index_loaded {
            return;
        }
        let limit = station.oldest_kept(now, retention());
        let current = station.handle.catalog.current_file();
        let hours = match station.local_hours().await {
            Ok(hours) => hours,
            Err(error) => {
                // Son dossier ne se lit pas : les autres stations partent quand meme. Ce qu'on savait de celle-ci reste.
                self.log_unreadable(&error);
                return;
            }
        };
        let mut st = lock(&station.state);
        let waits = |hour: &AircheckLocalHour| {
            let known = st.index.get(&(hour.date, hour.hour));
            hour.date >= limit
                && self.is_closed(station, hour, now, current.as_deref())
                && !known.is_some_and(|k| k.is_verified_copy_of(hour))
        };
        let queue: VecDeque<AircheckLocalHour> = hours.into_iter().filter(waits).collect();
        st.pending = queue.len();
        st.pending_bytes = queue.iter().map(|h| h.size_bytes).sum();
        st.oldest_pending_utc = queue.iter().map(|h| h.last_write_utc).min();
        // Un fichier parti entre-temps (purge du logger) n'est plus une panne en cours.
        let waiting: HashSet<&Path> = queue.iter().map(|h| h.path.as_path()).collect();
        st.file_failures.retain(|path, _| waiting.contains(path.as_path()));
        st.queue = queue;
    }

    fn log_unreadable(&self, error: &io::Error) {
        let name = io_error_name(error);
        if self.is_new_cause(&format!("boucle:{name}")) {
            tracing::warn!("Piges S3 : tour en échec ({name})");
        }
    }

    fn is_closed(&self, station: &Station, hour: &AircheckLocalHour, now: DateTime, current: Option<&str>) -> bool {
        if current.is_some_and(|c| same_path(Path::new(c), &hour.path)) || now - hour.last_write_utc < self.options.quiet_after_write {
            return false;
        }
        station.handle.catalog.hour_at(now) != (hour.date, hour.hour)
    }

    // ------------------------------------------------------------------ envoi

    /// Les files, chacune son tour, un fichier a la fois. Faux si le tour s'est interrompu : service en panne, reglages changes.
    async fn send_queues(&self, round: &mut Round, stations: &[Arc<Station>]) -> Result<bool, Stopped> {
        let mut sent = 0;
        loop {
            let mut any = false;
            for station in stations {
                let Some(hour) = lock(&station.state).queue.pop_front() else {
                    continue;
                };
                any = true;
                // Reglages changes entre deux fichiers (ici ou par un autre processus) : ils s'appliquent tout de suite.
                let before = round.connection_key.clone();
                self.unless_stopped(self.reload(round, self.refresh.load(Ordering::Acquire)))
                    .await?;
                let (settings, store) = {
                    let shared = lock(&self.shared);
                    (shared.settings.clone().filter(|_| shared.active), shared.store.clone())
                };
                let (Some(settings), Some(store)) = (settings, store) else {
                    return Ok(false);
                };
                if round.connection_key != before {
                    return Ok(false);
                }
                match self.send_one(round, station, &hour, &settings, &store).await? {
                    SendOutcome::Sent => {
                        sent += 1;
                        round.succeeded += 1;
                    }
                    SendOutcome::Blocked => {
                        round.failed = true;
                        return Ok(false);
                    }
                    SendOutcome::FileFailed => round.failed = true,
                    SendOutcome::Skipped => {}
                }
            }
            if !any {
                break;
            }
        }
        if sent > 0 {
            tracing::info!("Piges S3 : {sent} fichier(s) envoyé(s) et vérifié(s)");
        }
        Ok(true)
    }

    async fn send_one(
        &self,
        round: &mut Round,
        station: &Arc<Station>,
        hour: &AircheckLocalHour,
        settings: &AircheckS3Settings,
        store: &S3ObjectStore,
    ) -> Result<SendOutcome, Stopped> {
        let catalog = &station.handle.catalog;
        let name = catalog.download_name(hour.date, hour.hour);
        let waits = lock(&station.state)
            .file_failures
            .get(&hour.path)
            .is_some_and(|f| self.now() < f.next_utc);
        // Dernier controle : le logger a pu rouvrir ce fichier depuis le balayage (redemarrage dans l'heure).
        if waits || !self.is_closed(station, hour, self.now(), catalog.current_file().as_deref()) {
            return Ok(SendOutcome::Skipped);
        }
        let transfer = lock(&self.shared).transfer.clone();
        let sending = async {
            tokio::select! {
                biased;
                () = transfer.cancelled() => None,
                sent = self.send_and_verify(station, hour, settings, store, &name) => Some(sent),
            }
        };
        // Reglages changes : on reprendra sous les nouveaux.
        let Some(sent) = self.unless_stopped(sending).await? else {
            return Ok(SendOutcome::Blocked);
        };
        let saved = match sent {
            Ok(verified) => self
                .save_hour(station, (hour.date, hour.hour), verified)
                .await
                .map_err(SendError::Db),
            Err(error) => Err(error),
        };
        match saved {
            Ok(()) => {
                let mut st = lock(&station.state);
                st.last_upload_utc = Some(self.now());
                st.last_upload_file = Some(name);
                st.uploaded_files += 1;
                st.uploaded_bytes += hour.size_bytes;
                st.pending = st.pending.saturating_sub(1);
                st.pending_bytes = (st.pending_bytes - hour.size_bytes).max(0);
                st.file_failures.remove(&hour.path);
                drop(st);
                self.service_answers(round);
                Ok(SendOutcome::Sent)
            }
            Err(SendError::Store(error)) if error.blocks_everything() => {
                self.note_failure(round, &error, std::slice::from_ref(station));
                Ok(SendOutcome::Blocked)
            }
            Err(SendError::Store(error)) => {
                self.note_file_failure(station, hour, &error);
                Ok(SendOutcome::FileFailed)
            }
            // Purge du logger entre-temps.
            Err(SendError::Io(error)) if error.kind() == io::ErrorKind::NotFound => Ok(SendOutcome::Skipped),
            Err(SendError::Io(error)) => {
                let error = AircheckStoreError::new(
                    AircheckStoreFailure::Refused,
                    format!("Lecture de {name} impossible sur le disque."),
                    format!("disque:{}", io_error_name(&error)),
                );
                self.note_file_failure(station, hour, &error);
                Ok(SendOutcome::FileFailed)
            }
            Err(SendError::Db(_)) => {
                // Copie envoyee mais verification non notee : rien ne sera efface, le tour suivant la retrouvera dans le bucket.
                let error = AircheckStoreError::new(
                    AircheckStoreFailure::Unreachable,
                    "La base de données ne répond pas : la vérification des envois ne peut pas être notée.",
                    "base",
                );
                self.note_failure(round, &error, std::slice::from_ref(station));
                Ok(SendOutcome::Blocked)
            }
        }
    }

    fn service_answers(&self, round: &mut Round) {
        round.consecutive_failures = 0;
        lock(&self.shared).retry_at_utc = None;
    }

    /// Envoie si besoin, puis verifie. Un objet deja identique dans le bucket (reprise apres un arret entre l'envoi et la note en base) n'est pas
    /// renvoye. Un objet plus long que le fichier local n'est jamais ecrase : on ne remplace pas une copie complete par un fichier qui aurait ete
    /// tronque.
    async fn send_and_verify(
        &self,
        station: &Station,
        hour: &AircheckLocalHour,
        settings: &AircheckS3Settings,
        store: &S3ObjectStore,
        name: &str,
    ) -> Result<ArchivedHour, SendError> {
        let refused = |message: String, cause: &str| {
            let error = AircheckStoreError::new(AircheckStoreFailure::Refused, message, format!("{cause}:{name}"));
            Err(SendError::Store(error))
        };
        let catalog = &station.handle.catalog;
        let key = settings.key_for(
            &station.handle.code,
            hour.date,
            &catalog.stem_for(hour.date, hour.hour),
            catalog.extension(),
        );
        let fingerprint = LocalFingerprint::compute(&hour.path, S3ObjectStore::PART_SIZE as u64).await?;
        let existing = store.head(&key).await?;
        if existing.as_ref().is_some_and(|e| e.size_bytes > fingerprint.size_bytes) {
            return refused(
                format!("Le bucket garde une copie de {name} plus longue que le fichier local : rien n'est écrasé."),
                "plus-longue",
            );
        }
        let already_there = match existing {
            Some(object) if object.size_bytes == fingerprint.size_bytes && self.content_matches(store, &object, &fingerprint).await? => {
                Some(object)
            }
            _ => None,
        };
        let stored = match already_there {
            Some(object) => object,
            None => {
                let limiter = Some(&self.limiter);
                store
                    .upload(&key, &hour.path, &fingerprint, catalog.content_type(), limiter)
                    .await?;
                let Some(stored) = store.head(&key).await? else {
                    return refused(format!("{name} : l'objet est introuvable juste après son envoi."), "absent");
                };
                if stored.size_bytes != fingerprint.size_bytes {
                    return refused(
                        format!(
                            "{name} : taille différente dans le bucket ({} octets pour {}).",
                            stored.size_bytes, fingerprint.size_bytes
                        ),
                        "taille",
                    );
                }
                if !self.content_matches(store, &stored, &fingerprint).await? {
                    return refused(
                        format!("{name} : empreinte différente dans le bucket : la copie n'est pas fiable, le fichier local reste."),
                        "empreinte",
                    );
                }
                stored
            }
        };
        let info = std::fs::metadata(&hour.path)?;
        if info.len() as i64 != fingerprint.size_bytes || !close(modified_utc(&hour.path)?, hour.last_write_utc) {
            return refused(format!("{name} a changé pendant l'envoi : il repartira."), "change");
        }
        Ok(ArchivedHour {
            size_bytes: fingerprint.size_bytes,
            etag: Some(stored.etag),
            sha256: Some(fingerprint.sha256_hex),
            source_last_write_utc: Some(hour.last_write_utc),
            verified_at_utc: Some(self.now()),
            local_deleted_at_utc: None,
            missing_since_utc: None,
        })
    }

    /// L'objet a-t-il exactement le contenu du fichier ? L'ETag suffit quand il est l'empreinte attendue (MD5, ou celui des envois en parties). Sinon il
    /// ne prouve rien dans un sens ni dans l'autre (chiffrement cote service, autre convention) : on relit l'objet et on compare son SHA-256, ce qui
    /// coute le telechargement, mais ne depend de personne.
    async fn content_matches(
        &self,
        store: &S3ObjectStore,
        stored: &S3ObjectInfo,
        fingerprint: &LocalFingerprint,
    ) -> Result<bool, AircheckStoreError> {
        if fingerprint.etag_proves(&stored.etag) {
            return Ok(true);
        }
        let read = store.hash_object(&stored.key, fingerprint.size_bytes, Some(&self.limiter)).await?;
        Ok(read == fingerprint.sha256_hex)
    }

    async fn save_hour(&self, station: &Station, (date, hour): HourKey, known: ArchivedHour) -> Result<(), DbError> {
        let mut db = self.db.context();
        let code = station.handle.code.as_str();
        let row = db
            .query::<AircheckArchiveRow>()
            .filter("`StationCode` = ? AND `LocalDate` = ? AND `Hour` = ?", params![code, date, hour])
            .tracked_first()
            .await?;
        let now = self.now();
        let fill = |row: &mut AircheckArchiveRow| {
            row.size_bytes = known.size_bytes;
            row.e_tag.clone_from(&known.etag);
            row.sha256.clone_from(&known.sha256);
            row.source_last_write_utc = known.source_last_write_utc;
            row.verified_at_utc = known.verified_at_utc;
            row.local_deleted_at_utc = known.local_deleted_at_utc;
            row.missing_since_utc = known.missing_since_utc;
            row.updated_at_utc = now;
        };
        match row {
            Some(mut row) => {
                fill(&mut row);
                db.update(&mut row).await?;
            }
            None => {
                let mut row = AircheckArchiveRow {
                    station_code: code.to_owned(),
                    local_date: date,
                    hour,
                    ..Default::default()
                };
                fill(&mut row);
                db.add(&mut row).await?;
            }
        }
        let mut st = lock(&station.state);
        let mut index = std::mem::take(&mut st.index);
        index.insert((date, hour), known);
        st.set_index(index);
        Ok(())
    }

    // ------------------------------------------------------------------ conservation locale

    /// Efface les fichiers dont la copie est verifiee et la conservation passee. Juste avant, un HEAD doit retrouver l'objet tel qu'il a ete verifie
    /// (taille et ETag) : un objet disparu ou change remet le fichier dans la file d'envoi au lieu de l'effacer. Jamais le fichier de l'heure en cours.
    /// Service injoignable : on garde, on verra au tour suivant.
    async fn expire_local(
        &self,
        round: &mut Round,
        stations: &[Arc<Station>],
        settings: &AircheckS3Settings,
        store: &S3ObjectStore,
    ) -> Result<(), Stopped> {
        let keep = TimeDelta::hours(i64::from(settings.local_keep_hours));
        for station in stations {
            let handle = &station.handle;
            let catalog = &handle.catalog;
            if handle.retention_days.is_none() || !lock(&station.state).index_loaded {
                continue;
            }
            let current = catalog.current_file();
            let hours = match station.local_hours().await {
                Ok(hours) => hours,
                Err(error) => {
                    self.log_unreadable(&error);
                    continue;
                }
            };
            let mut deleted = 0;
            for hour in hours {
                let now = self.now();
                if !self.is_closed(station, &hour, now, current.as_deref()) {
                    continue;
                }
                let kept_long_enough =
                    |k: &ArchivedHour| k.is_verified_copy_of(&hour) && k.verified_at_utc.is_some_and(|verified| now - verified >= keep);
                let Some(known) = station.known(&hour).filter(kept_long_enough) else {
                    continue;
                };
                let key = settings.key_for(
                    &handle.code,
                    hour.date,
                    &catalog.stem_for(hour.date, hour.hour),
                    catalog.extension(),
                );
                let head = match self.unless_stopped(store.head(&key)).await? {
                    Ok(head) => head,
                    Err(error) => {
                        round.failed = true;
                        if error.blocks_everything() {
                            self.note_failure(round, &error, std::slice::from_ref(station));
                            return Ok(());
                        }
                        continue;
                    }
                };
                round.succeeded += 1;
                self.service_answers(round);
                let as_verified = |head: &S3ObjectInfo| {
                    head.size_bytes == known.size_bytes && known.etag.as_deref().is_some_and(|etag| head.etag.eq_ignore_ascii_case(etag))
                };
                let at = (hour.date, hour.hour);
                if !head.is_some_and(|h| as_verified(&h)) {
                    if self.is_new_cause(&format!("disparu:{key}")) {
                        tracing::warn!(
                            "Piges S3 : {} n'est plus dans le bucket tel qu'il a été vérifié ; le fichier local reste et repart",
                            catalog.download_name(hour.date, hour.hour)
                        );
                    }
                    let unverified = ArchivedHour {
                        verified_at_utc: None,
                        ..known
                    };
                    self.try_save(station, at, unverified).await;
                    continue;
                }
                if catalog.is_current(&hour.path) {
                    continue;
                }
                match std::fs::remove_file(&hour.path) {
                    Err(error) if error.kind() != io::ErrorKind::NotFound => continue, // lu en ce moment sous Windows : au tour suivant
                    _ => deleted += 1,
                }
                // Note echouee : sans consequence, le fichier n'est plus la et la copie reste connue.
                let gone = ArchivedHour {
                    local_deleted_at_utc: Some(now),
                    ..known
                };
                self.try_save(station, at, gone).await;
                remove_empty_day(station, hour.date, now);
            }
            if deleted > 0 {
                tracing::info!(
                    "Piges S3 : {} : {deleted} fichier(s) effacé(s) du disque, copie vérifiée dans le bucket",
                    handle.code
                );
            }
        }
        Ok(())
    }

    async fn try_save(&self, station: &Station, at: HourKey, known: ArchivedHour) {
        if let Err(error) = self.save_hour(station, at, known).await
            && self.is_new_cause("base-note")
        {
            tracing::warn!("Piges S3 : note en base impossible ({})", db_error_name(&error));
        }
    }

    // ------------------------------------------------------------------ inventaire et purge distante

    /// Inventaire du bucket et purge : efface les objets de forme reconnue plus vieux que la retention du logger, jamais plus jeunes, jamais hors du
    /// prefixe de la station ; met l'index en accord avec ce qui existe. Une station a la fois, un echec n'efface rien de plus et ne change rien a ce
    /// qu'on sait.
    async fn purge(&self, round: &mut Round, stations: &[Arc<Station>]) -> Result<(), Stopped> {
        round.next_purge_utc = Some(self.now() + self.options.purge_every);
        let (settings, store) = {
            let shared = lock(&self.shared);
            (shared.settings.clone(), shared.store.clone())
        };
        let (Some(settings), Some(store)) = (settings, store) else {
            return Ok(());
        };
        let purge_retry = self.options.purge_every.min(TimeDelta::minutes(30));
        for station in stations {
            let Some(retention) = &station.handle.retention_days else {
                continue;
            };
            if !lock(&station.state).index_loaded {
                continue;
            }
            match self.purge_station(station, retention(), &settings, &store).await? {
                Ok(()) => {
                    lock(&station.state).purge_error = None;
                    lock(&self.shared).logged_purge_causes.clear();
                }
                Err(SendError::Store(error)) => {
                    {
                        let mut st = lock(&station.state);
                        st.purge_error = Some(error.message.clone());
                        st.failures += 1;
                    }
                    if lock(&self.shared).logged_purge_causes.insert(error.cause.clone()) {
                        tracing::warn!("Piges S3 : inventaire ou purge du bucket impossible, rien de plus n'est effacé : {error}");
                    }
                    round.next_purge_utc = Some(self.now() + purge_retry);
                    if error.blocks_everything() {
                        return Ok(());
                    }
                }
                Err(error) => {
                    let name = match &error {
                        SendError::Db(error) => db_error_name(error),
                        SendError::Io(error) => io_error_name(error),
                        SendError::Store(_) => unreachable!("traite plus haut"),
                    };
                    if self.is_new_cause("purge-base") {
                        tracing::warn!("Piges S3 : inventaire non noté en base ({name})");
                    }
                }
            }
        }
        Ok(())
    }

    async fn purge_station(
        &self,
        station: &Station,
        retention_days: i32,
        settings: &AircheckS3Settings,
        store: &S3ObjectStore,
    ) -> Result<Result<(), SendError>, Stopped> {
        let handle = &station.handle;
        let started = self.now();
        let limit = station.oldest_kept(started, retention_days);
        let remote = async {
            let mut seen = BTreeMap::new();
            let mut purged = 0;
            let prefix = settings.station_prefix(&handle.code);
            for object in store.list(&prefix).await? {
                let Some((date, hour)) = settings.parse_key(&object.key, &handle.code, handle.catalog.extension()) else {
                    continue;
                };
                // « 02b » un jour ou 02h ne revient pas : pas un fichier du serveur.
                let own = settings.key_for(&handle.code, date, &handle.catalog.stem_for(date, hour), handle.catalog.extension());
                if own != object.key {
                    continue;
                }
                if date < limit {
                    store.delete(&object.key).await?;
                    purged += 1;
                } else {
                    seen.insert((date, hour), object);
                }
            }
            if purged > 0 {
                tracing::info!(
                    "Piges S3 : {} : {purged} objet(s) plus vieux que la rétention ({retention_days} jours) effacé(s) du bucket",
                    handle.code
                );
            }
            store
                .abort_stale_uploads(&prefix, started - self.options.abort_uploads_older_than)
                .await;
            Ok::<_, AircheckStoreError>(seen)
        };
        let seen = match self.unless_stopped(remote).await? {
            Ok(seen) => seen,
            Err(error) => return Ok(Err(error.into())),
        };
        Ok(self.save_inventory(station, seen, limit, started).await.map_err(SendError::Db))
    }

    /// Met la base en accord avec l'inventaire.
    async fn save_inventory(
        &self,
        station: &Station,
        mut seen: BTreeMap<HourKey, S3ObjectInfo>,
        limit: NaiveDate,
        started: DateTime,
    ) -> Result<(), DbError> {
        let mut db = self.db.context();
        let code = station.handle.code.as_str();
        let rows = db
            .query::<AircheckArchiveRow>()
            .filter("`StationCode` = ?", params![code])
            .tracked_list()
            .await?;
        let (expired, mut kept): (Vec<_>, Vec<_>) = rows.into_iter().partition(|r| r.local_date < limit);
        for row in &mut kept {
            let object = seen.remove(&(row.local_date, row.hour));
            reconcile(row, object, started);
        }
        let mut found: Vec<AircheckArchiveRow> = seen
            .into_iter()
            .map(|((local_date, hour), object)| AircheckArchiveRow {
                station_code: code.to_owned(),
                local_date,
                hour,
                size_bytes: object.size_bytes,
                e_tag: Some(object.etag),
                source_last_write_utc: object.last_modified_utc,
                updated_at_utc: started,
                ..Default::default()
            })
            .collect();
        let expired: Vec<AircheckArchiveRow> = expired.into_iter().map(Tracked::into_inner).collect();
        let mut save = db.save();
        save.remove_range(&expired);
        save.update_range(&mut kept);
        save.add_range(&mut found);
        save.commit().await?;
        let index = self.index_of(code).await?;
        lock(&station.state).set_index(index);
        Ok(())
    }

    // ------------------------------------------------------------------ pannes : une ligne par cause, un incident par episode

    fn note(&self, station: &Station, error: &AircheckStoreError) {
        let mut st = lock(&station.state);
        st.last_error = Some(error.message.clone());
        st.last_error_utc = Some(self.now());
        st.failures += 1;
    }

    fn backoff(&self, failures: usize) -> TimeDelta {
        let steps = &self.options.backoff;
        steps.get(failures).or(steps.last()).copied().unwrap_or(TimeDelta::minutes(1))
    }

    /// Le service ne repond pas ou refuse : on attend, de plus en plus longtemps, sans repeter la meme ligne.
    fn note_failure(&self, round: &mut Round, error: &AircheckStoreError, stations: &[Arc<Station>]) {
        for station in stations {
            self.note(station, error);
        }
        let wait = self.backoff(round.consecutive_failures);
        round.consecutive_failures += 1;
        lock(&self.shared).retry_at_utc = Some(self.now() + wait);
        if self.is_new_cause(&error.cause) {
            tracing::warn!("Piges S3 : envoi en attente : {error}");
        }
    }

    fn note_file_failure(&self, station: &Station, hour: &AircheckLocalHour, error: &AircheckStoreError) {
        self.note(station, error);
        {
            let now = self.now();
            let mut st = lock(&station.state);
            let failure = st.file_failures.entry(hour.path.clone()).or_insert(FileFailure {
                count: 0,
                first_utc: now,
                next_utc: now,
            });
            failure.next_utc = now + self.backoff(failure.count);
            failure.count += 1;
        }
        if self.is_new_cause(&error.cause) {
            tracing::warn!("Piges S3 : {error}");
        }
    }

    /// Un tour complet sans echec : les pannes passees sont finies, leur prochaine occurrence aura de nouveau sa ligne.
    fn note_healthy(&self, round: &mut Round) {
        let had_trouble = {
            let mut shared = lock(&self.shared);
            let had_trouble = !shared.logged_causes.is_empty();
            shared.logged_causes.clear();
            had_trouble
        };
        for station in self.stations() {
            let mut st = lock(&station.state);
            if st.file_failures.is_empty() {
                st.clear_error();
            }
        }
        round.consecutive_failures = 0;
        if had_trouble {
            tracing::info!("Piges S3 : envoi rétabli");
        }
    }

    /// Une seule ligne de journal par cause, jusqu'au retablissement.
    fn is_new_cause(&self, cause: &str) -> bool {
        let mut shared = lock(&self.shared);
        if shared.logged_causes.len() >= 256 {
            shared.logged_causes.clear();
        }
        shared.logged_causes.insert(cause.to_owned())
    }

    /// Retard significatif : des fichiers attendent depuis plus de [`AircheckArchiveOptions::late_after`] sans qu'aucun envoi n'ait abouti entre-temps
    /// (un rattrapage qui avance n'est pas une panne), ou un fichier echoue depuis aussi longtemps pendant que les autres passent. Fin et debut de
    /// l'episode font chacun un incident du logger ; le reste n'est que de l'etat, lu par les alertes et l'export.
    fn evaluate(&self, round: &Round, station: &Station, now: DateTime) {
        const GIB: i64 = 1024 * 1024 * 1024;
        let handle = &station.handle;
        let free = handle.catalog.free_bytes();
        let (active, secret_problem) = {
            let shared = lock(&self.shared);
            (shared.active, shared.secret_problem.clone())
        };
        let mut incidents = Vec::new();
        {
            let mut st = lock(&station.state);
            st.free_bytes = Some(free);
            if !active || handle.retention_days.is_none() {
                st.late = false;
                st.low_disk = false;
                st.problem = None;
                return;
            }
            let progress = st.last_upload_utc.max(round.activated_utc).max(st.oldest_pending_utc);
            let long_ago = |since: DateTime| now - since > self.options.late_after;
            let late = (st.pending > 0 && progress.is_some_and(long_ago)) || st.file_failures.values().any(|f| long_ago(f.first_utc));
            let cause = st.last_error.clone().or(secret_problem);
            let problem = late.then(|| {
                format!(
                    "{} fichier(s) de piges en attente d'envoi sur S3, depuis {} : {}",
                    st.pending,
                    age(now - st.oldest_pending_utc.unwrap_or(now)),
                    cause.as_deref().unwrap_or("cause inconnue")
                )
            });
            match &problem {
                Some(problem) if !st.late => incidents.push(format!("Piges : envoi S3 en retard. {problem}")),
                None if st.late => incidents.push("Piges : envoi S3 rétabli.".to_owned()),
                _ => {}
            }
            st.late = late;
            st.problem = problem;
            let low = st.pending > 0 && (0..self.options.low_disk_bytes).contains(&free);
            if low && !st.low_disk {
                incidents.push(format!(
                    "Piges : plus que {} Go libres avec {} fichier(s) en attente d'envoi : le logger s'arrêtera sous son minimum d'espace libre.",
                    free / GIB,
                    st.pending
                ));
            }
            st.low_disk = low;
            let missing = st.missing();
            if missing > 0 && st.reported_missing == 0 {
                incidents.push(format!(
                    "Piges : {missing} heure(s) envoyée(s) ne sont plus dans le bucket (bucket changé, ou objets effacés)."
                ));
            }
            st.reported_missing = missing;
        }
        if incidents.is_empty() {
            return;
        }
        let incident = incidents.join(" ");
        tracing::warn!("{} : {incident}", handle.code);
        if let Some(write) = &handle.incident {
            write(&incident);
        }
    }
}

/// Ce que l'inventaire dit d'une heure deja connue.
fn reconcile(row: &mut AircheckArchiveRow, object: Option<S3ObjectInfo>, started: DateTime) {
    match object {
        Some(object) => {
            row.missing_since_utc = None;
            // Objet present mais pas celui qu'on a verifie (remplace a la main, autre serveur) : la verification ne vaut plus.
            let same_etag = row.e_tag.as_deref().is_some_and(|etag| etag.eq_ignore_ascii_case(&object.etag));
            if row.size_bytes != object.size_bytes || !same_etag {
                row.verified_at_utc = None;
            }
            row.size_bytes = object.size_bytes;
            row.e_tag = Some(object.etag);
        }
        None if row.missing_since_utc.is_none() && row.verified_at_utc.is_none_or(|verified| verified < started) => {
            row.missing_since_utc = Some(started);
        }
        None => {}
    }
}

/// Dossier d'un jour passe devenu vide : retire ; jamais celui d'aujourd'hui, que le logger peut etre en train de creer.
fn remove_empty_day(station: &Station, date: NaiveDate, now: DateTime) {
    if date < station.local_date(now)
        && let Some(day) = station.handle.catalog.path_for(date, 0).parent()
    {
        // Refuse par le systeme s'il n'est pas vide.
        _ = std::fs::remove_dir(day);
    }
}

fn age(span: TimeDelta) -> String {
    let (days, hours, minutes) = (span.num_days(), span.num_hours(), span.num_minutes());
    if days >= 1 {
        format!("{days} j {} h", hours % 24)
    } else if hours >= 1 {
        format!("{hours} h {:02} min", minutes % 60)
    } else {
        format!("{minutes} min")
    }
}
