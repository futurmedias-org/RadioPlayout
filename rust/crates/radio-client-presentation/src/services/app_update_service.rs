use std::{
    any::Any,
    cell::{Cell, RefCell},
    fmt,
    rc::{Rc, Weak},
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use futures_util::{FutureExt, future::Shared};
use radio_client_core::Progress;
use radio_contracts::DateTime;
use radio_ui::{
    bindable,
    model::{Command, Dispatcher, Observable, Timer, Trigger},
};

use crate::{
    abstractions::{Answer, Inbox, LocalEvent, off_thread, start},
    local_time::to_local,
    services::update_policy::{self, UpdateAction, UpdateSituation, UpdateStage},
};

/// Version candidate lue dans le flux : numero, notes de version (Markdown), et ce que le mecanisme veut retrouver au moment d'appliquer.
#[derive(Clone)]
pub struct UpdateCandidate {
    pub version: String,
    pub release_notes: Option<String>,
    pub token: Option<Arc<dyn Any + Send + Sync>>,
}

impl fmt::Debug for UpdateCandidate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "UpdateCandidate({})", self.version)
    }
}

/// Mecanisme de mise a jour, sans notion d'ecran ni d'antenne. Les erreurs sont des phrases.
#[async_trait]
pub trait UpdateChannel: Send + Sync {
    /// Faux hors installateur : le service ne verifie rien et le dit dans Paramètres.
    fn is_installed(&self) -> bool;
    fn current_version(&self) -> String;
    /// Lit le flux ; `None` si le poste est a jour.
    async fn check(&self, feed_url: &str) -> Result<Option<UpdateCandidate>, String>;
    /// Telecharge et verifie le paquet ; `progress` recoit 0 a 100, depuis n'importe quel fil.
    async fn download(&self, candidate: &UpdateCandidate, progress: Progress<i32>) -> Result<(), String>;
    /// Programme l'application du paquet des que ce processus sera sorti, avec ou sans relance du poste.
    fn apply_after_exit(&self, candidate: &UpdateCandidate, restart: bool) -> Result<(), String>;
}

pub type FeedUrl = Rc<dyn Fn() -> Option<String>>;
type Log = Rc<dyn Fn(&str)>;

/// Mise a jour automatique du poste : verification au lancement, toutes les six heures et a la demande, telechargement silencieux, application a la sortie. La
/// decision est celle de [`update_policy`]. Les erreurs vont au journal et dans Paramètres, jamais devant l'operateur d'antenne. Un serveur qui refuse le poste
/// rend la mise a jour obligatoire : une fois telechargee, le poste redemarre tout seul, sauf antenne ouverte.
pub struct AppUpdateService {
    this: Weak<Self>,
    channel: Arc<dyn UpdateChannel>,
    feed_url: FeedUrl,
    /// L'adresse du flux vient de la configuration, qui ne previent pas.
    feed_changed: Trigger,
    log: Log,
    now: Rc<dyn Fn() -> DateTime>,
    interval: Duration,
    timer: Cell<Option<Timer>>,
    running: RefCell<Option<Shared<Answer<()>>>>,
    candidate: RefCell<Option<UpdateCandidate>>,
    downloaded: Cell<bool>,
    apply_scheduled: Cell<bool>,
    required: Cell<bool>,
    pub stage: Observable<UpdateStage>,
    pub progress: Observable<i32>,
    pub available_version: Observable<Option<String>>,
    pub release_notes: Observable<Option<String>>,
    pub last_error: Observable<Option<String>>,
    pub last_check: Observable<Option<DateTime>>,
    /// Une antenne est ouverte, reliee ou en demonstration : jamais de redemarrage propose.
    pub antenna_open: Observable<bool>,
    /// « Plus tard » : la version telechargee attend la sortie du poste.
    pub postponed: Observable<bool>,
    /// « Redémarrer pour mettre à jour » accepte : la fenetre ferme l'application, le mecanisme applique puis relance.
    pub exit_requested: LocalEvent<()>,
    pub check_now_command: Command,
    pub restart_now_command: Command,
    pub postpone_command: Command,
}

bindable!(AppUpdateService {
    stage, progress, available_version, release_notes, last_error, antenna_open, postponed, fn is_installed, fn current_version, fn has_feed, fn is_visible,
    fn is_downloading, fn is_downloaded, fn can_restart, fn can_check, fn has_release_notes, fn release_notes_preview, fn status_line, fn settings_line,
    check_now_command, restart_now_command, postpone_command,
});

