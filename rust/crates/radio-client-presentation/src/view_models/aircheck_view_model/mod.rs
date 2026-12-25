//! Les piges : l'antenne enregistree heure par heure sur le serveur, et leurs telechargements.

mod day;
mod download;

use std::{
    cell::Cell,
    fmt,
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    sync::Arc,
};

use chrono::{NaiveDate, TimeDelta, Timelike};
pub use day::{AircheckDayViewModel, AircheckHourViewModel};
pub use download::{AircheckDownloadItem, AircheckDownloadState};
use futures_util::future::abortable;
use radio_audio::TimeSpan;
use radio_client_core::{Error, Progress, Result, aircheck_store::AircheckStore};
use radio_contracts::{AircheckDayDto, AircheckSettingsDto, DateTime, aircheck_conventions as conventions, perm, permission_catalog, text};
use radio_ui::{
    bindable,
    model::{Command, Observable, ObservableList},
};

use crate::{
    abstractions::{FolderLauncher, Inbox, Subscription, background, blocking, start},
    local_time::to_local,
    services::{AircheckSettings, ConfirmRequest, DialogService, Tick, UiClock},
    shortcuts::shortcut_catalog,
    view_models::{MediaImportQueue, time_text},
};

type Day = Rc<AircheckDayViewModel>;
type Hour = Rc<AircheckHourViewModel>;

pub(super) fn plural(count: usize) -> &'static str {
    if count > 1 { "s" } else { "" }
}

/// Un debit propose pour les piges : valeur, libelle ecrit et encombrement d'une heure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AircheckBitrateChoice {
    pub kbps: i32,
    /// « 128 kb/s (recommandé) ».
    pub label: String,
    /// « ≈ 58 Mo par heure ».
    pub hour_text: String,
}

bindable!(record AircheckBitrateChoice { kbps, label, hour_text });

/// Ce dont les piges ont besoin.
pub struct AircheckOptions {
    pub store: Arc<dyn AircheckStore>,
    pub dialogs: Rc<dyn DialogService>,
    pub station_code: String,
    /// La retention et la qualite se modifient ; sinon elles sont en lecture seule, avec la raison ecrite.
    pub can_edit_retention: bool,
    /// Fichier des preferences du poste (dernier dossier).
    pub preferences: PathBuf,
    pub folders: Option<Rc<dyn FolderLauncher>>,
    pub utc_now: Rc<dyn Fn() -> DateTime>,
}

/// Les heures enregistrees par le logger du serveur, journee par journee, a telecharger sur le poste (une heure : fichier choisi ; plusieurs : dossier), avec
/// la retention et la qualite d'enregistrement. Relues toutes les 60 s sur l'horloge de l'interface.
pub struct AircheckViewModel {
    this: Weak<Self>,
    options: AircheckOptions,
    ticking: Cell<Option<Subscription>>,
    since_refresh: Cell<TimeSpan>,
    last_refresh: Cell<Option<DateTime>>,
    refreshing: Cell<bool>,
    pumping: Cell<bool>,
    /// Une liste arrive : la selection se recompte une fois, a la fin.
    applying: Cell<bool>,
    has_preferences: Cell<bool>,
    /// Relecture periodique ; l'ecran la coupe quand il est cache.
    pub auto_refresh: Cell<bool>,

    pub days: ObservableList<Day>,
    pub selected_day: Observable<Option<Day>>,
    /// « EN COURS : 24/09 10h, 12,4 Mo » ou « ARRÊTÉ ».
    pub status_text: Observable<String>,
    pub is_recording: Observable<bool>,
    pub is_loading: Observable<bool>,
    /// Aucune journee sur le serveur, apres un premier chargement reussi.
    pub is_empty: Observable<bool>,
    /// Erreur de la derniere lecture ; vide quand tout va bien.
    pub error_text: Observable<String>,
    /// La derniere lecture a echoue faute de reseau, et non sur un refus du serveur : l'ecran ecrit « hors serveur ».
    pub is_unreachable: Observable<bool>,
    /// Heure locale de la derniere lecture reussie ; vide avant.
    pub last_loaded_text: Observable<String>,
    /// Une premiere lecture a abouti : une erreur suivante n'efface pas ce qui est affiche.
    pub has_loaded: Observable<bool>,
    /// Derniere information non bloquante.
    pub last_info: Observable<String>,
    pub selected_count: Observable<usize>,
    selected_bytes: Observable<i64>,

    pub downloads: ObservableList<Rc<AircheckDownloadItem>>,
    pub last_folder: Observable<Option<String>>,
    /// Le compte peut garder une copie ; sinon il ecoute seulement, et les boutons le disent.
    pub may_download: Observable<bool>,

