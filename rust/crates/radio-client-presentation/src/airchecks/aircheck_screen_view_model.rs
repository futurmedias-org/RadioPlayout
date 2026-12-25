use std::{
    cell::{Cell, RefCell},
    fmt,
    path::Path,
    rc::{Rc, Weak},
    sync::Arc,
};

use chrono::NaiveDateTime;
use futures_util::future::{AbortHandle, abortable};
use radio_audio::TimeSpan;
use radio_client_core::{Progress, aircheck_store::AircheckStore, cue_store::CueAudition};
use radio_contracts::{DateTime, perm};
use radio_ui::{
    bindable,
    model::{Command, Observable},
};

use super::{
    AircheckListenFile, AircheckListenRequest, AircheckListenSource, CachedAircheckListenSource, DemoAircheckListenSource, aircheck_media,
};
use crate::{
    abstractions::{Answer, Inbox, blocking, start},
    local_time::plus,
    services::{DialogService, Tick},
    session::StationSession,
    shell::{
        PaletteCommand, Screen, ScreenSite, ScreenViewModel, ShellViewModel,
        screen_keys::{is, press},
        shortcut_map::normalize,
    },
    shortcuts::{KeyChord, KeyModifiers, KeyUse, ShortcutScope, shortcut_catalog},
    view_models::{
        AircheckDayViewModel, AircheckHourViewModel, AircheckOptions, AircheckViewModel, ListenVolumeViewModel,
        aircheck_view_model::{folder_of, is_network_failure, refusal},
        time_text,
    },
};

type Hour = Rc<AircheckHourViewModel>;

/// D'ou viennent les piges et leur son.
pub struct AircheckScreenOptions {
    pub store: Arc<dyn AircheckStore>,
    pub listen: Rc<dyn AircheckListenSource>,
    /// `None` : aucune sortie casque sur ce poste.
    pub audition: Option<Arc<dyn CueAudition>>,
    pub utc_now: Rc<dyn Fn() -> DateTime>,
}

impl AircheckScreenOptions {
    /// Demonstration : une heure synthetisee ; antenne reliee : une copie des piges du serveur.
    pub fn of(site: &ScreenSite) -> Self {
        let session = &site.session;
        let listen: Rc<dyn AircheckListenSource> = if session.is_demo {
            Rc::new(DemoAircheckListenSource::new(site.data_dir.join("demo-media")))
        } else {
            let cache = site.data_dir.join("cache").join("piges");
            Rc::new(CachedAircheckListenSource::new(session.airchecks.clone(), cache))
        };
        Self {
            store: session.airchecks.clone(),
            listen,
            audition: session.studio().map(|studio| studio.pfl_audition.clone()),
            utc_now: Rc::new(DateTime::utc_now),
        }
    }
}

/// Ecran Piges : les heures d'antenne enregistrees sur le serveur, jour par jour, l'ecoute au casque d'une heure (jamais a l'antenne), un extrait a exporter et
/// les telechargements d'heures entieres. La retention et la qualite sont des reglages du serveur : l'ecran les lit et renvoie a son administration.
pub struct AircheckScreenViewModel {
    base: ScreenViewModel,
    this: Weak<Self>,
    session: Rc<StationSession>,
    dialogs: Rc<dyn DialogService>,
    shell: Weak<ShellViewModel>,
    source: Rc<dyn AircheckListenSource>,
    audition: Option<Arc<dyn CueAudition>>,
    owns_audition: Cell<bool>,
    has_started: Cell<bool>,
    /// L'ecoute en preparation ; la suivante l'interrompt.
    preparation: RefCell<Option<AbortHandle>>,

    pub airchecks: Rc<AircheckViewModel>,

    pub listen_hour: Observable<Option<Hour>>,
    pub listen_file: Observable<Option<AircheckListenFile>>,
    pub is_preparing: Observable<bool>,
    pub prepare_progress: Observable<f64>,
    pub prepare_text: Observable<String>,
    pub is_playing: Observable<bool>,
    pub position_ms: Observable<i32>,
    /// Derniere information de l'ecoute ou de l'extrait, ecrite sous le lecteur.
    pub player_status: Observable<String>,
    pub player_status_is_error: Observable<bool>,
    pub excerpt_start_ms: Observable<Option<i32>>,
    pub excerpt_end_ms: Observable<Option<i32>>,
    /// Volet des touches (F1).
    pub show_keys: Observable<bool>,
    pub keys: Vec<Rc<KeyUse>>,