impl fmt::Debug for AppUpdateService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "AppUpdateService({:?})", self.stage.get())
    }
}

fn interrupted<T>() -> Result<T, String> {
    Err("Opération annulée.".to_owned())
}

impl AppUpdateService {
    pub fn new(channel: Arc<dyn UpdateChannel>, feed_url: FeedUrl, log: Option<Log>) -> Rc<Self> {
        Self::with_clock(channel, feed_url, log, Rc::new(DateTime::utc_now), None)
    }

    pub fn with_clock(
        channel: Arc<dyn UpdateChannel>,
        feed_url: FeedUrl,
        log: Option<Log>,
        now: Rc<dyn Fn() -> DateTime>,
        interval: Option<Duration>,
    ) -> Rc<Self> {
        Rc::new_cyclic(|this| Self {
            this: this.clone(),
            channel,
            feed_url,
            feed_changed: Trigger::default(),
            log: log.unwrap_or_else(|| Rc::new(|_| {})),
            now,
            interval: interval.unwrap_or_else(|| update_policy::CHECK_INTERVAL.to_std().unwrap_or_default()),
            timer: Cell::default(),
            running: RefCell::default(),
            candidate: RefCell::default(),
            downloaded: Cell::default(),
            apply_scheduled: Cell::default(),
            required: Cell::default(),
            stage: Observable::default(),
            progress: Observable::default(),
            available_version: Observable::default(),
            release_notes: Observable::default(),
            last_error: Observable::default(),
            last_check: Observable::default(),
            antenna_open: Observable::default(),
            postponed: Observable::default(),
            exit_requested: LocalEvent::new(),
            check_now_command: Command::future(this, |service: Rc<Self>| async move { service.check_now(None).await }),
            restart_now_command: Command::new(this, Self::restart_now),
            postpone_command: Command::new(this, |service: &Self| {
                if service.is_downloaded() {
                    service.postponed.set(true);
                }
            }),
        })
    }

    pub fn is_installed(&self) -> bool {
        self.channel.is_installed()
    }

    pub fn current_version(&self) -> String {
        self.channel.current_version()
    }

    fn feed(&self) -> Option<String> {
        self.feed_changed.track();
        (self.feed_url)().filter(|feed| !feed.is_empty())
    }

    pub fn has_feed(&self) -> bool {
        self.feed().is_some()
    }

    pub fn situation(&self) -> UpdateSituation {
        UpdateSituation {
            is_installed: self.is_installed(),
            has_feed: self.has_feed(),
            stage: self.stage.get(),
            antenna_open: self.antenna_open.get(),
            postponed: self.postponed.get(),
        }
    }

    pub fn decision(&self) -> UpdateAction {
        update_policy::decide(&self.situation())
    }

    /// Ecran de connexion : la ligne n'apparait que lorsqu'il y a quelque chose a dire.
    pub fn is_visible(&self) -> bool {
        matches!(
            self.stage.get(),
            UpdateStage::Available | UpdateStage::Downloading | UpdateStage::Downloaded
        )
    }

    pub fn is_downloading(&self) -> bool {
        self.stage.get() == UpdateStage::Downloading
    }

    pub fn is_downloaded(&self) -> bool {
        self.stage.get() == UpdateStage::Downloaded
    }

    /// « Redémarrer pour mettre à jour » : telechargee, aucune antenne ouverte, pas remise a plus tard.
    pub fn can_restart(&self) -> bool {
        self.decision() == UpdateAction::OfferRestart
    }

    pub fn can_check(&self) -> bool {
        self.is_installed() && self.has_feed() && !matches!(self.stage.get(), UpdateStage::Checking | UpdateStage::Downloading)
    }

    pub fn has_release_notes(&self) -> bool {
        self.release_notes
            .with(|notes| notes.as_deref().is_some_and(|notes| !notes.trim().is_empty()))
    }