    pub settings: Observable<Option<AircheckSettingsDto>>,
    pub retention_input: Observable<String>,
    /// Erreur de saisie ou refus du serveur, a cote du champ.
    pub retention_error: Observable<String>,
    pub is_saving_retention: Observable<bool>,
    /// Debit choisi ; `None` tant que le serveur n'a pas repondu, ou s'il annonce un debit hors liste.
    pub selected_bitrate: Observable<Option<Rc<AircheckBitrateChoice>>>,

    pub refresh_command: Command,
    pub select_all_command: Command,
    pub clear_selection_command: Command,
    pub download_selected_command: Command,
    pub download_day_command: Command,
    pub cancel_download_command: Command,
    pub cancel_all_downloads_command: Command,
    pub clear_finished_downloads_command: Command,
    pub open_folder_command: Command,
    pub save_retention_command: Command,
}

bindable!(AircheckViewModel {
    fn station_code, fn can_edit_retention, fn retention_hint, fn quality_hint, fn save_hint, days, selected_day, fn hours, fn selected_day_title,
    status_text, is_recording, fn retention_line, fn usage_line, is_loading, is_empty, error_text, is_unreachable, last_loaded_text, has_loaded,
    last_info, selected_count, fn download_label, fn selection_text, fn context, fn footer_status, fn has_error, downloads, fn has_downloads,
    fn downloads_summary, last_folder, fn has_last_folder, may_download, fn download_refusal, retention_input, retention_error,
    is_saving_retention, selected_bitrate, fn bitrate_choices, fn bitrate_estimate, refresh_command, select_all_command, clear_selection_command,
    download_selected_command, download_day_command, cancel_download_command, cancel_all_downloads_command, clear_finished_downloads_command,
    open_folder_command, save_retention_command,
});

impl fmt::Debug for AircheckViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "AircheckViewModel({}, {:?})", self.options.station_code, self.days)
    }
}

impl AircheckViewModel {
    /// Transferts a la fois.
    pub const PARALLELISM: usize = 2;
    pub const REFRESH_PERIOD: TimeSpan = TimeSpan::from_secs(60);
    const ACTIVATION_THROTTLE: TimeDelta = TimeDelta::seconds(5);
    pub const FILE_FILTER: &str = "Piges MP3 (*.mp3)|*.mp3|Tous les fichiers (*.*)|*.*";
    /// Retention supposee pour l'estimation tant que le serveur n'a pas repondu : son defaut.
    const ASSUMED_RETENTION_DAYS: i32 = 30;

    pub fn new(options: AircheckOptions, clock: &dyn UiClock) -> Rc<Self> {
        let airchecks = Rc::new_cyclic(|this: &Weak<Self>| Self {
            this: this.clone(),
            options,
            ticking: Cell::default(),
            since_refresh: Cell::new(TimeSpan::ZERO),
            last_refresh: Cell::default(),
            refreshing: Cell::default(),
            pumping: Cell::default(),
            applying: Cell::default(),
            has_preferences: Cell::default(),
            auto_refresh: Cell::new(true),
            days: ObservableList::new(),
            selected_day: Observable::default(),
            status_text: Observable::new("ARRÊTÉ".to_owned()),
            is_recording: Observable::default(),
            is_loading: Observable::default(),
            is_empty: Observable::default(),
            error_text: Observable::default(),
            is_unreachable: Observable::default(),
            last_loaded_text: Observable::default(),
            has_loaded: Observable::default(),
            last_info: Observable::default(),
            selected_count: Observable::default(),
            selected_bytes: Observable::default(),
            downloads: ObservableList::new(),
            last_folder: Observable::default(),
            may_download: Observable::new(true),
            settings: Observable::default(),
            retention_input: Observable::default(),
            retention_error: Observable::default(),
            is_saving_retention: Observable::default(),
            selected_bitrate: Observable::default(),
            refresh_command: Command::future(this, |vm: Rc<Self>| async move { vm.refresh().await }),
            select_all_command: Command::new(this, Self::select_all).when(this, Self::has_downloadable),
            clear_selection_command: Command::new(this, Self::clear_selection).when(this, |vm| vm.selected_count.get() > 0),
            download_selected_command: Command::future(this, |vm: Rc<Self>| async move { vm.download_selected().await })
                .when(this, |vm| vm.may_download.get() && vm.selected_count.get() > 0),
            download_day_command: Command::future(this, |vm: Rc<Self>| async move { vm.download_day().await })
                .when(this, |vm| vm.may_download.get() && vm.has_downloadable()),
            cancel_download_command: Command::with(this, |vm: &Self, item: Rc<AircheckDownloadItem>| vm.cancel_download(&item)),
            cancel_all_downloads_command: Command::new(this, Self::cancel_all_downloads).when(this, Self::has_active_downloads),
            clear_finished_downloads_command: Command::new(this, |vm: &Self| vm.downloads.retain(|item| !item.is_finished()))
                .when(this, |vm| vm.any_download(AircheckDownloadItem::is_finished)),
            open_folder_command: Command::new(this, Self::open_folder).when(this, Self::has_last_folder),
            save_retention_command: Command::future(this, |vm: Rc<Self>| async move { vm.save_retention().await })
                .when(this, Self::can_save_retention),
        });
        let this = &airchecks.this;
        airchecks
            .settings
            .changed(this, |vm, settings| vm.on_settings_changed(settings.as_ref()));
        airchecks.retention_input.changed(this, |vm, input| {
            let is_fine = input.trim().is_empty() || vm.retention_value().is_some();
            vm.retention_error
                .set(if is_fine { String::new() } else { retention_bounds("Entre", "et") });
        });
        let ticking = this.clone();
        airchecks.ticking.set(Some(clock.tick().subscribe(move |tick| {
            if let Some(vm) = ticking.upgrade() {
                vm.on_tick(tick);
            }
        })));
        airchecks
    }

