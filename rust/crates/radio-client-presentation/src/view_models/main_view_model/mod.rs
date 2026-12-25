use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    fmt,
    rc::{Rc, Weak},
    sync::Arc,
};

use chrono::NaiveDateTime;
use radio_audio::TimeSpan;
use radio_client_core::{Result, live_microphone::LiveMicrophone};
use radio_contracts::{DateTime, LoadedHourReloadDto, LogHourDto, ProcessingState, TimeZone, perm, permission_catalog};
use radio_ui::{
    bindable,
    model::{Command, Observable, ObservableList, Trigger},
    value::Value,
};

use crate::{
    abstractions::{Answer, LocalEvent, start},
    messaging::{AlertKind, AlertMessage, ModeChangeRequest},
    services::{AirController, DialogService, PflPlayer, Refusal, SkinManager, UiClock, local_now},
    view_models::{
        CartwallViewModel, DeckViewModel, EncoderStatusViewModel, LoadHourChoice, MediaSearcher, PlaylistItemViewModel, PlayoutMode,
        ServerAdminLink, labels, time_text, transport_lock,
    },
};

mod decks;
mod edit;
mod hours;
mod insertion;
mod microphone;
mod openings;
mod playback;
mod technical;

pub use decks::{CueLoader, deck_cues};
pub(crate) use edit::kind_of;
pub use insertion::MediaDropHandler;
pub use playback::{hour_end_summary, is_top};

type Line = Rc<PlaylistItemViewModel>;

type CommittedProbe = Rc<dyn Fn(i64) -> bool>;
type AssistProbe = Rc<dyn Fn() -> Option<bool>>;

/// Heures de log de [de, a[ lues au serveur (liste principale).
pub type LogHoursSource = Rc<dyn Fn(DateTime, DateTime) -> Answer<Result<Vec<LogHourDto>>>>;
/// « Recharger l'heure » : apercu (faux), ou confirmation (vrai) avec le jeton de l'apercu.
pub type ReloadHourSource = Rc<dyn Fn(DateTime, bool, Option<String>) -> Answer<Result<LoadedHourReloadDto>>>;

/// ViewModel de la fenetre d'antenne : modes, decks, playlist, alertes, technique, micro, cartouches.
///
/// Relie a un serveur, l'etat de reference arrive par la liaison (`LiveStationBinder`) ; sans serveur, l'horloge simule l'enchainement.
pub struct MainViewModel {
    this: Weak<Self>,
    dialogs: Rc<dyn DialogService>,
    skins: Rc<dyn SkinManager>,
    now: Cell<NaiveDateTime>,
    pub cartwall: Rc<CartwallViewModel>,
    pub decks: Vec<Rc<DeckViewModel>>,
    pub playlist: ObservableList<Line>,
    pub encoders: ObservableList<Rc<EncoderStatusViewModel>>,
    pub active_alerts: ObservableList<String>,

    pub station_name: Observable<String>,
    pub mode: Observable<PlayoutMode>,
    /// Antenne en pause (players figes).
    pub is_paused: Observable<bool>,
    /// Ce poste commande l'antenne. Lecture seule sinon.
    pub has_control: Observable<bool>,
    /// Libelle precis de qui tient l'antenne, fourni par la liaison.
    pub control_description: Observable<Option<String>>,
    /// Le compte peut piloter : lancer, fondre, arreter, changer de mode.
    pub may_pilot: Observable<bool>,
    /// Le compte peut modifier la playlist.
    pub may_edit_playlist: Observable<bool>,
    /// Le compte peut charger ou retirer une heure, vider ce qui reste a venir.
    pub may_manage_hours: Observable<bool>,
    air: RefCell<Option<Rc<dyn AirController>>>,
    air_changed: Trigger,

    // Micro
    microphone: RefCell<Option<Arc<dyn LiveMicrophone>>>,
    microphone_changed: Trigger,
    microphone_opening: Cell<bool>,
    microphone_cancelled: Cell<bool>,
    microphone_description: Observable<String>,
    mic_opened_by_pause: Cell<bool>,
    mic_shown_db: Cell<f64>,
    last_can_use_mic: Cell<bool>,
    pub is_mic_open: Observable<bool>,
    /// Niveau du micro a l'antenne pour le petit vumetre du voyant, en dBFS (plancher −60).
    pub mic_level_db: Observable<f64>,
    /// Geste du bouton MICRO.
    pub mic_key_gesture: Observable<String>,