    /// Premiere ligne des notes de version, sans dieses ; le texte complet est en infobulle.
    pub fn release_notes_preview(&self) -> Option<String> {
        let notes = self.release_notes.get()?;
        let first = notes
            .split('\n')
            .map(|line| line.trim().trim_start_matches(['#', ' ', '-', '*']))
            .find(|line| !line.is_empty())?;
        let end = first.char_indices().nth(140).map(|(at, _)| at);
        Some(match end {
            Some(end) => format!("Nouveautés : {}…", &first[..end]),
            None => format!("Nouveautés : {first}"),
        })
    }

    pub fn status_line(&self) -> String {
        let (available, error) = (self.available_version.get(), self.last_error.get());
        let mut line = update_policy::status_line(
            self.stage.get(),
            &self.current_version(),
            available.as_deref(),
            self.progress.get(),
            error.as_deref(),
        );
        if self.is_downloaded() && self.decision() == UpdateAction::ApplyAtExit {
            line += " Elle sera appliquée au prochain lancement du poste.";
        }
        line
    }

    /// Paramètres › Serveur : hors installateur, sans flux, ou la derniere verification et son resultat.
    pub fn settings_line(&self) -> String {
        match self.decision() {
            UpdateAction::ReportNotInstalled => {
                return "Exécution hors installateur : pas de mise à jour automatique (lancement depuis bin\\ ou zip portable).".to_owned();
            }
            UpdateAction::ReportNoFeed => {
                return "Aucune adresse de mises à jour : renseignez le serveur, ou une adresse explicite.".to_owned();
            }
            _ => {}
        }
        if self.stage.get() == UpdateStage::Checking {
            return "Vérification en cours…".to_owned();
        }
        let Some(last_check) = self.last_check.get() else {
            return "Aucune vérification pour l'instant.".to_owned();
        };
        let available = self.available_version.get().unwrap_or_default();
        let result = match self.stage.get() {
            UpdateStage::Failed => format!("échec : {}", self.last_error.get().unwrap_or_default()),
            UpdateStage::Downloading => format!("téléchargement de {available}… {} %", self.progress.get()),
            UpdateStage::Available => format!("{available} disponible"),
            UpdateStage::Downloaded => format!("{available} téléchargée, appliquée au prochain lancement"),
            _ => format!("poste à jour ({})", self.current_version()),
        };
        format!("Dernière vérification : {} ; {result}.", to_local(last_check).format("%d/%m %H:%M"))
    }

    /// Au lancement : verification immediate, puis periodique.
    pub fn start(&self) {
        let running = self.timer.take();
        if running.is_some() {
            self.timer.set(running);
            return;
        }
        drop(self.check_now(None));
        let this = self.this.clone();
        self.timer.set(Some(Dispatcher::every(self.interval, move || {
            if let Some(service) = this.upgrade() {
                let period = chrono::TimeDelta::from_std(service.interval).unwrap_or(update_policy::CHECK_INTERVAL);
                let last = service.last_check.get();
                if last.is_none_or(|last| (service.now)() - last >= period) {
                    drop(service.check_now(None));
                }
            }
        })));
    }

    /// Verification a la demande, faite meme si sa reponse n'est pas attendue. `feed` : adresse saisie dans Paramètres, pas encore enregistree. Pendant une
    /// verification, rend celle en cours.
    pub fn check_now(&self, feed: Option<&str>) -> Answer<()> {
        let feed = feed.map(str::to_owned).or_else(|| self.feed()).filter(|feed| !feed.is_empty());
        let (Some(feed), Some(this)) = (feed.filter(|_| self.is_installed()), self.this.upgrade()) else {
            self.feed_changed.raise();
            return Box::pin(async {});
        };
        let running = self.running.borrow().clone().filter(|run| run.peek().is_none());
        if let Some(running) = running {
            return Box::pin(running);
        }
        let run: Answer<()> = Box::pin(async move { this.run(&feed).await });
        let run = run.shared();
        self.running.replace(Some(run.clone()));
        start(run.clone());
        Box::pin(run)
    }

    /// Le serveur refuse ce poste (contrat incompatible) : sa version se telecharge et le poste redemarre dessus ; avec une antenne ouverte, elle attend la
    /// sortie comme les autres. `feed` : le flux du serveur saisi.
    pub fn require_update(&self, feed: Option<&str>) -> Answer<()> {
        self.required.set(true);
        self.postponed.set(false);
        if self.is_downloaded() {
            self.restart_if_required();
            return Box::pin(async {});
        }
        self.check_now(feed)
    }