    pub fn station_code(&self) -> &str {
        &self.options.station_code
    }

    pub fn can_edit_retention(&self) -> bool {
        self.options.can_edit_retention
    }

    pub fn retention_hint(&self) -> String {
        if self.can_edit_retention() {
            format!(
                "{}. Les piges plus anciennes sont supprimées sur le serveur à chaque heure ronde.",
                retention_bounds("De", "à")
            )
        } else {
            "Lecture seule : changer la rétention et la qualité demande le droit « Régler les piges ».".to_owned()
        }
    }

    pub fn quality_hint(&self) -> String {
        if self.can_edit_retention() {
            "Qualité appliquée à partir de la prochaine heure ronde ; les piges déjà enregistrées gardent leur qualité.".to_owned()
        } else {
            self.retention_hint()
        }
    }

    pub fn save_hint(&self) -> String {
        if self.can_edit_retention() {
            "Enregistrer la rétention et la qualité sur le serveur : l'une et l'autre s'appliquent à la prochaine heure ronde.".to_owned()
        } else {
            self.retention_hint()
        }
    }

    // ---- jours et heures

    pub fn hours(&self) -> Option<Vec<Hour>> {
        self.selected_day.with(|day| Some(day.as_ref()?.hours.to_vec()))
    }

    pub fn selected_day_title(&self) -> String {
        let title = self.selected_day.with(|day| Some(day.as_ref()?.title.clone()));
        title.unwrap_or_else(|| "Aucune journée".to_owned())
    }

    /// « Télécharger (3) » : le verbe et le nombre d'heures cochees.
    pub fn download_label(&self) -> String {
        match self.selected_count.get() {
            0 => "Télécharger".to_owned(),
            count => format!("Télécharger ({count})"),
        }
    }

    /// « 3 heures cochées · 165,0 Mo », ou ce qu'il faut faire.
    pub fn selection_text(&self) -> String {
        match self.selected_count.get() {
            0 => format!(
                "Cochez les heures à télécharger ({} : toute la journée).",
                shortcut_catalog::display("Ctrl+A")
            ),
            count => {
                let (s, size) = (plural(count), MediaImportQueue::size_label(self.selected_bytes.get()));
                format!("{count} heure{s} cochée{s} · {size}")
            }
        }
    }

    /// Contexte de l'en-tete : la station et ce que fait l'ecran.
    pub fn context(&self) -> String {
        format!("{} · l'antenne enregistrée heure par heure sur le serveur", self.station_code())
    }

    /// Pied : l'erreur de la derniere lecture, sinon la derniere information.
    pub fn footer_status(&self) -> String {
        if self.has_error() {
            self.error_text.get()
        } else {
            self.last_info.get()
        }
    }

    pub fn has_error(&self) -> bool {
        !self.error_text.with(String::is_empty)
    }

    /// Premier chargement : les preferences du poste, puis la liste.
    pub async fn load(&self) {
        self.is_loading.set(true);
        if !self.has_preferences.replace(true) {
            let saved = AircheckSettings::load(self.options.preferences.clone()).await.last_folder;
            // Un dossier choisi entre-temps l'emporte.
            if self.last_folder.get().is_none() {
                self.last_folder.set(saved);
            }
        }
        self.refresh().await;
    }