    pub open_admin_command: Command,
    pub previous_day_command: Command,
    pub next_day_command: Command,
    pub listen_command: Command,
    pub toggle_play_command: Command,
    pub rewind_command: Command,
    pub forward_command: Command,
    pub to_start_command: Command,
    pub seek_command: Command,
    pub mark_in_command: Command,
    pub mark_out_command: Command,
    pub clear_excerpt_command: Command,
    pub export_excerpt_command: Command,
    pub toggle_keys_command: Command,
}

bindable!(AircheckScreenViewModel: ScreenViewModel, IScreenKeyHandler {
    airchecks, fn listen_volume, fn is_demo, fn station_line, fn can_open_server_admin, fn server_admin_hint, open_admin_command, fn is_offline,
    fn has_days, fn show_loading, fn show_content, fn show_empty, fn show_error, fn show_offline, fn show_offline_banner, fn offline_text, fn error_text,
    fn day_title, previous_day_command, next_day_command, listen_hour, is_preparing, prepare_progress, prepare_text, is_playing, position_ms,
    player_status, player_status_is_error, fn has_listen, fn can_listen_controls, fn duration_ms, fn position_text, fn duration_text, fn remaining_text,
    fn clock_text, fn listen_title, fn listen_subtitle, fn play_label, fn play_icon_key, fn may_listen, listen_command, toggle_play_command,
    rewind_command, forward_command, to_start_command, seek_command, excerpt_start_ms, excerpt_end_ms, fn excerpt_start_value, fn excerpt_end_value,
    fn has_excerpt, fn can_export, fn excerpt_text, mark_in_command, mark_out_command, clear_excerpt_command, export_excerpt_command, show_keys,
    toggle_keys_command, keys, fn keys_title, fn has_active_downloads, ..base
});

impl fmt::Debug for AircheckScreenViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "AircheckScreenViewModel({:?})", self.airchecks)
    }
}

impl AircheckScreenViewModel {
    /// Pas des fleches (regle T6) : ← → 30 s, Maj ×10 (5 min), Ctrl ÷10 (3 s).
    pub const STEP_MS: i32 = 30_000;

    pub fn new(site: &ScreenSite) -> Rc<Self> {
        Self::with(site, AircheckScreenOptions::of(site))
    }

    pub fn with(site: &ScreenSite, options: AircheckScreenOptions) -> Rc<Self> {
        let session = site.session.clone();
        let airchecks = AircheckViewModel::new(
            AircheckOptions {
                store: options.store,
                dialogs: site.dialogs.clone(),
                station_code: session.station_code.clone(),
                can_edit_retention: false,
                preferences: site.data_dir.join("airchecks.json"),
                folders: site.folders.clone(),
                utc_now: options.utc_now,
            },
            &*site.clock,
        );
        airchecks.auto_refresh.set(false);
        let screen = Rc::new_cyclic(|this: &Weak<Self>| Self {
            base: ScreenViewModel::new("piges", "Piges", "Icon.archive"),
            this: this.clone(),
            dialogs: site.dialogs.clone(),
            shell: site.shell.clone(),
            source: options.listen,
            audition: options.audition,
            owns_audition: Cell::default(),
            has_started: Cell::default(),
            preparation: RefCell::default(),
            airchecks,
            listen_hour: Observable::default(),
            listen_file: Observable::default(),
            is_preparing: Observable::default(),
            prepare_progress: Observable::default(),
            prepare_text: Observable::default(),
            is_playing: Observable::default(),
            position_ms: Observable::default(),
            player_status: Observable::default(),
            player_status_is_error: Observable::default(),
            excerpt_start_ms: Observable::default(),
            excerpt_end_ms: Observable::default(),
            show_keys: Observable::default(),
            keys: shortcut_catalog::keys_in(ShortcutScope::AircheckScreen),
            open_admin_command: Command::new(this, |screen: &Self| {
                if let Some(shell) = screen.shell.upgrade() {
                    shell.open_admin();
                }
            })
            .when(this, Self::can_open_server_admin),
            previous_day_command: Command::new(this, |screen: &Self| screen.step_day(1)).when(this, |screen| screen.other_day(1).is_some()),
            next_day_command: Command::new(this, |screen: &Self| screen.step_day(-1)).when(this, |screen| screen.other_day(-1).is_some()),
            listen_command: Command::future_with(this, |screen: Rc<Self>, hour: Option<Hour>| async move {
                if let Some(hour) = hour {
                    screen.listen(&hour).await;
                }
            }),
            toggle_play_command: Command::new(this, Self::toggle_play),
            rewind_command: Command::new(this, |screen: &Self| screen.seek_by(-Self::STEP_MS)),
            forward_command: Command::new(this, |screen: &Self| screen.seek_by(Self::STEP_MS)),
            to_start_command: Command::new(this, |screen: &Self| screen.seek_to(0.0)),
            seek_command: Command::with(this, Self::seek_to),
            mark_in_command: Command::new(this, Self::mark_in),
            mark_out_command: Command::new(this, Self::mark_out),
            clear_excerpt_command: Command::new(this, Self::clear_excerpt),
            export_excerpt_command: Command::future(this, |screen: Rc<Self>| async move { screen.export_excerpt().await }),
            toggle_keys_command: Command::new(this, |screen: &Self| {
                screen.show_keys.set(!screen.show_keys.get());
            }),
            session,
        });
        screen.refresh_rights();
        screen.session.access_changed.on(&screen.this, |screen, ()| screen.refresh_rights());
        site.clock.tick().on(&screen.this, Self::on_tick);
        screen
    }