    fn restart_if_required(&self) {
        if self.required.get() && self.can_restart() {
            (self.log)("Mise à jour obligatoire : ce serveur refuse la version du poste, redémarrage");
            self.restart_now();
        }
    }

    async fn run(&self, feed: &str) {
        self.stage.set(UpdateStage::Checking);
        self.last_error.set(None);
        if let Err(error) = self.look_for_update(feed).await {
            self.last_check.set(Some((self.now)()));
            self.last_error.set(Some(error.clone()));
            self.stage.set(UpdateStage::Failed);
            (self.log)(&format!("Mise à jour : échec {error}"));
        }
    }

    async fn look_for_update(&self, feed: &str) -> Result<(), String> {
        let (channel, url) = (self.channel.clone(), feed.to_owned());
        let candidate = off_thread(async move { channel.check(&url).await })
            .await
            .unwrap_or_else(interrupted)?;
        self.last_check.set(Some((self.now)()));
        let Some(candidate) = candidate else {
            self.candidate.replace(None);
            self.available_version.set(None);
            self.stage.set(UpdateStage::UpToDate);
            return Ok(());
        };
        let is_known = self
            .candidate
            .borrow()
            .as_ref()
            .is_some_and(|known| known.version == candidate.version);
        if is_known && self.downloaded.get() {
            self.stage.set(UpdateStage::Downloaded);
            self.restart_if_required();
            return Ok(());
        }
        self.candidate.replace(Some(candidate.clone()));
        self.downloaded.set(false);
        self.apply_scheduled.set(false);
        self.available_version.set(candidate.version.clone());
        self.release_notes.set(candidate.release_notes.clone());
        self.postponed.set(false);
        self.stage.set(UpdateStage::Available);
        (self.log)(&format!(
            "Mise à jour {} → {} disponible : téléchargement",
            self.current_version(),
            candidate.version
        ));
        if self.decision() != UpdateAction::Download {
            return Ok(());
        }
        self.progress.set(0);
        self.stage.set(UpdateStage::Downloading);
        let this = self.this.clone();
        let reports = Inbox::new(move |percent: i32| {
            if let Some(service) = this.upgrade() {
                service.progress.set(percent.clamp(0, 100));
            }
        });
        let (channel, report, version) = (self.channel.clone(), reports.sender(), candidate.version.clone());
        off_thread(async move { channel.download(&candidate, Arc::new(report)).await })
            .await
            .unwrap_or_else(interrupted)?;
        drop(reports);
        self.progress.set(100);
        self.downloaded.set(true);
        self.stage.set(UpdateStage::Downloaded);
        let is_offered = self.decision() == UpdateAction::OfferRestart;
        let fate = if is_offered {
            "proposée sur l'écran de connexion"
        } else {
            "appliquée à la sortie du poste"
        };
        (self.log)(&format!("Mise à jour {version} téléchargée : {fate}"));
        self.restart_if_required();
        Ok(())
    }

    /// L'antenne s'ouvre ou se ferme : change ce que l'on propose, jamais ce que l'on a telecharge.
    pub fn set_antenna_open(&self, open: bool) {
        self.antenna_open.set(open);
    }

    /// « Redémarrer pour mettre à jour », sur l'ecran de connexion seulement.
    fn restart_now(&self) {
        if self.can_restart() && self.schedule_apply(true) {
            self.exit_requested.raise(&());
        }
    }

    /// A la sortie du processus : un paquet telecharge est applique sans relance.
    pub fn on_exit(&self) {
        if self.is_downloaded() {
            self.schedule_apply(false);
        }
    }

    fn schedule_apply(&self, restart: bool) -> bool {
        if self.apply_scheduled.get() {
            return true;
        }
        let Some(candidate) = self.candidate.borrow().clone() else {
            return false;
        };
        match self.channel.apply_after_exit(&candidate, restart) {
            Ok(()) => {
                self.apply_scheduled.set(true);
                let then = if restart { ", puis relance" } else { "" };
                (self.log)(&format!("Mise à jour {} : appliquée à la sortie du poste{then}", candidate.version));
                true
            }
            Err(error) => {
                (self.log)(&format!("Mise à jour : application impossible — {error}"));
                self.last_error.set(Some(error));
                false
            }
        }
    }

    pub fn dispose(&self) {
        self.timer.take();
    }
}