    /// Relit la liste et les reglages, une lecture a la fois. Les erreurs s'ecrivent, jamais dans une boite de dialogue.
    pub async fn refresh(&self) {
        if self.refreshing.replace(true) {
            return;
        }
        self.is_loading.set(true);
        let today = to_local((self.options.utc_now)()).date();
        let from = today - TimeDelta::days(i64::from(conventions::MAX_RETENTION_DAYS) + 1);
        let store = self.options.store.clone();
        let list = background(async move { store.list(from, today + TimeDelta::days(1)).await }).await;
        match list {
            Ok(list) => {
                self.apply(list, today);
                self.error_text.set("");
                self.is_unreachable.set(false);
                self.has_loaded.set(true);
                self.last_loaded_text
                    .set(time_text::hour_minute(to_local((self.options.utc_now)())));
            }
            Err(error) => {
                self.error_text
                    .set(match error.api().filter(|error| error.is_station_not_hosted()) {
                        // Le logger ne tourne qu'avec l'antenne : ce n'est pas une panne du serveur.
                        Some(error) => {
                            let reason = error.not_hosted_reason().map_or_else(|| ".".to_owned(), |why| format!(" ({why})."));
                            format!("Piges indisponibles : l'antenne de cette station ne tourne pas sur le serveur{reason}")
                        }
                        None => format!("Piges indisponibles : {error}"),
                    });
                self.is_unreachable.set(is_network_failure(&error));
            }
        }
        let store = self.options.store.clone();
        match background(async move { store.settings().await }).await {
            Ok(settings) => {
                self.settings.set(settings);
            }
            Err(error) if !self.has_error() => {
                self.error_text.set(format!("Rétention illisible : {error}"));
            }
            Err(_) => {}
        }
        self.last_refresh.set(Some((self.options.utc_now)()));
        self.since_refresh.set(TimeSpan::ZERO);
        self.is_loading.set(false);
        self.refreshing.set(false);
    }

    /// Fusionne une liste dans les journees affichees : les cases gardent leur coche, la journee choisie le reste.
    fn apply(&self, mut list: Vec<AircheckDayDto>, today: NaiveDate) {
        self.applying.set(true);
        list.sort_by_key(|day| std::cmp::Reverse(day.local_date));
        for (index, day) in self.days.to_vec().iter().enumerate().rev() {
            if !list.iter().any(|dto| dto.local_date == day.date) {
                self.days.remove(index);
                for hour in day.hours.to_vec() {
                    hour.is_selected.set(false);
                }
            }
        }
        let now_hour = to_local((self.options.utc_now)()).hour() as i32;
        for (index, dto) in list.iter().enumerate() {
            let known = self.days.with(|days| {
                days.iter()
                    .position(|day| day.date == dto.local_date)
                    .map(|at| (at, days[at].clone()))
            });
            let (day, is_new) = match known {
                Some((at, day)) => {
                    if at != index {
                        self.days.move_item(at, index);
                    }
                    (day, false)
                }
                None => (self.follow(AircheckDayViewModel::new(dto.local_date)), true),
            };
            if let Some(hour) = day.add_repeated(dto) {
                self.follow_hour(&hour);
            }
            day.apply(dto, today, self.station_code(), upcoming_from(dto, today, now_hour));
            if is_new {
                self.days.insert(index.min(self.days.len()), day);
            }
        }
        let is_shown = self.selected_day.get().is_some_and(|day| self.days.index_of(&day).is_some());
        if !is_shown {
            self.selected_day.set(self.days.get(0));
        }
        self.is_empty.set(self.days.is_empty());
        let recording = self
            .days
            .with(|days| days.iter().flat_map(|day| day.hours.to_vec()).find(|hour| hour.is_recording.get()));
        self.is_recording.set(recording.is_some());
        self.status_text.set(recording.map_or_else(
            || "ARRÊTÉ".to_owned(),
            |hour| format!("EN COURS : {} {}, {}", hour.date.format("%d/%m"), hour.label, hour.size_text()),
        ));
        self.applying.set(false);
        self.update_selection();
    }

    /// La selection se recompte quand une case se coche ou cesse d'etre telechargeable.
    fn follow(&self, day: Day) -> Day {
        for hour in day.hours.to_vec() {
            self.follow_hour(&hour);
        }
        day
    }

    fn follow_hour(&self, hour: &Hour) {
        for part in [&hour.is_selected, &hour.exists, &hour.is_recording] {
            part.changed(&self.this, |vm, _| vm.update_selection());
        }
    }

    fn update_selection(&self) {
        if self.applying.get() {
            return;
        }
        let selected = self.selected_hours();
        self.selected_bytes
            .set(selected.iter().map(|hour| hour.size_bytes.get()).sum::<i64>());
        self.selected_count.set(selected.len());
    }

    /// Heures cochees et telechargeables, toutes journees confondues, de la plus ancienne a la plus recente.
    pub fn selected_hours(&self) -> Vec<Hour> {
        self.oldest_first(|hour| hour.is_selected.get() && hour.can_download())
    }