    // Technique
    /// Ecart a l'heure prevue.
    pub offset: Observable<TimeSpan>,
    pub database_connected: Observable<bool>,
    pub server_connected: Observable<bool>,
    /// Liaison chiffree ; `None` sans serveur (demonstration).
    pub server_encrypted: Observable<Option<bool>>,
    /// Etat de l'antenne sur le serveur quand elle n'y tourne pas ; `None` quand elle tourne, ou quand le serveur ne le dit pas.
    pub air_hosting_state: Observable<Option<String>>,
    pub air_hosting_reason: Observable<Option<String>>,
    /// Traitement Stereo Tool du serveur.
    pub processing_state: Observable<ProcessingState>,
    pub processing_detail: Observable<Option<String>>,
    /// Phrase du serveur quand le logger d'antenne est bloque ou arrete.
    pub logger_alert: Observable<Option<String>>,
    /// Carte son du poste qui ne repond plus : ce qu'il faut faire, une sortie par ligne.
    pub audio_alert: Observable<Option<String>>,
    /// Jeton refuse et non renouvelable : plus aucune requete ne part.
    pub is_session_expired: Observable<bool>,
    /// Le poste tenait l'antenne en studio local quand la session a expire : il continue de jouer.
    pub session_expired_while_on_air: Observable<bool>,
    reconnect: RefCell<Option<Rc<dyn Fn()>>>,
    reconnect_changed: Trigger,
    pub ready_update_version: Observable<Option<String>>,
    /// Puce CONSOLE ; `None` : aucune console configuree, la puce n'existe pas.
    pub console_label: Observable<Option<String>>,
    pub console_connected: Observable<bool>,
    pub console_tooltip: Observable<String>,

    pub clock_text: Observable<String>,
    pub date_text: Observable<String>,
    pub queued_count: Observable<i32>,
    /// Heure projetee de fin du dernier element en attente.
    pub playlist_end_text: Observable<String>,
    pub next_fixed_text: Observable<String>,
    /// Ecart projete au prochain point fixe : negatif, trou a combler ; positif, l'element precedent sera ecourte.
    pub hour_balance: Observable<Option<TimeSpan>>,
    pfl: RefCell<Option<Rc<dyn PflPlayer>>>,
    pfl_changed: Trigger,
    pub pfl_title: Observable<Option<String>>,
    pub selected_item: Observable<Option<Line>>,
    pub current: Observable<Option<Line>>,
    pub next: Observable<Option<Line>>,
    pub remaining: Observable<TimeSpan>,
    /// Derniere information non bloquante.
    pub last_info: Observable<String>,
    cue_loader: RefCell<Option<CueLoader>>,

    // Gardes de l'edition en direct
    committed_probe: RefCell<Option<CommittedProbe>>,
    assist_hard_times_probe: RefCell<Option<AssistProbe>>,
    holds_air_probe: RefCell<Option<Rc<dyn Fn() -> bool>>>,
    remove_why: Observable<Option<String>>,
    next_why: Observable<Option<String>>,
    move_why: Observable<Option<String>>,
    can_up: Observable<bool>,
    can_down: Observable<bool>,

    // Heures de log
    pub hour_choices: ObservableList<Rc<LoadHourChoice>>,
    log_hours_source: RefCell<Option<LogHoursSource>>,
    reload_hour_source: RefCell<Option<ReloadHourSource>>,
    reloads_hours: RefCell<Option<Rc<dyn Fn() -> bool>>>,
    pub station_time_zone: Cell<TimeZone>,
    log_changed_hours: Observable<Rc<HashSet<DateTime>>>,
    log_changed_announced: RefCell<HashSet<(DateTime, Option<i32>)>>,
    watched_hours: RefCell<HashSet<DateTime>>,
    log_changed_ticket: Cell<u64>,
    /// Le bouche-trou du serveur comble les trous avant un top (AUTO, antenne tenue par le serveur).
    pub server_gap_fill: Cell<bool>,

    /// Titre a l'antenne que la playlist doit amener a l'ecran apres une reprise ; la liste l'efface une fois montre.
    pub line_to_show: Observable<Option<Line>>,

    // Insertion
    local_insert: RefCell<(Option<i32>, Option<String>)>,
    media_drop_handler: RefCell<Option<MediaDropHandler>>,
    media_searcher: RefCell<Option<MediaSearcher>>,