    fn refresh_rights(&self) {
        self.airchecks.may_download.set(self.session.can(perm::PIGES_TELECHARGER));
    }

    /// Volume de l'ecoute d'une pige : celui de la pre-ecoute, meme bus casque.
    pub fn listen_volume(&self) -> Option<Rc<ListenVolumeViewModel>> {
        self.session.listening().map(|listening| listening.pfl.clone())
    }

    pub fn is_demo(&self) -> bool {
        self.session.is_demo
    }

    pub fn station_line(&self) -> String {
        if self.is_demo() {
            "Radio Démo · l'antenne enregistrée heure par heure (démonstration)".to_owned()
        } else {
            let station = self.session.main.station_name.get();
            format!("{station} · l'antenne enregistrée heure par heure sur le serveur")
        }
    }

    pub fn can_open_server_admin(&self) -> bool {
        self.session.can_open_admin() && self.session.api_base.is_some()
    }

    pub fn server_admin_hint(&self) -> &'static str {
        if self.can_open_server_admin() {
            "La rétention et la qualité des piges sont des réglages du serveur : elles se changent dans l'administration du serveur (navigateur)."
        } else if self.is_demo() {
            "Rétention et qualité des piges : réglées dans l'administration du serveur (indisponible en démonstration)."
        } else {
            "Rétention et qualité des piges : réglées dans l'administration du serveur, avec le droit de le faire."
        }
    }

    // ---- chargement et etats

    /// Premier chargement, une fois.
    pub fn ensure_loaded(&self) {
        if !self.has_started.replace(true) {
            let airchecks = self.airchecks.clone();
            start(async move { airchecks.load().await });
        }
    }

    /// Le serveur ne repond pas : liaison perdue, ou aucune reponse a la derniere lecture.
    pub fn is_offline(&self) -> bool {
        self.airchecks.is_unreachable.get() || (!self.session.is_demo && self.session.main.is_server_chip_alert())
    }

    pub fn has_days(&self) -> bool {
        !self.airchecks.days.is_empty()
    }

    pub fn show_loading(&self) -> bool {
        let airchecks = &self.airchecks;
        airchecks.is_loading.get() && !airchecks.has_loaded.get() && !self.has_days() && !airchecks.has_error()
    }

    pub fn show_content(&self) -> bool {
        self.has_days()
    }

    pub fn show_empty(&self) -> bool {
        self.airchecks.has_loaded.get() && !self.has_days() && !self.airchecks.has_error() && !self.is_offline()
    }

    pub fn show_error(&self) -> bool {
        !self.has_days() && self.airchecks.has_error() && !self.is_offline()
    }

    pub fn show_offline(&self) -> bool {
        !self.has_days() && self.is_offline()
    }

    /// Hors serveur avec une liste deja lue : elle reste lisible sous un bandeau.
    pub fn show_offline_banner(&self) -> bool {
        self.has_days() && self.is_offline()
    }

    pub fn offline_text(&self) -> String {
        match self.airchecks.last_loaded_text.get() {
            at if at.is_empty() => {
                "Serveur injoignable : les piges sont enregistrées sur le serveur. Elles s'affichent dès que la liaison revient ; les fichiers déjà téléchargés restent sur ce poste."
                    .to_owned()
            }
            at => format!(
                "Serveur injoignable : liste lue à {at}. Les piges sont sur le serveur ; écoute et téléchargements reprennent dès que la liaison revient."
            ),
        }
    }

    pub fn error_text(&self) -> String {
        self.airchecks.error_text.get()
    }

    // ---- jours et heures

    pub fn day_title(&self) -> String {
        self.airchecks.selected_day_title()
    }

    /// Les journees sont rangees de la plus recente a la plus ancienne.
    fn other_day(&self, step: isize) -> Option<Rc<AircheckDayViewModel>> {
        let day = self.airchecks.selected_day.get()?;
        let at = self.airchecks.days.index_of(&day)?;
        self.airchecks.days.get(at.checked_add_signed(step)?)
    }

    fn step_day(&self, step: isize) {
        if let Some(day) = self.other_day(step) {
            self.airchecks.selected_day.set(day);
        }
    }

    /// Heure precedente (Alt+↑) ou suivante (Alt+↓) de celle ecoutee, depuis son debut ; la journee suit.
    pub fn step_hour(&self, delta: isize) {
        let all = self.airchecks.oldest_first(|hour| hour.can_download());
        let Some(last) = all.len().checked_sub(1) else { return };
        let at = self.listen_hour.get().and_then(|hour| all.iter().position(|other| *other == hour));
        let next = match at {
            Some(at) => at.saturating_add_signed(delta).min(last),
            None if delta > 0 => 0,
            None => last,
        };
        if Some(next) == at {
            return;
        }
        let hour = all[next].clone();
        if let Some(day) = hour.day() {
            self.airchecks.selected_day.set(day);
        }
        self.start_listening(hour);
    }

    // ---- ecoute au casque, jamais a l'antenne

    pub fn has_listen(&self) -> bool {
        self.listen_hour.with(Option::is_some)
    }

    pub fn can_listen_controls(&self) -> bool {
        self.listen_file.with(Option::is_some) && !self.is_preparing.get()
    }

    pub fn duration_ms(&self) -> i32 {
        self.listen_file
            .with(|file| file.as_ref().map_or(3_600_000, |file| file.duration_ms))
    }

    pub fn position_text(&self) -> String {
        time_text::duration_ms(self.position_ms.get().into())
    }

    pub fn duration_text(&self) -> String {
        time_text::duration_ms(self.duration_ms().into())
    }

    pub fn remaining_text(&self) -> String {
        let left = self.duration_ms().saturating_sub(self.position_ms.get()).max(0);
        format!("−{}", time_text::duration_ms(left.into()))
    }

    /// Heure d'antenne a la position d'ecoute : ce qui passait a ce moment-la.
    pub fn clock_text(&self) -> String {
        match self.listen_hour.get() {
            Some(hour) => air_time(&hour, self.position_ms.get()),
            None => "--:--:--".to_owned(),
        }
    }

    pub fn listen_title(&self) -> String {
        match self.listen_hour.get() {
            Some(hour) => {
                let (day, next) = (AircheckDayViewModel::title_of(hour.date), (hour.hour + 1) % 24);
                format!("{day} · {:02}h → {next:02}h", hour.hour)
            }
            None => "Aucune pige à l'écoute".to_owned(),
        }
    }

    pub fn listen_subtitle(&self) -> String {
        let Some(hour) = self.listen_hour.get() else {
            return "Cliquez une heure enregistrée pour l'écouter au casque (jamais à l'antenne).".to_owned();
        };
        self.listen_file.with(|file| match file {
            Some(file) if file.is_simulated => "Démonstration : heure synthétisée sur ce poste, au casque".to_owned(),
            Some(_) => format!("{} · au casque", hour.file_name()),
            None => "Préparation de l'écoute…".to_owned(),
        })
    }

    pub fn play_label(&self) -> &'static str {
        if self.is_playing.get() { "Pause" } else { "Écouter" }
    }

    pub fn play_icon_key(&self) -> &'static str {
        if self.is_playing.get() { "Icon.pause" } else { "Icon.play" }
    }

    pub fn may_listen(&self) -> bool {
        self.session.can(perm::PIGES_ECOUTER)
    }

    fn start_listening(&self, hour: Hour) {
        if let Some(this) = self.this.upgrade() {
            start(async move { this.listen(&hour).await });
        }
    }

    /// Une heure se prepare (copie dans le cache du poste, ou synthese) puis s'ecoute depuis son debut.
    pub async fn listen(&self, hour: &Hour) {
        if !self.may_listen() {
            self.airchecks.error_text.set(refusal(perm::PIGES_ECOUTER));
            return;
        }
        if !hour.can_download() {
            let reason = if hour.is_recording.get() {
                format!(
                    "{:02}h est encore à l'antenne : elle s'écoute à la prochaine heure ronde.",
                    hour.hour
                )
            } else {
                format!("{:02}h : {}, rien à écouter.", hour.hour, hour.state_text())
            };
            self.set_status(reason, false);
            return;
        }
        self.pause();
        if let Some(old) = self.listen_hour.get() {
            old.is_listening.set(false);
        }
        self.listen_hour.set(hour.clone());
        hour.is_listening.set(true);
        self.listen_file.set(None);
        self.clear_excerpt();
        self.position_ms.set(0);
        self.is_preparing.set(true);
        self.prepare_progress.set(0.0);
        self.prepare_text.set(if self.is_demo() {
            "Préparation de l'écoute (démonstration)…"
        } else {
            "Copie de la pige sur ce poste…"
        });
        self.set_status("", false);

        let (screen, asked) = (self.this.clone(), hour.clone());
        let received = Inbox::new(move |part: f64| {
            let screen = screen.upgrade().filter(|screen| screen.listen_hour.get().as_ref() == Some(&asked));
            if let Some(screen) = screen {
                screen.prepare_progress.set(part);
            }
        });
        let progress: Progress<f64> = Arc::new(received.sender());
        let request = AircheckListenRequest {
            date: hour.date,
            hour: hour.hour,
            file_name: hour.file_name(),
            size_bytes: hour.size_bytes.get(),
        };
        let (preparation, handle) = abortable(self.source.prepare(request, progress));
        if let Some(previous) = self.preparation.replace(Some(handle)) {
            previous.abort();
        }
        // Une autre heure a ete demandee : c'est elle qui montre ses etats.
        let Ok(prepared) = preparation.await else { return };
        self.is_preparing.set(false);
        self.prepare_text.set("");
        match prepared {
            Ok(file) => {
                self.listen_file.set(file);
                self.play();
            }
            Err(error) if is_network_failure(&error) => self.set_status("Écoute impossible : serveur injoignable.", true),
            Err(error) => self.set_status(format!("Écoute impossible : {error}"), true),
        }
    }

    /// Écouter / pause (Espace).
    fn toggle_play(&self) {
        if self.is_playing.get() {
            self.pause();
        } else if self.listen_file.with(Option::is_some) {
            self.play();
        } else {
            let last = || self.airchecks.selected_day.get()?.downloadable().last().cloned();
            if let Some(hour) = self.listen_hour.get().or_else(last) {
                self.start_listening(hour);
            }
        }
    }

    fn play(&self) {
        let Some(file) = self.listen_file.get() else { return };
        if !self.audition.as_ref().is_some_and(|audition| audition.is_available()) {
            self.set_status("Écoute indisponible : aucune sortie casque sur ce poste.", true);
            return;
        }
        if self.position_ms.get() >= file.duration_ms - 200 {
            self.position_ms.set(0);
        }
        if self.play_from_here(&file) {
            self.owns_audition.set(true);
            self.is_playing.set(true);
        }
    }

    fn play_from_here(&self, file: &AircheckListenFile) -> bool {
        let Some(audition) = &self.audition else { return false };
        match audition.play(&file.path.to_string_lossy(), self.position_ms.get(), None, 0.0) {
            Ok(()) => true,
            Err(error) => {
                self.set_status(format!("Écoute impossible : {error}"), true);
                false
            }
        }
    }

    /// La pre-ecoute, tant qu'elle joue.
    fn playing(&self) -> Option<&dyn CueAudition> {
        self.audition.as_deref().filter(|audition| audition.is_playing())
    }

    fn heard_position(&self, audition: &dyn CueAudition) -> i32 {
        audition.position_ms().clamp(0, self.duration_ms().max(0))
    }

    /// Met l'ecoute en pause ; la position reste.
    pub fn pause(&self) {
        if !self.is_playing.get() {
            return;
        }
        if self.owns_audition.replace(false) {
            if let Some(audition) = self.playing() {
                self.position_ms.set(self.heard_position(audition));
            }
            if let Some(audition) = &self.audition {
                audition.stop();
            }
        }
        self.is_playing.set(false);
    }

    /// Deplace la position (fleches) ; l'ecoute continue de la nouvelle position.
    pub fn seek_by(&self, delta_ms: i32) {
        self.seek_to(f64::from(self.position_ms.get()) + f64::from(delta_ms));
    }

    /// Position absolue (clic sur la frise, Origine), bornee a la pige.
    pub fn seek_to(&self, ms: f64) {
        let Some(file) = self.listen_file.get() else { return };
        self.position_ms
            .set(ms.clamp(0.0, f64::from(file.duration_ms - 500).max(0.0)) as i32);
        if self.is_playing.get() {
            self.play_from_here(&file);
        }
    }

    fn on_tick(&self, _tick: &Tick) {
        if !self.is_playing.get() || self.audition.is_none() {
            return;
        }
        if let Some(audition) = self.playing() {
            self.position_ms.set(self.heard_position(audition));
            return;
        }
        // Fin de la pige, ou un autre ecran a pris la pre-ecoute : l'ecoute s'arrete, la position reste.
        if self.duration_ms() - self.position_ms.get() < 1500 {
            self.position_ms.set(self.duration_ms());
        }
        self.owns_audition.set(false);
        self.is_playing.set(false);
    }

    // ---- extrait

    /// Bornes pour la frise ; −1 : non posee.
    pub fn excerpt_start_value(&self) -> f64 {
        self.excerpt_start_ms.get().map_or(-1.0, f64::from)
    }

    pub fn excerpt_end_value(&self) -> f64 {
        self.excerpt_end_ms.get().map_or(-1.0, f64::from)
    }

    pub fn has_excerpt(&self) -> bool {
        self.excerpt_start_ms.get().or(self.excerpt_end_ms.get()).is_some()
    }

    /// Ce qui peut s'exporter : le fichier, le debut et la fin.
    fn excerpt(&self) -> Option<(AircheckListenFile, i32, i32)> {
        let (start, end) = (self.excerpt_start_ms.get()?, self.excerpt_end_ms.get()?);
        (end > start).then_some((self.listen_file.get()?, start, end))
    }

    pub fn can_export(&self) -> bool {
        self.excerpt().is_some()
    }

    /// « Extrait : 12:30 → 15:00 · 2:30 (10:12:30 → 10:15:00) », ou ce qu'il faut faire.
    pub fn excerpt_text(&self) -> String {
        let written = |ms: i32| time_text::duration_ms(ms.into());
        match (self.excerpt_start_ms.get(), self.excerpt_end_ms.get()) {
            (None, None) => "Aucun extrait : I pose le début, O la fin, à la position d'écoute.".to_owned(),
            (Some(start), None) => format!("Extrait depuis {} : posez la fin (O).", written(start)),
            (start, Some(end)) => {
                let start = start.unwrap_or(0);
                let wall = self
                    .listen_hour
                    .get()
                    .map(|hour| format!(" ({} → {})", air_time(&hour, start), air_time(&hour, end)));
                format!(
                    "Extrait : {} → {} · {}{}",
                    written(start),
                    written(end),
                    written(end - start),
                    wall.unwrap_or_default()
                )
            }
        }
    }

    /// Debut de l'extrait a la position d'ecoute (I).
    fn mark_in(&self) {
        if !self.listen_file.with(Option::is_some) {
            return;
        }
        let start = self.current_position();
        self.excerpt_start_ms.set(Some(start));
        if self.excerpt_end_ms.get().is_some_and(|end| end <= start) {
            self.excerpt_end_ms.set(None);
        }
    }

    /// Fin de l'extrait a la position d'ecoute (O) ; sans debut, l'extrait part du debut de l'heure.
    fn mark_out(&self) {
        if !self.listen_file.with(Option::is_some) {
            return;
        }
        let (start, end) = (self.excerpt_start_ms.get().unwrap_or(0), self.current_position());
        if end <= start {
            self.set_status("La fin de l'extrait doit suivre son début.", true);
            return;
        }
        self.excerpt_start_ms.set(Some(start));
        self.excerpt_end_ms.set(Some(end));
    }

    fn clear_excerpt(&self) {
        self.excerpt_start_ms.set(None);
        self.excerpt_end_ms.set(None);
    }

    fn current_position(&self) -> i32 {
        match self.playing() {
            Some(audition) if self.is_playing.get() => self.heard_position(audition),
            _ => self.position_ms.get(),
        }
    }

    /// Nom propose : « DEMO_2026-10-30_10h_12m30-15m00.mp3 ».
    fn excerpt_file_name(&self, start: i32, end: i32, extension: &str) -> String {
        let mark = |ms: i32| format!("{:02}m{:02}", ms / 60_000, ms / 1000 % 60);
        let file = self.listen_hour.get().map_or_else(|| "pige".to_owned(), |hour| hour.file_name());
        let stem = Path::new(&file)
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
        format!("{stem}_{}-{}{extension}", mark(start), mark(end))
    }

    /// Exporter l'extrait (Ctrl+Maj+E) : emplacement choisi par le selecteur du systeme, format de la pige.
    async fn export_excerpt(&self) {
        let Some((file, start, end)) = self.excerpt() else {
            self.set_status("Posez d'abord le début (I) et la fin (O) de l'extrait.", true);
            return;
        };
        let source = file.path.clone();
        let extension = blocking(move || aircheck_media::extension_of(&source)).await.unwrap_or(".mp3");
        let name = self.excerpt_file_name(start, end, extension);
        let filter = if extension == ".wav" {
            "Extrait WAV (*.wav)|*.wav"
        } else {
            "Extrait MP3 (*.mp3)|*.mp3"
        };
        let Some(target) = self.dialogs.save_file(filter, &name).await else {
            self.set_status("Export de l'extrait annulé.", false);
            return;
        };
        let to = target.clone();
        let written = blocking(move || aircheck_media::write_excerpt(&file.path, start, end, Path::new(&to))).await;
        match written {
            Some(Ok(written)) => {
                let folder = folder_of(&target).unwrap_or_default();
                self.airchecks.remember_folder(&folder);
                let name = Path::new(&target).file_name().unwrap_or_default().to_string_lossy();
                let length = time_text::duration_ms(written.into());
                self.set_status(format!("Extrait enregistré : {name} ({length}) dans {folder}"), false);
            }
            Some(Err(error)) => self.set_status(format!("Export impossible : {error}"), true),
            None => self.set_status("Export impossible : opération interrompue", true),
        }
    }

    fn set_status(&self, text: impl Into<String>, is_error: bool) {
        self.player_status.set(text.into());
        self.player_status_is_error.set(is_error);
    }

    // ---- touches

    pub fn keys_title(&self) -> &'static str {
        "Touches · Piges"
    }

    /// Telechargements encore en cours.
    pub fn has_active_downloads(&self) -> bool {
        self.airchecks.has_active_downloads()
    }

    /// Une action de la palette montre d'abord l'ecran.
    fn show_and(&self, command: &Command) {
        if let Some(shell) = self.shell.upgrade() {
            shell.navigate(self.base.key);
        }
        press(command);
    }
}