    pub(crate) fn oldest_first(&self, keep: impl Fn(&Hour) -> bool) -> Vec<Hour> {
        self.days.with(|days| {
            let hours = days.iter().rev().flat_map(|day| day.hours.to_vec());
            hours.filter(|hour| keep(hour)).collect()
        })
    }

    fn on_tick(&self, tick: &Tick) {
        if !self.auto_refresh.get() {
            return;
        }
        self.since_refresh.set(self.since_refresh.get() + tick.delta);
        if self.since_refresh.get() >= Self::REFRESH_PERIOD {
            self.since_refresh.set(TimeSpan::ZERO);
            self.start_refresh();
        }
    }

    fn start_refresh(&self) {
        if let Some(this) = self.this.upgrade() {
            start(async move { this.refresh().await });
        }
    }

    /// Retour sur l'ecran : relit si la derniere lecture date de plus de quelques secondes.
    pub fn on_activated(&self) {
        let now = (self.options.utc_now)();
        let is_recent = self.last_refresh.get().is_some_and(|last| now - last < Self::ACTIVATION_THROTTLE);
        if !is_recent {
            self.start_refresh();
        }
    }

    fn has_downloadable(&self) -> bool {
        self.selected_day
            .with(|day| day.as_ref().is_some_and(|day| day.downloadable().next().is_some()))
    }

    /// Coche toutes les heures telechargeables de la journee affichee.
    fn select_all(&self) {
        if let Some(day) = self.selected_day.get() {
            day.downloadable().for_each(|hour| {
                hour.is_selected.set(true);
            });
        }
    }

    fn clear_selection(&self) {
        for day in self.days.to_vec() {
            for hour in day.hours.to_vec() {
                hour.is_selected.set(false);
            }
        }
    }

    // ---- telechargements

    pub fn has_downloads(&self) -> bool {
        !self.downloads.is_empty()
    }

    pub fn has_last_folder(&self) -> bool {
        self.last_folder
            .with(|folder| folder.as_ref().is_some_and(|folder| !folder.is_empty()))
    }

    /// Retient le dossier, sur ce poste.
    pub fn remember_folder(&self, folder: &str) {
        self.has_preferences.set(true);
        if self.last_folder.set(folder.to_owned()) {
            let settings = AircheckSettings {
                last_folder: Some(folder.to_owned()),
            };
            settings.save(&self.options.preferences);
        }
    }

    /// La raison, a cote des boutons ; vide si le compte peut telecharger.
    pub fn download_refusal(&self) -> String {
        if self.may_download.get() {
            String::new()
        } else {
            refusal(perm::PIGES_TELECHARGER)
        }
    }

    /// Une heure cochee : choix du fichier. Plusieurs : choix d'un dossier.
    async fn download_selected(&self) {
        let hours = self.selected_hours();
        let [hour] = &hours[..] else {
            if !hours.is_empty() {
                let title = format!("Dossier des {} piges à télécharger", hours.len());
                self.enqueue_to_folder(&hours, &title).await;
            }
            return;
        };
        let Some(file) = self.options.dialogs.save_file(Self::FILE_FILTER, &hour.file_name()).await else {
            self.last_info.set("Téléchargement annulé");
            return;
        };
        if let Some(folder) = folder_of(&file) {
            self.remember_folder(&folder);
        }
        self.enqueue(hour, file);
    }

    /// Toutes les heures disponibles de la journee affichee, dans un dossier.
    async fn download_day(&self) {
        let Some(day) = self.selected_day.get() else { return };
        let hours: Vec<_> = day.downloadable().collect();
        if !hours.is_empty() {
            self.enqueue_to_folder(&hours, &format!("Dossier des piges du {}", day.label)).await;
        }
    }

    async fn enqueue_to_folder(&self, hours: &[Hour], title: &str) {
        let last = self.last_folder.get();
        let Some(folder) = self.options.dialogs.pick_folder(title, last.as_deref()).await else {
            self.last_info.set("Téléchargement annulé");
            return;
        };
        self.remember_folder(&folder);
        let target = |hour: &Hour| Path::new(&folder).join(hour.file_name()).to_string_lossy().into_owned();
        let added = hours.iter().filter(|hour| self.enqueue(hour, target(hour))).count();
        if added > 0 {
            self.last_info.set(format!("{added} pige{} en file vers {folder}", plural(added)));
        }
    }

    /// Met une heure en file ; pas deux fois vers la meme cible tant que la premiere n'est pas finie.
    fn enqueue(&self, hour: &Hour, target_path: String) -> bool {
        if self.any_download(|item| !item.is_finished() && text::eq_ignore_case(&item.target_path, &target_path)) {
            return false;
        }
        self.downloads.push(AircheckDownloadItem::new(hour.clone(), target_path));
        self.pump();
        true
    }