    /// Une ouverture demandee : la coquille montre l'ecran.
    pub log_editor_requested: LocalEvent<()>,
    pub settings_requested: LocalEvent<()>,
    pub media_browser_requested: LocalEvent<()>,
    pub airchecks_requested: LocalEvent<()>,
    pub cartwall_requested: LocalEvent<()>,
    /// (A, B) entre deux lignes, (A, rien) apres A seule, (rien, B) avant B seule.
    pub voice_track_requested: LocalEvent<(Option<Line>, Option<Line>)>,
    pub voice_over_requested: LocalEvent<Line>,
    pub mix_editor_requested: LocalEvent<(Line, Line)>,
    /// Editeur de cue sur les reperes de la ligne elle-meme.
    pub line_cue_editor_requested: LocalEvent<Line>,
    pub cue_editor_requested: LocalEvent<i64>,
    pub add_item_requested: LocalEvent<Option<Line>>,
    /// « Administration du serveur… » ; hors connexion, desactivee avec sa raison en infobulle.
    pub server_admin: Observable<Rc<ServerAdminLink>>,

    pub toggle_pause_command: Command,
    pub toggle_mic_command: Command,
    pub toggle_mic_key_command: Command,
    pub reconnect_command: Command,
    pub play_next_command: Command,
    pub fade_current_command: Command,
    pub stop_all_command: Command,
    pub play_next_key_command: Command,
    pub fade_key_command: Command,
    pub stop_key_command: Command,
    pub play_selected_now_key_command: Command,
    pub set_mode_command: Command,
    pub trigger_cart_command: Command,
    pub trigger_cart_key_command: Command,
    pub play_selected_next_command: Command,
    pub remove_selected_command: Command,
    pub move_selected_up_command: Command,
    pub move_selected_down_command: Command,
    pub play_selected_now_command: Command,
    pub recycle_selected_command: Command,
    pub load_next_hour_command: Command,
    pub refresh_hour_choices_command: Command,
    pub reload_hour_command: Command,
    pub remove_hour_command: Command,
    pub clear_played_command: Command,
    pub clear_pending_command: Command,
    pub pfl_selected_command: Command,
    pub open_log_editor_command: Command,
    pub open_settings_command: Command,
    pub open_server_admin_command: Command,
    pub open_media_browser_command: Command,
    pub open_airchecks_command: Command,
    pub open_cartwall_command: Command,
    pub open_voice_track_command: Command,
    pub open_voice_track_between_command: Command,
    pub open_voice_track_before_command: Command,
    pub open_voice_track_after_command: Command,
    pub open_voice_over_command: Command,
    pub open_mix_editor_command: Command,
    pub open_cue_editor_command: Command,
    pub open_add_item_command: Command,
    pub apply_skin_command: Command,
    pub cycle_skin_command: Command,
}

bindable!(MainViewModel {
    cartwall, decks, playlist, encoders, active_alerts, station_name, mode, is_paused, fn pause_label, has_control, control_description, may_pilot,
    may_edit_playlist, may_manage_hours, fn mode_label, fn is_auto, fn is_assist, fn is_live, fn is_transport_locked, fn show_transport_lock_hint,
    fn transport_lock_hint, fn play_next_tool_tip, fn fade_tool_tip, fn stop_tool_tip, fn play_now_tool_tip, fn is_read_only, fn control_label, fn is_linked,
    fn has_alerts, is_mic_open, mic_level_db, mic_key_gesture, fn is_mic_on_server_air, fn can_use_mic, fn is_mic_simulated, fn mic_unavailable_text,
    fn show_mic_server_hint, fn mic_label, fn mic_icon_key, fn mic_hint, fn mic_tool_tip, fn offset_text, fn is_offset_large, database_connected,
    fn database_label, server_connected, server_encrypted, air_hosting_state, air_hosting_reason, fn is_air_not_hosted, fn air_hosting_label,
    fn air_hosting_detail, fn server_label, fn is_server_chip_alert, fn is_processing_alert, fn processing_label, processing_detail, logger_alert,
    fn is_logger_alert, fn is_technical_ok, fn server_chip_text, fn show_server_chip, fn technical_detail, is_session_expired, session_expired_while_on_air,
    fn session_expired_text, fn session_expired_detail, ready_update_version, fn is_update_ready, fn update_ready_tooltip, console_label, console_connected,
    console_tooltip, fn has_console, clock_text, date_text, queued_count, playlist_end_text, next_fixed_text, fn has_hour_balance, fn hour_balance_text,
    fn is_hour_balance_large, pfl_title, fn is_pfl_playing, fn pfl_label, selected_item, current, next, fn has_current, fn current_title, fn current_artist,
    fn has_next, fn next_title, fn next_artist, fn next_intro_text, fn countdown_text, fn is_countdown_alert, last_info, fn skins, fn remove_tool_tip,
    fn play_selected_next_tool_tip, fn move_tool_tip, hour_choices, server_admin, toggle_pause_command, toggle_mic_command, toggle_mic_key_command,
    reconnect_command, play_next_command, fade_current_command, stop_all_command, play_next_key_command, fade_key_command, stop_key_command,
    play_selected_now_key_command, set_mode_command, trigger_cart_command, trigger_cart_key_command, play_selected_next_command, remove_selected_command,
    move_selected_up_command, move_selected_down_command, play_selected_now_command, recycle_selected_command, load_next_hour_command,
    refresh_hour_choices_command, reload_hour_command, remove_hour_command, clear_played_command, clear_pending_command, pfl_selected_command,
    open_log_editor_command, open_settings_command, open_server_admin_command, open_media_browser_command, open_airchecks_command, open_cartwall_command,
    open_voice_track_command, open_voice_track_between_command, open_voice_track_before_command, open_voice_track_after_command, open_voice_over_command,
    open_mix_editor_command, open_cue_editor_command, open_add_item_command, apply_skin_command, cycle_skin_command,
});