fn air_time(hour: &AircheckHourViewModel, ms: i32) -> String {
    let start = hour
        .date
        .and_hms_opt(hour.hour as u32, 0, 0)
        .unwrap_or_else(|| NaiveDateTime::from(hour.date));
    time_text::time_of_day(plus(start, TimeSpan::from_millis(ms.into())))
}

impl Screen for AircheckScreenViewModel {
    fn base(&self) -> &ScreenViewModel {
        &self.base
    }

    fn antenna_keys_active(&self) -> bool {
        false
    }

    fn on_activated(&self) {
        self.airchecks.auto_refresh.set(true);
        if self.has_started.get() {
            self.airchecks.on_activated();
        } else {
            self.ensure_loaded();
        }
    }

    /// L'ecoute ne continue pas derriere un autre ecran ; la position reste.
    fn on_deactivated(&self) {
        self.airchecks.auto_refresh.set(false);
        self.pause();
    }

    fn handle_key(&self, chord: &KeyChord, in_text_input: bool) -> bool {
        const CONTROL: KeyModifiers = KeyModifiers::CONTROL;
        const SHIFT: KeyModifiers = KeyModifiers::SHIFT;
        const ALT: KeyModifiers = KeyModifiers::ALT;

        let is = |key: &str, modifiers: KeyModifiers| is(chord, key, modifiers);
        let plain = |key: &str| is(key, KeyModifiers::NONE);
        if plain("F1") || (self.show_keys.get() && plain("Escape")) {
            self.show_keys.set(!self.show_keys.get());
            return true;
        }
        let command = if plain("F5") {
            &self.airchecks.refresh_command
        } else if is("S", CONTROL | SHIFT) {
            &self.airchecks.download_selected_command
        } else if is("E", CONTROL | SHIFT) {
            &self.export_excerpt_command
        } else if is("O", CONTROL) {
            &self.airchecks.open_folder_command
        } else if is("Left", ALT) {
            &self.previous_day_command
        } else if is("Right", ALT) {
            &self.next_day_command
        } else if is("Up", ALT) {
            self.step_hour(-1);
            return true;
        } else if is("Down", ALT) {
            self.step_hour(1);
            return true;
        } else if in_text_input {
            return false;
        } else if is("A", CONTROL) {
            &self.airchecks.select_all_command
        } else {
            return self.handle_player_key(chord);
        };
        press(command)
    }