    fn any_download(&self, wanted: impl Fn(&AircheckDownloadItem) -> bool) -> bool {
        self.downloads.with(|items| items.iter().any(|item| wanted(item)))
    }

    fn count(&self, state: AircheckDownloadState) -> usize {
        self.downloads
            .with(|items| items.iter().filter(|item| item.state.get() == state).count())
    }

    fn pump(&self) {
        let Some(this) = self.this.upgrade() else { return };
        if self.pumping.replace(true) {
            return;
        }
        while self.count(AircheckDownloadState::Downloading) < Self::PARALLELISM {
            let next = self.downloads.with(|items| items.iter().find(|item| item.is_pending()).cloned());
            let Some(item) = next else { break };
            item.state.set(AircheckDownloadState::Downloading);
            item.progress.set(0.0);
            let vm = this.clone();
            start(async move { vm.run(item).await });
        }
        self.pumping.set(false);
    }

    async fn run(&self, item: Rc<AircheckDownloadItem>) {
        let (transfer, handle) = abortable(self.transfer(&item));
        item.transfer.replace(Some(handle));
        let outcome = transfer.await;
        item.transfer.take();
        match outcome {
            Ok(Ok(state)) => {
                item.progress.set(1.0);
                if state == AircheckDownloadState::AlreadyThere {
                    item.message.set("déjà sur le poste, même taille : rien à refaire");
                } else {
                    item.message.set("");
                    self.last_info.set(format!("{} enregistré dans {}", item.file_name, item.folder()));
                }
                item.state.set(state);
                item.source.is_selected.set(false);
            }
            Err(_) | Ok(Err(Error::Timeout(_))) => {
                item.message.set("fichier partiel gardé : relancer reprend là où il s'est arrêté");
                item.state.set(AircheckDownloadState::Cancelled);
            }
            Ok(Err(error)) => {
                item.message.set(error.to_string());
                item.state.set(AircheckDownloadState::Error);
            }
        }
        self.pump();
    }

    async fn transfer(&self, item: &Rc<AircheckDownloadItem>) -> Result<AircheckDownloadState> {
        let (target, size) = (item.target(), item.size_bytes);
        let is_there =
            blocking(move || size > 0 && std::fs::metadata(target).is_ok_and(|file| file.is_file() && file.len() as i64 == size));
        if is_there.await == Some(true) {
            return Ok(AircheckDownloadState::AlreadyThere);
        }
        let reported = item.clone();
        let received = Inbox::new(move |value: f64| reported.report(value));
        let progress: Progress<f64> = Arc::new(received.sender());
        let (store, date, hour, target) = (self.options.store.clone(), item.date, item.hour, item.target());
        background(async move { store.download(date, hour, &target, Some(&progress)).await }).await?;
        Ok(AircheckDownloadState::Done)
    }

    /// Une ligne en attente sort de la file ; un transfert en cours s'interrompt, et son fichier partiel reste pour une reprise.
    fn cancel_download(&self, item: &AircheckDownloadItem) {
        if item.is_pending() {
            item.state.set(AircheckDownloadState::Cancelled);
            self.pump();
        } else if item.is_active() {
            item.interrupt();
        }
    }

    pub fn cancel_all_downloads(&self) {
        let items = self.downloads.to_vec();
        for item in items.iter().filter(|item| item.is_pending()) {
            item.state.set(AircheckDownloadState::Cancelled);
        }
        for item in items.iter().filter(|item| item.is_active()) {
            item.interrupt();
        }
    }

    /// « 2 en cours · 1 en attente · 3 terminés ».
    pub fn downloads_summary(&self) -> String {
        use AircheckDownloadState::{AlreadyThere, Cancelled, Done, Downloading, Error, Pending};
        let parts = [
            (Downloading, "en cours", false),
            (Pending, "en attente", false),
            (Done, "terminé", true),
            (AlreadyThere, "déjà là", false),
            (Error, "erreur", true),
            (Cancelled, "annulé", true),
        ];
        let written = parts.into_iter().filter_map(|(state, word, agrees)| match self.count(state) {
            0 => None,
            count => Some(format!("{count} {word}{}", if agrees { plural(count) } else { "" })),
        });
        written.collect::<Vec<_>>().join(" · ")
    }

    pub fn has_active_downloads(&self) -> bool {
        self.any_download(|item| !item.is_finished())
    }