impl fmt::Debug for MainViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MainViewModel({}, {} lignes)", self.station_name.get(), self.playlist.len())
    }
}

fn no_right(permission: &str) -> String {
    format!(
        "Votre compte n'a pas le droit « {} » sur cette station.",
        permission_catalog::label_of(permission)
    )
}

fn trimmed(text: Option<String>) -> Option<String> {
    text.filter(|t| !t.trim().is_empty())
}

impl MainViewModel {
    pub fn new(
        clock: &dyn UiClock,
        dialogs: Rc<dyn DialogService>,
        skins: Rc<dyn SkinManager>,
        cartwall: Rc<CartwallViewModel>,
    ) -> Rc<Self> {
        let main = Rc::new_cyclic(|this: &Weak<Self>| Self {
            this: this.clone(),
            dialogs,
            skins,
            now: Cell::new(local_now()),
            cartwall,
            decks: Self::new_decks(this),
            playlist: ObservableList::new(),
            encoders: ObservableList::new(),
            active_alerts: ObservableList::new(),
            station_name: Observable::new("—".to_owned()),
            mode: Observable::new(PlayoutMode::Auto),
            is_paused: Observable::default(),
            has_control: Observable::default(),
            line_to_show: Observable::default(),
            control_description: Observable::default(),
            may_pilot: Observable::new(true),
            may_edit_playlist: Observable::new(true),
            may_manage_hours: Observable::new(true),
            air: RefCell::default(),
            air_changed: Trigger::default(),
            microphone: RefCell::default(),
            microphone_changed: Trigger::default(),
            microphone_opening: Cell::default(),
            microphone_cancelled: Cell::default(),
            microphone_description: Observable::default(),
            mic_opened_by_pause: Cell::default(),
            mic_shown_db: Cell::new(microphone::FLOOR_DB),
            last_can_use_mic: Cell::default(),
            is_mic_open: Observable::default(),
            mic_level_db: Observable::new(microphone::FLOOR_DB),
            mic_key_gesture: Observable::new(microphone::default_gesture()),
            offset: Observable::default(),
            database_connected: Observable::new(true),
            server_connected: Observable::new(true),
            server_encrypted: Observable::default(),
            air_hosting_state: Observable::default(),
            air_hosting_reason: Observable::default(),
            processing_state: Observable::new(ProcessingState::Off),
            processing_detail: Observable::default(),
            logger_alert: Observable::default(),
            audio_alert: Observable::default(),
            is_session_expired: Observable::default(),
            session_expired_while_on_air: Observable::default(),
            reconnect: RefCell::default(),
            reconnect_changed: Trigger::default(),
            ready_update_version: Observable::default(),
            console_label: Observable::default(),
            console_connected: Observable::default(),
            console_tooltip: Observable::default(),
            clock_text: Observable::new("--:--:--".to_owned()),
            date_text: Observable::default(),
            queued_count: Observable::default(),
            playlist_end_text: Observable::new("—".to_owned()),
            next_fixed_text: Observable::default(),
            hour_balance: Observable::default(),
            pfl: RefCell::default(),
            pfl_changed: Trigger::default(),
            pfl_title: Observable::default(),
            selected_item: Observable::default(),
            current: Observable::default(),
            next: Observable::default(),
            remaining: Observable::default(),
            last_info: Observable::default(),
            cue_loader: RefCell::default(),
            committed_probe: RefCell::default(),
            assist_hard_times_probe: RefCell::default(),
            holds_air_probe: RefCell::default(),
            remove_why: Observable::default(),
            next_why: Observable::default(),
            move_why: Observable::default(),
            can_up: Observable::default(),
            can_down: Observable::default(),
            hour_choices: ObservableList::new(),
            log_hours_source: RefCell::default(),
            reload_hour_source: RefCell::default(),
            reloads_hours: RefCell::default(),
            station_time_zone: Cell::new(crate::local_time::machine_zone()),
            log_changed_hours: Observable::default(),
            log_changed_announced: RefCell::default(),
            watched_hours: RefCell::default(),
            log_changed_ticket: Cell::default(),
            server_gap_fill: Cell::default(),
            local_insert: RefCell::default(),
            media_drop_handler: RefCell::default(),
            media_searcher: RefCell::default(),
            log_editor_requested: LocalEvent::new(),
            settings_requested: LocalEvent::new(),
            media_browser_requested: LocalEvent::new(),
            airchecks_requested: LocalEvent::new(),
            cartwall_requested: LocalEvent::new(),
            voice_track_requested: LocalEvent::new(),
            voice_over_requested: LocalEvent::new(),
            mix_editor_requested: LocalEvent::new(),
            line_cue_editor_requested: LocalEvent::new(),
            cue_editor_requested: LocalEvent::new(),
            add_item_requested: LocalEvent::new(),
            server_admin: Observable::new(Rc::new(ServerAdminLink::offline())),
            toggle_pause_command: Command::new(this, Self::toggle_pause).when(this, Self::can_toggle_pause),
            toggle_mic_command: Command::new(this, Self::toggle_mic).when(this, |vm: &Self| vm.can_use_mic() && !vm.is_transport_locked()),
            toggle_mic_key_command: Command::new(this, Self::toggle_mic).when(this, Self::can_act),
            reconnect_command: Command::new(this, Self::reconnect).when(this, Self::can_reconnect),
            play_next_command: Command::new(this, Self::play_next).when(this, Self::can_transport),
            fade_current_command: Command::new(this, Self::fade_current).when(this, Self::can_transport),
            stop_all_command: Command::new(this, Self::stop_all).when(this, Self::can_transport),
            play_next_key_command: Command::new(this, |vm: &Self| vm.transport_key(&vm.play_next_command)).when(this, Self::can_act),
            fade_key_command: Command::new(this, |vm: &Self| vm.transport_key(&vm.fade_current_command)).when(this, Self::can_act),
            stop_key_command: Command::new(this, |vm: &Self| vm.transport_key(&vm.stop_all_command)).when(this, Self::can_act),
            play_selected_now_key_command: Command::new(this, |vm: &Self| vm.transport_key(&vm.play_selected_now_command))
                .when(this, Self::can_act),
            set_mode_command: Command::with(this, Self::set_mode).when(this, Self::can_pilot),
            trigger_cart_command: Command::with(this, |vm: &Self, index: Value| {
                vm.cartwall.trigger_command.execute(&index);
            })
            .when(this, Self::can_act),
            trigger_cart_key_command: Command::with(this, |vm: &Self, key: Value| {
                vm.cartwall.trigger_key_text_command.execute(&key);
            })
            .when(this, Self::can_act),
            play_selected_next_command: Command::new(this, Self::play_selected_next)
                .when(this, |vm: &Self| vm.can_edit_selection() && vm.next_why.with(Option::is_none)),
            remove_selected_command: Command::new(this, Self::remove_selected)
                .when(this, |vm: &Self| vm.can_edit_selection() && vm.remove_why.with(Option::is_none)),
            move_selected_up_command: Command::new(this, |vm: &Self| vm.move_selected(-1))
                .when(this, |vm: &Self| vm.can_edit_selection() && vm.can_up.get()),
            move_selected_down_command: Command::new(this, |vm: &Self| vm.move_selected(2))
                .when(this, |vm: &Self| vm.can_edit_selection() && vm.can_down.get()),
            play_selected_now_command: Command::new(this, Self::play_selected_now).when(this, Self::can_play_selected_now),
            recycle_selected_command: Command::new(this, Self::recycle_selected).when(this, Self::can_recycle_selected),
            load_next_hour_command: Command::new(this, Self::load_next_hour),
            refresh_hour_choices_command: Command::future(this, |vm: Rc<Self>| async move { vm.refresh_hour_choices().await }),
            reload_hour_command: Command::future_with(this, |vm: Rc<Self>, line: Line| async move { vm.reload_hour(&line).await })
                .when_with(this, |vm: &Self, line: Line| vm.can_reload_hour(&line)),
            remove_hour_command: Command::with(this, |vm: &Self, line: Line| {
                if let Some(hour) = line.log_hour_utc.get() {
                    vm.remove_log_hour(hour);
                }
            })
            .when_with(this, |vm: &Self, line: Line| vm.can_remove_hour(&line)),
            clear_played_command: Command::new(this, Self::clear_played),
            clear_pending_command: Command::new(this, Self::clear_pending),
            pfl_selected_command: Command::future(this, |vm: Rc<Self>| async move { vm.pfl_selected().await })
                .when(this, Self::can_pfl_selected),
            open_log_editor_command: Command::new(this, |vm: &Self| vm.log_editor_requested.raise(&())),
            open_settings_command: Command::new(this, |vm: &Self| vm.settings_requested.raise(&())),
            open_server_admin_command: Command::new(this, Self::open_server_admin)
                .when(this, |vm: &Self| vm.server_admin.with(|link| link.can_open())),
            open_media_browser_command: Command::new(this, |vm: &Self| vm.media_browser_requested.raise(&())),
            open_airchecks_command: Command::new(this, |vm: &Self| vm.airchecks_requested.raise(&())),
            open_cartwall_command: Command::new(this, |vm: &Self| vm.cartwall_requested.raise(&())),
            open_voice_track_command: Command::new(this, Self::open_voice_track).when(this, Self::is_selection_queued),
            open_voice_track_between_command: Command::new(this, Self::open_voice_track_between)
                .when(this, Self::can_open_voice_track_between),
            open_voice_track_before_command: Command::new(this, Self::open_voice_track_before).when(this, Self::is_selection_queued),
            open_voice_track_after_command: Command::new(this, Self::open_voice_track_after).when(this, Self::is_selection_queued),
            open_voice_over_command: Command::new(this, Self::open_voice_over).when(this, Self::can_open_voice_over),
            open_mix_editor_command: Command::new(this, Self::open_mix_editor).when(this, Self::can_open_mix_editor),
            open_cue_editor_command: Command::new(this, Self::open_cue_editor)
                .when(this, |vm: &Self| vm.selected_item.with(Option::is_some)),
            open_add_item_command: Command::new(this, Self::open_add_item).when(this, |vm: &Self| vm.may_edit_playlist.get()),
            apply_skin_command: Command::with(this, |vm: &Self, skin: String| vm.skins.apply(&skin)),
            cycle_skin_command: Command::new(this, Self::cycle_skin),
        });
        main.set_deck_hints("Espace", "F10", "F12");
        main.follow_decks();
        main.follow_state();
        clock.tick().on(&main.this, Self::on_tick);
        main
    }