    fn palette(&self) -> Vec<PaletteCommand> {
        let entry = |title: &str, gesture: &str, icon: &str, keywords: &str, command: fn(&Self) -> &Command| {
            let run = Command::new(&self.this, move |screen: &Self| screen.show_and(command(screen)));
            PaletteCommand::new(title, "Piges", icon, run)
                .gesture(shortcut_catalog::display(gesture))
                .keywords(keywords)
        };
        vec![
            entry("Piges : actualiser", "F5", "Icon.refresh-cw", "recharger liste", |s| {
                &s.airchecks.refresh_command
            }),
            entry(
                "Piges : télécharger les heures cochées",
                "Ctrl+Shift+S",
                "Icon.import",
                "copie fichier",
                |s| &s.airchecks.download_selected_command,
            ),
            entry(
                "Piges : exporter l'extrait…",
                "Ctrl+Shift+E",
                "Icon.flag",
                "extrait fichier découper",
                |s| &s.export_excerpt_command,
            ),
            entry(
                "Piges : ouvrir le dossier des téléchargements",
                "Ctrl+O",
                "Icon.hard-drive",
                "explorateur finder",
                |s| &s.airchecks.open_folder_command,
            ),
        ]
    }

    fn needs_close_confirmation(&self) -> bool {
        self.has_active_downloads()
    }

    fn confirm_close(&self) -> Answer<bool> {
        let airchecks = self.airchecks.clone();
        Box::pin(async move { airchecks.confirm_close().await })
    }
}

impl AircheckScreenViewModel {
    fn handle_player_key(&self, chord: &KeyChord) -> bool {
        let step = match chord.modifiers {
            KeyModifiers::NONE => Self::STEP_MS,
            KeyModifiers::SHIFT => Self::STEP_MS * 10,
            KeyModifiers::CONTROL => Self::STEP_MS / 10,
            _ => return false,
        };
        let is_plain = chord.modifiers == KeyModifiers::NONE;
        match normalize(&chord.key) {
            "Left" => self.seek_by(-step),
            "Right" => self.seek_by(step),
            "Space" if is_plain => self.toggle_play(),
            "Home" if is_plain => self.seek_to(0.0),
            "I" if is_plain => self.mark_in(),
            "O" if is_plain => self.mark_out(),
            "Escape" if is_plain => {
                self.pause();
                if let Some(shell) = self.shell.upgrade() {
                    shell.navigate("antenne");
                }
            }
            _ => return false,
        }
        true
    }
}