    /// Fermeture du poste pendant des telechargements : ils seraient annules. Rien n'est perdu, le choix sur est de continuer.
    pub async fn confirm_close(&self) -> bool {
        if !self.has_active_downloads() {
            return true;
        }
        let question = ConfirmRequest::normal(
            "Fermer le poste et annuler les téléchargements de piges ?",
            "Les téléchargements en cours ou en attente s'arrêtent ; les fichiers partiels restent sur le poste et reprennent au prochain téléchargement.",
            "Fermer et annuler",
        );
        let is_confirmed = self
            .options
            .dialogs
            .confirm(question.or_else("Continuer les téléchargements"))
            .await;
        if is_confirmed {
            self.cancel_all_downloads();
        }
        is_confirmed
    }

    /// Le dernier dossier de telechargement, dans le gestionnaire de fichiers.
    fn open_folder(&self) {
        let Some(folder) = self.last_folder.get() else { return };
        if !self.options.folders.as_ref().is_some_and(|folders| folders.open_folder(&folder)) {
            self.last_info.set(format!("Dossier impossible à ouvrir : {folder}"));
        }
    }

    // ---- retention et qualite

    /// Valeur saisie si elle est valide.
    pub fn retention_value(&self) -> Option<i32> {
        let days = self.retention_input.with(|input| input.trim().parse().ok())?;
        conventions::is_valid_retention(days).then_some(days)
    }

    /// Debits proposes, du plus leger au plus lourd.
    pub fn bitrate_choices(&self) -> Vec<Rc<AircheckBitrateChoice>> {
        let choice = |&kbps: &i32| {
            let word = match kbps {
                64 => " (voix)",
                128 => " (recommandé)",
                192 => " (haute qualité)",
                320 => " (maximum)",
                _ => "",
            };
            Rc::new(AircheckBitrateChoice {
                kbps,
                label: format!("{kbps} kb/s{word}"),
                hour_text: format!("≈ {} Mo par heure", hour_megabytes(kbps)),
            })
        };
        conventions::BITRATE_CHOICES.iter().map(choice).collect()
    }

    pub fn bitrate_value(&self) -> Option<i32> {
        self.selected_bitrate.with(|choice| Some(choice.as_ref()?.kbps))
    }

    /// Le debit choisi sur la retention saisie, sinon celle du serveur.
    pub fn bitrate_estimate(&self) -> String {
        let Some(kbps) = self.bitrate_value() else {
            return String::new();
        };
        let of_server = || self.settings.with(|settings| Some(settings.as_ref()?.retention_days));
        let days = self.retention_value().or_else(of_server).unwrap_or(Self::ASSUMED_RETENTION_DAYS);
        Self::estimate_text(kbps, days)
    }

    /// « 128 kb/s ≈ 58 Mo par heure · 41 Go pour 30 jours ».
    pub fn estimate_text(kbps: i32, days: i32) -> String {
        let gigabytes = (f64::from(kbps) * 1000.0 / 8.0 * 3600.0 * 24.0 * f64::from(days) / 1e9).round();
        let megabytes = hour_megabytes(kbps);
        let s = if days > 1 { "s" } else { "" };
        format!("{kbps} kb/s ≈ {megabytes} Mo par heure · {gigabytes} Go pour {days} jour{s}")
    }

    /// « Rétention : 30 jours · 128 kb/s · 612 fichiers · 17,2 Go ».
    pub fn retention_line(&self) -> String {
        self.settings.with(|settings| {
            let Some(settings) = settings else {
                return String::new();
            };
            let (days, kbps) = (settings.retention_days, settings.bitrate_kbps);
            let s = if days > 1 { "s" } else { "" };
            let used = MediaImportQueue::size_label(settings.used_bytes);
            format!("Rétention : {days} jour{s} · {kbps} kb/s · {} · {used}", files_kept(settings))
        })
    }

    /// « 612 fichiers · 17,2 Go utilisés · 410 Go libres · /var/lib/radio-server/logger/DEMO ».
    pub fn usage_line(&self) -> String {
        self.settings.with(|settings| {
            let Some(settings) = settings else {
                return String::new();
            };
            let used = MediaImportQueue::size_label(settings.used_bytes);
            let free = match settings.free_bytes {
                bytes @ 0.. => format!(" · {} libres", MediaImportQueue::size_label(bytes)),
                _ => String::new(),
            };
            format!("{} · {used} utilisés{free} · {}", files_kept(settings), settings.root_directory)
        })
    }

    fn on_settings_changed(&self, settings: Option<&AircheckSettingsDto>) {
        let Some(settings) = settings else { return };
        self.retention_input.set(settings.retention_days.to_string());
        let choices = self.bitrate_choices();
        self.selected_bitrate
            .set(choices.into_iter().find(|choice| choice.kbps == settings.bitrate_kbps));
        self.retention_error.set("");
    }