    fn follow_state(&self) {
        let this = &self.this;
        self.mode.changed(this, |vm, _| vm.on_mode_changed());
        self.is_paused.changed(this, |vm, paused| vm.on_paused_changed(*paused));
        self.may_pilot.changed(this, |vm, may| {
            for deck in &vm.decks {
                deck.right_refusal.set((!may).then(|| no_right(perm::ANTENNE_PILOTER)));
            }
        });
        self.may_edit_playlist.changed(this, |vm, _| vm.refresh_edit_guards());
        self.has_control.changed(this, |vm, _| {
            vm.refresh_faders();
            vm.refresh_mic();
        });
        self.selected_item.changed(this, |vm, _| vm.refresh_edit_guards());
        // Fin de pre-ecoute : plus aucun bouton PFL de deck n'est allume.
        self.pfl_title.changed(this, |vm, title| {
            if title.is_none() {
                for deck in &vm.decks {
                    deck.is_pfl_playing.set(false);
                }
            }
        });
    }

    fn me(&self) -> Option<Rc<Self>> {
        self.this.upgrade()
    }

    pub fn now(&self) -> NaiveDateTime {
        self.now.get()
    }

    // ---- mode et droits

    pub fn mode_label(&self) -> &'static str {
        labels::mode(self.mode.get())
    }

    pub fn is_auto(&self) -> bool {
        self.mode.get() == PlayoutMode::Auto
    }

    pub fn is_assist(&self) -> bool {
        self.mode.get() == PlayoutMode::Assist
    }

    pub fn is_live(&self) -> bool {
        self.mode.get() == PlayoutMode::Live
    }

    /// AUTO verrouille le transport : l'automation tient l'antenne seule, aucun geste ne doit l'interrompre par accident.
    pub fn is_transport_locked(&self) -> bool {
        transport_lock::applies(self.mode.get())
    }

    /// Ligne d'aide sous les decks : le verrou AUTO ou le droit manquant est la raison pour laquelle ce poste ne peut pas agir (pas en lecture seule).
    pub fn show_transport_lock_hint(&self) -> bool {
        (self.is_transport_locked() || !self.may_pilot.get()) && self.has_control.get()
    }

    /// Le droit manquant d'abord : conseiller de passer en ASSIST n'aiderait pas ce compte.
    pub fn transport_lock_hint(&self) -> String {
        if self.may_pilot.get() {
            transport_lock::hint()
        } else {
            no_right(perm::ANTENNE_PILOTER)
        }
    }

    fn transport_tool_tip(&self, role: impl Into<String>) -> String {
        if !self.may_pilot.get() || self.is_transport_locked() {
            self.transport_lock_hint()
        } else {
            role.into()
        }
    }

    pub fn play_next_tool_tip(&self) -> String {
        self.transport_tool_tip("PLAY NEXT : lancer le suivant (Espace)")
    }

    pub fn fade_tool_tip(&self) -> String {
        self.transport_tool_tip("FADE : fondu de l'élément à l'antenne (F10)")
    }

    pub fn stop_tool_tip(&self) -> String {
        self.transport_tool_tip("STOP : arrêt de l'antenne (F12)")
    }

    pub fn play_now_tool_tip(&self) -> String {
        self.transport_tool_tip(format!(
            "ON : la ligne choisie part tout de suite (fondu de l'élément en cours) — {}",
            crate::shortcuts::shortcut_catalog::display("Ctrl+Return")
        ))
    }

    /// En AUTO, ou sans le droit de piloter : rien ne part et la raison s'ecrit. Vrai : refuse.
    fn refused_in_auto(&self) -> bool {
        let refused = !self.may_pilot.get() || self.is_transport_locked();
        if refused {
            self.last_info.set(self.transport_lock_hint());
        }
        refused
    }

    fn on_mode_changed(&self) {
        let locked = self.is_transport_locked();
        for deck in &self.decks {
            deck.is_transport_locked.set(locked);
        }
        // Le bouton MICRO est verrouille en AUTO : un micro reste ouvert serait impossible a fermer d'ici.
        if locked && self.is_mic_open.get() {
            self.close_mic();
            self.mic_opened_by_pause.set(false);
            self.last_info.set("Micro fermé : passage en AUTO");
        }
        self.refresh_mic();
    }

    fn can_act(&self) -> bool {
        self.has_control.get()
    }

    /// Boutons de transport : ce poste tient l'antenne et le mode n'est pas AUTO.
    fn can_transport(&self) -> bool {
        self.can_pilot() && !self.is_transport_locked()
    }

    fn can_pilot(&self) -> bool {
        self.has_control.get() && self.may_pilot.get()
    }

    /// Bascule a chaud, sans coupure ni confirmation : le mode ne touche pas l'audio en cours.
    fn set_mode(&self, mode: PlayoutMode) {
        if mode == self.mode.get() {
            return;
        }
        if self.is_linked() {
            self.send(move |air| air.set_mode(mode));
        } else {
            self.mode.set(mode);
        }
    }

    // ---- qui tient l'antenne

    pub fn is_read_only(&self) -> bool {
        !self.has_control.get()
    }

    pub fn control_label(&self) -> String {
        self.control_description.get().unwrap_or_else(|| {
            let label = if self.has_control.get() {
                "ANTENNE : CE POSTE"
            } else {
                "ANTENNE : SERVEUR (lecture seule)"
            };
            label.to_owned()
        })
    }

    /// Destinataire des commandes d'antenne ; `None` en demonstration : la fenetre simule l'enchainement elle-meme.
    pub fn air(&self) -> Option<Rc<dyn AirController>> {
        self.air_changed.track();
        self.air.borrow().clone()
    }

    pub fn set_air(&self, air: Option<Rc<dyn AirController>>) {
        self.air.replace(air);
        self.air_changed.raise();
        self.refresh_mic();
    }

    pub fn is_linked(&self) -> bool {
        self.air().is_some()
    }

    fn air_can_set_gain(&self) -> bool {
        self.air().is_some_and(|air| air.can_set_gain())
    }

    /// Envoie une commande et ecrit le refus eventuel.
    fn send(&self, command: impl FnOnce(&dyn AirController) -> Refusal) {
        self.send_then(command, None, |_| {});
    }

    /// Comme [`send`](Self::send) ; si elle passe, ecrit `success` puis appelle `then`.
    fn send_then(&self, command: impl FnOnce(&dyn AirController) -> Refusal, success: Option<String>, then: impl FnOnce(&Self) + 'static) {
        let Some((air, this)) = self.air().zip(self.me()) else { return };
        let answer = command(&*air);
        start(async move {
            if let Some(refusal) = answer.await {
                this.last_info.set(refusal);
                return;
            }
            if let Some(success) = success {
                this.last_info.set(success);
            }
            then(&this);
        });
    }

    // ---- alertes et messages

    /// Alerte nommee active ou non : son libelle est toujours ecrit.
    pub fn set_alert(&self, _kind: AlertKind, label: &str, active: bool) {
        let at = self.active_alerts.with(|alerts| alerts.iter().position(|a| a == label));
        match at {
            None if active => self.active_alerts.push(label.to_owned()),
            Some(at) if !active => {
                self.active_alerts.remove(at);
            }
            _ => {}
        }
    }

    pub fn has_alerts(&self) -> bool {
        !self.active_alerts.is_empty()
    }

    pub fn receive_alert(&self, message: &AlertMessage) {
        self.set_alert(message.kind, &message.label, message.active);
    }

    pub fn receive_mode_change(&self, request: ModeChangeRequest) {
        if self.can_pilot() {
            self.set_mode(request.0);
        }
    }

    // ---- themes

    pub fn skins(&self) -> Vec<String> {
        self.skins.skins()
    }

    fn cycle_skin(&self) {
        let skins = self.skins.skins();
        let current = self.skins.current();
        let next = skins.iter().position(|s| *s == current).map_or(0, |i| (i + 1) % skins.len());
        if let Some(skin) = skins.get(next) {
            self.skins.apply(skin);
        }
    }

    // ---- element en cours et suivant

    pub fn has_current(&self) -> bool {
        self.current.with(Option::is_some)
    }

    pub fn current_title(&self) -> String {
        self.current
            .get()
            .map_or_else(|| "RIEN À L'ANTENNE".to_owned(), |item| item.title.clone())
    }

    pub fn current_artist(&self) -> String {
        self.current.get().map(|item| item.artist.clone()).unwrap_or_default()
    }

    pub fn has_next(&self) -> bool {
        self.next.with(Option::is_some)
    }

    pub fn next_title(&self) -> String {
        self.next
            .get()
            .map_or_else(|| "— fin de playlist —".to_owned(), |item| item.title.clone())
    }

    pub fn next_artist(&self) -> String {
        self.next.get().map(|item| item.artist.clone()).unwrap_or_default()
    }

    pub fn next_intro_text(&self) -> String {
        let intro = self.next.get().map(|item| item.intro).filter(|intro| *intro > TimeSpan::ZERO);
        intro
            .map(|intro| format!("intro {}", time_text::duration(intro)))
            .unwrap_or_default()
    }

    pub fn countdown_text(&self) -> String {
        time_text::remaining_unsigned(self.remaining.get())
    }

    pub fn is_countdown_alert(&self) -> bool {
        self.has_current() && self.remaining.get() <= TimeSpan::from_secs(10)
    }

    pub fn has_hour_balance(&self) -> bool {
        self.hour_balance.get().is_some()
    }

    pub fn hour_balance_text(&self) -> String {
        self.hour_balance.get().map_or_else(|| "—".to_owned(), time_text::signed)
    }

    pub fn is_hour_balance_large(&self) -> bool {
        self.hour_balance.get().is_some_and(|b| magnitude(b) >= TimeSpan::from_secs(30))
    }
}

fn magnitude(span: TimeSpan) -> TimeSpan {
    if span.is_negative() { -span } else { span }
}