    /// Ce qui differe du serveur : (retention, qualite).
    fn changes(&self, days: i32) -> (bool, bool) {
        let bitrate = self.bitrate_value();
        self.settings.with(|settings| {
            let settings = settings.as_ref();
            let retention = Some(days) != settings.map(|s| s.retention_days);
            (retention, bitrate.is_some() && bitrate != settings.map(|s| s.bitrate_kbps))
        })
    }

    /// Un seul Enregistrer pour les deux reglages : la retention saisie doit etre valide, et l'une des deux valeurs differer du serveur.
    fn can_save_retention(&self) -> bool {
        self.can_edit_retention()
            && self
                .retention_value()
                .is_some_and(|days| matches!(self.changes(days), (true, _) | (_, true)))
    }

    /// Un seul envoi, applique par le serveur a la prochaine heure ronde. Un refus s'ecrit a cote du champ.
    async fn save_retention(&self) {
        let Some(days) = self.retention_value() else { return };
        let (bitrate, changes) = (self.bitrate_value(), self.changes(days));
        self.is_saving_retention.set(true);
        let store = self.options.store.clone();
        match background(async move { store.save_settings(days, bitrate).await }).await {
            Ok(saved) => {
                self.settings.set(saved);
                let kbps = bitrate.unwrap_or_default();
                let retention = format!("{days} jour{}", if days > 1 { "s" } else { "" });
                self.last_info.set(match changes {
                    (true, true) => format!(
                        "Rétention {retention} et qualité {kbps} kb/s enregistrées — appliquées sur le serveur à la prochaine heure ronde ; les piges déjà enregistrées gardent leur qualité"
                    ),
                    (false, true) => format!(
                        "Qualité enregistrée : {kbps} kb/s — appliquée sur le serveur à partir de la prochaine heure ronde ; les piges déjà enregistrées gardent leur qualité"
                    ),
                    _ => format!("Rétention enregistrée : {retention} — appliquée sur le serveur à la prochaine heure ronde"),
                });
            }
            Err(error) => {
                self.retention_error.set(error.to_string());
            }
        }
        self.is_saving_retention.set(false);
    }

    /// Plus de relecture periodique.
    pub fn dispose(&self) {
        drop(self.ticking.take());
    }
}

/// « Votre compte n'a pas le droit « … » sur cette station. »
pub(crate) fn refusal(permission: &str) -> String {
    format!(
        "Votre compte n'a pas le droit « {} » sur cette station.",
        permission_catalog::label_of(permission)
    )
}

fn retention_bounds(from: &str, to: &str) -> String {
    format!(
        "{from} {} {to} {} jours",
        conventions::MIN_RETENTION_DAYS,
        conventions::MAX_RETENTION_DAYS
    )
}

/// MP3 a debit constant, en Mo decimaux arrondis.
fn hour_megabytes(kbps: i32) -> f64 {
    (f64::from(kbps) * 1000.0 / 8.0 * 3600.0 / 1e6).round()
}

fn files_kept(settings: &AircheckSettingsDto) -> String {
    let count = settings.files_kept;
    format!("{count} fichier{}", if count > 1 { "s" } else { "" })
}

/// Premiere heure « à venir » d'une journee : apres l'heure en cours d'enregistrement (l'horloge du serveur fait foi), sinon apres l'heure du poste ; aucune
/// pour une journee passee, toutes pour une journee future.
fn upcoming_from(dto: &AircheckDayDto, today: NaiveDate, now_hour: i32) -> i32 {
    if dto.local_date < today {
        24
    } else if dto.local_date > today {
        0
    } else {
        let recording = dto.hours.iter().find(|hour| hour.is_recording);
        let recording = recording.map(|hour| match hour.hour {
            conventions::REPEATED_HOUR => day::repeated_hour(dto).unwrap_or(now_hour),
            hour => hour,
        });
        recording.unwrap_or(now_hour) + 1
    }
}

pub(crate) fn folder_of(file: &str) -> Option<String> {
    let full = std::path::absolute(file).ok()?;
    Some(full.parent()?.to_string_lossy().into_owned())
}

/// Aucune reponse du serveur, plutot qu'un refus.
pub fn is_network_failure(error: &Error) -> bool {
    use std::io::ErrorKind as Kind;

    match error {
        Error::Io(error) => matches!(
            error.kind(),
            Kind::ConnectionRefused
                | Kind::ConnectionReset
                | Kind::ConnectionAborted
                | Kind::NotConnected
                | Kind::BrokenPipe
                | Kind::HostUnreachable
                | Kind::NetworkUnreachable
                | Kind::NetworkDown
                | Kind::TimedOut
        ),
        error => error.is_http() || matches!(error, Error::Timeout(_)),
    }
}
