//! Le brouillon des reglages de ce poste, et son enregistrement.

mod bus;
mod options;
mod shortcuts;

use std::{
    fmt,
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    sync::Arc,
};

pub use bus::BusSettingsViewModel;
use indexmap::IndexMap;
use options::SAME_AS_PLAYER_A;
pub use options::{AudioApiOption, AudioDevices, ChannelOption, DeviceOption, InputChannelOption, LogLevelOption};
use radio_automation::remote::ConsoleMapping;
use radio_client_core::{
    SharedConfig,
    client_config::{AudioBusConfig, ClientConfig, MicrophoneConfig, VoiceTrackingConfig},
    settings::{AudioDeviceCatalog, BusKind},
};
use radio_ui::{
    bindable,
    model::{Command, Observable, Trigger},
};
pub use shortcuts::{ShortcutGroupViewModel, ShortcutRowViewModel};
use url::Url;

use crate::{
    abstractions::blocking,
    local_time::to_local,
    services::{AppUpdateService, ConfirmRequest, ConsoleService, DialogService, presentation_json, settings_file::written},
    settings::SettingsApplier,
    shortcuts::shortcut_catalog::{self as catalog, ShortcutDefinition},
    view_models::{ConnectModeOption, ConsoleSettingsViewModel},
};

const MEGABYTE: i64 = 1024 * 1024;

/// Ce dont le brouillon a besoin.
#[derive(Clone)]
pub struct SettingsOptions {
    /// Reglages en vigueur.
    pub config: SharedConfig,
    pub devices: AudioDevices,
    pub catalog: Arc<dyn AudioDeviceCatalog>,
    pub applier: Rc<dyn SettingsApplier>,
    pub dialogs: Rc<dyn DialogService>,
    pub updates: Option<Rc<AppUpdateService>>,
    pub console_service: Option<Rc<ConsoleService>>,
    /// Pourquoi le poste se reserve ce geste ; `None` : il est libre.
    pub reserved: fn(&ShortcutDefinition, &str) -> Option<String>,
}

/// Le brouillon de « Ce poste » : Enregistrer valide, applique a chaud ce qui peut l'etre, puis ecrit les reglages. Rien n'est ecrit tant que la validation
/// echoue.
pub struct SettingsViewModel {
    options: SettingsOptions,
    /// Le formulaire tel qu'il est enregistre.
    baseline: Observable<ClientConfig>,
    trusted_changed: Trigger,
    /// Console de studio, enregistree avec les reglages du poste.
    pub console: Rc<ConsoleSettingsViewModel>,

    pub status: Observable<String>,
    pub has_error: Observable<bool>,
    pub is_busy: Observable<bool>,
    /// Le poste tient l'antenne : la sortie antenne n'est pas modifiable maintenant.
    pub is_air_locked: bool,

    pub server_url: Observable<String>,
    pub client_name: Observable<String>,
    pub studio_local_by_default: Observable<bool>,
    /// Adresse explicite du flux de mise a jour ; vide : deduite du serveur (ADR-0037).
    pub update_url: Observable<String>,

    pub output_devices: Vec<Rc<DeviceOption>>,
    pub input_devices: Vec<Rc<DeviceOption>>,
    pub buses: Vec<Rc<BusSettingsViewModel>>,
    pub microphone: Observable<Rc<DeviceOption>>,
    pub microphone_latency_ms: Observable<i32>,
    /// Premier canal et nombre de canaux lus (0 = tous), changes ensemble : la liste ne voit jamais un etat intermediaire.
    microphone_channel: Observable<(i32, usize)>,
    microphone_channel_options: Observable<Vec<Rc<InputChannelOption>>>,
    /// Niveau du micro a l'antenne (studio local), en dB, apres le traitement de la voix.
    pub microphone_on_air_level_db: Observable<f64>,

    pub server_path_prefix: Observable<String>,
    pub client_path_prefix: Observable<String>,
    pub cache_mb: Observable<i32>,

    pub high_pass_hz: Observable<f64>,
    pub gate_enabled: Observable<bool>,
    pub gate_threshold_dbfs: Observable<f64>,
    pub compressor_enabled: Observable<bool>,
    pub compressor_threshold_dbfs: Observable<f64>,
    pub compressor_ratio: Observable<f64>,
    pub makeup_gain_db: Observable<f64>,
    pub limiter_enabled: Observable<bool>,
    pub limiter_ceiling_dbfs: Observable<f64>,
    pub takes_directory: Observable<String>,

    pub shortcuts: Vec<Rc<ShortcutRowViewModel>>,
    pub shortcut_groups: Vec<Rc<ShortcutGroupViewModel>>,
    pub log_level: Observable<String>,
    /// Toujours reduire les animations ; sinon, suivre le systeme.
    pub reduce_motion: Observable<bool>,

    pub apply_command: Command,
    pub forget_fingerprint_command: Command,
    pub check_updates_command: Command,
    pub reset_shortcuts_command: Command,
    pub export_shortcuts_command: Command,
    pub import_shortcuts_command: Command,
    pub clear_cache_command: Command,
    pub refresh_devices_command: Command,
}

bindable!(SettingsViewModel {
    console, status, has_error, is_busy, is_air_locked, fn footer_is_error, server_url, client_name, studio_local_by_default, update_url,
    fn updates, fn effective_update_url_text, fn modes, fn default_mode = set_default_mode, fn has_trusted_fingerprint, fn server_certificate_text,
    output_devices, input_devices, buses, microphone, microphone_latency_ms, fn microphone_channel_options,
    fn selected_microphone_channel = set_selected_microphone_channel, microphone_on_air_level_db, server_path_prefix, client_path_prefix, cache_mb,
    high_pass_hz, gate_enabled, gate_threshold_dbfs, compressor_enabled, compressor_threshold_dbfs, compressor_ratio, makeup_gain_db, limiter_enabled,
    limiter_ceiling_dbfs, takes_directory, shortcuts, shortcut_groups, fn shortcut_conflict_count, log_level, fn log_level_options,
    fn selected_log_level = set_selected_log_level, reduce_motion, fn log_directory, apply_command, forget_fingerprint_command, check_updates_command,
    reset_shortcuts_command, export_shortcuts_command, import_shortcuts_command, clear_cache_command, refresh_devices_command,
});

impl fmt::Debug for SettingsViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SettingsViewModel({:?})", self.status.get())
    }
}

impl SettingsViewModel {
    pub fn new(options: SettingsOptions, console: Rc<ConsoleSettingsViewModel>) -> Rc<Self> {
        let draft = options.config.read(ClientConfig::draft);
        let voice = draft.voice_tracking.clone();
        let (applier, mic) = (options.applier.clone(), &draft.microphone);

        let player_b = draft.air_b.as_ref();
        // Une carte dediee au player B qui manque reste dans la liste comme les autres : l'enregistrement ne l'efface pas.
        let used = [
            draft.air.device_id.as_deref(),
            draft.pfl.device_id.as_deref(),
            draft.cartwall.device_id.as_deref(),
            player_b.and_then(|bus| bus.device_id.as_deref()),
        ];
        let output_devices = DeviceOption::outputs(&options.devices.outputs, &used);
        let mut player_b_devices = vec![DeviceOption::same_as_player_a()];
        player_b_devices.extend(output_devices.iter().cloned());
        let same_as_player_a = AudioBusConfig {
            device_id: Some(SAME_AS_PLAYER_A.to_owned()),
            ..AudioBusConfig::default()
        };
        let bus = |kind, label, hint, source: &AudioBusConfig, devices: &[Rc<DeviceOption>]| {
            BusSettingsViewModel::new(kind, label, hint, source, devices.to_vec(), applier.clone())
        };
        let buses = vec![
            bus(
                BusKind::Air,
                "Player A · antenne",
                "Sortie vers le processeur ou l'émetteur quand ce poste est en studio local (player A, et player B sans carte dédiée).",
                &draft.air,
                &output_devices,
            ),
            bus(
                BusKind::AirB,
                "Player B",
                "Carte son propre au player B (une voie par player sur la console) ; « comme le player A » = un seul bus antenne.",
                player_b.unwrap_or(&same_as_player_a),
                &player_b_devices,
            ),
            bus(
                BusKind::Pfl,
                "PFL · casque",
                "Pré-écoute, éditeur de cue, voice tracking : jamais à l'antenne.",
                &draft.pfl,
                &output_devices,
            ),
            bus(
                BusKind::Cartwall,
                "Cartwall",
                "Jingles et effets ; souvent le même périphérique que l'antenne.",
                &draft.cartwall,
                &output_devices,
            ),
        ];

        let input_devices = DeviceOption::inputs(&options.devices.inputs, mic.device_id.as_deref());
        let microphone = input_devices
            .iter()
            .find(|device| device.id == mic.device_id)
            .unwrap_or(&input_devices[0])
            .clone();
        let count = mic.effective_channel_count();
        let offset = if count == 0 { 0 } else { mic.channel_offset.max(0) };
        let mut mic_channels = InputChannelOption::list(channels_of(&input_devices, &microphone));
        // Reglage qui depasse les canaux de l'entree : garde et montre tel quel.
        if !mic_channels.iter().any(|option| option.matches(offset, count)) {
            mic_channels.push(InputChannelOption::outside(offset, count));
        }

        let gestures = catalog::resolve(Some(&draft.shortcuts));
        let row = |definition: &'static ShortcutDefinition| {
            let gesture = gestures.get(definition.key).cloned();
            ShortcutRowViewModel::new(definition, gesture.unwrap_or_else(|| definition.default_gesture.to_owned()))
        };
        let shortcuts: Vec<_> = catalog::ALL.iter().map(row).collect();

        let settings = Rc::new_cyclic(|this: &Weak<Self>| Self {
            is_air_locked: applier.is_air_held(),
            baseline: Observable::default(),
            trusted_changed: Trigger::default(),
            console,
            status: Observable::default(),
            has_error: Observable::default(),
            is_busy: Observable::default(),
            server_url: Observable::new(draft.server_url.clone()),
            client_name: Observable::new(draft.client_name.clone()),
            studio_local_by_default: Observable::new(draft.air_mode == "StudioLocal"),
            update_url: Observable::new(draft.update_url.clone().unwrap_or_default()),
            output_devices,
            input_devices,
            buses,
            microphone: Observable::new(microphone),
            microphone_latency_ms: Observable::new(mic.latency_ms),
            microphone_channel: Observable::new((offset, count)),
            microphone_channel_options: Observable::new(mic_channels),
            microphone_on_air_level_db: Observable::new(mic.on_air_level_db),
            server_path_prefix: Observable::new(draft.server_path_prefix.clone().unwrap_or_default()),
            client_path_prefix: Observable::new(draft.client_path_prefix.clone().unwrap_or_default()),
            cache_mb: Observable::new(i32::try_from(draft.cache_bytes / MEGABYTE).unwrap_or(i32::MAX)),
            high_pass_hz: Observable::new(voice.high_pass_hz),
            gate_enabled: Observable::new(voice.gate_enabled),
            gate_threshold_dbfs: Observable::new(voice.gate_threshold_dbfs),
            compressor_enabled: Observable::new(voice.compressor_enabled),
            compressor_threshold_dbfs: Observable::new(voice.compressor_threshold_dbfs),
            compressor_ratio: Observable::new(voice.compressor_ratio),
            makeup_gain_db: Observable::new(voice.makeup_gain_db),
            limiter_enabled: Observable::new(voice.limiter_enabled),
            limiter_ceiling_dbfs: Observable::new(voice.limiter_ceiling_dbfs),
            takes_directory: Observable::new(voice.takes_directory.unwrap_or_default()),
            shortcut_groups: ShortcutGroupViewModel::of(&shortcuts),
            shortcuts,
            log_level: Observable::new(draft.log_level.clone()),
            reduce_motion: Observable::new(draft.reduce_motion),
            apply_command: Command::future(this, |vm: Rc<Self>| async move { vm.apply().await }),
            forget_fingerprint_command: Command::future(this, |vm: Rc<Self>| async move { vm.forget_fingerprint().await }),
            check_updates_command: Command::future(this, |vm: Rc<Self>| async move { vm.check_updates().await }),
            reset_shortcuts_command: Command::new(this, Self::reset_shortcuts),
            export_shortcuts_command: Command::future(this, |vm: Rc<Self>| async move { vm.export_shortcuts().await }),
            import_shortcuts_command: Command::future(this, |vm: Rc<Self>| async move { vm.import_shortcuts().await }),
            clear_cache_command: Command::future(this, |vm: Rc<Self>| async move { vm.clear_cache().await }),
            refresh_devices_command: Command::future(this, |vm: Rc<Self>| async move { vm.refresh_devices().await }),
            options,
        });
        let this = Rc::downgrade(&settings);
        settings.microphone.changed(&this, Self::on_microphone_changed);
        for row in &settings.shortcuts {
            row.gesture.changed(&this, |vm, _| vm.refresh_shortcut_conflicts());
        }
        settings.refresh_shortcut_conflicts();
        settings.baseline.set(settings.form());
        settings
    }

    fn set_status(&self, text: impl Into<String>, is_error: bool) {
        self.status.set(text.into());
        self.has_error.set(is_error);
    }

    pub fn footer_is_error(&self) -> bool {
        self.has_error.get() && !self.status.with(String::is_empty)
    }

    /// Dossier des reglages du poste, ou s'ecrit aussi son journal.
    pub fn log_directory(&self) -> String {
        self.folder().to_string_lossy().into_owned()
    }

    fn folder(&self) -> PathBuf {
        let path = self.options.config.storage_path();
        path.parent().map(Path::to_owned).unwrap_or_default()
    }

    // ---- serveur

    /// `None` : le poste n'a pas de mise a jour automatique.
    pub fn updates(&self) -> Option<Rc<AppUpdateService>> {
        self.options.updates.clone()
    }

    fn update_feed(&self) -> Option<String> {
        ClientConfig::derive_update_url(Some(&self.update_url.get()), Some(self.server_url.get().trim()))
    }

    pub fn effective_update_url_text(&self) -> String {
        match self.update_feed() {
            Some(url) => format!("Flux utilisé : {url}"),
            None => "Flux utilisé : aucun (adresse du serveur vide)".to_owned(),
        }
    }

    /// Les deux modes proposes a la connexion.
    pub fn modes(&self) -> Vec<Rc<ConnectModeOption>> {
        ConnectModeOption::all().into()
    }

    /// Mode propose par defaut a la connexion, lie a `studio_local_by_default`.
    pub fn default_mode(&self) -> Rc<ConnectModeOption> {
        let [remote, studio] = ConnectModeOption::all();
        if self.studio_local_by_default.get() { studio } else { remote }
    }

    pub fn set_default_mode(&self, mode: Option<Rc<ConnectModeOption>>) {
        if let Some(mode) = mode {
            self.studio_local_by_default.set(mode.studio_local);
        }
    }

    fn typed_url(&self) -> Option<Url> {
        self.server_url.with(|url| Url::parse(url.trim())).ok()
    }

    /// Hote et port de l'adresse saisie, si elle est en https.
    fn typed_https(&self) -> Option<(String, u16)> {
        let url = self.typed_url().filter(|url| url.scheme() == "https")?;
        Some((url.host_str()?.to_owned(), url.port_or_known_default()?))
    }

    /// Empreinte enregistree pour l'adresse saisie : ce qu'« Oublier l'empreinte » a a oublier.
    pub fn has_trusted_fingerprint(&self) -> bool {
        self.trusted_changed.track();
        self.typed_https()
            .is_some_and(|(host, port)| self.options.config.read(|config| config.find_trusted_server(&host, port).is_some()))
    }

    /// « Certificat du serveur : empreinte SHA-256 …, auto-signé, enregistré le … » (ADR-0039), ou ce qui l'explique.
    pub fn server_certificate_text(&self) -> String {
        self.trusted_changed.track();
        if self.typed_url().is_none() {
            return "Certificat du serveur : renseignez d'abord l'adresse du serveur.".to_owned();
        }
        let Some((host, port)) = self.typed_https() else {
            return "Connexion non chiffrée (http) : le poste bascule en https à la connexion si le serveur annonce TLS.".to_owned();
        };
        match self.options.config.read(|config| config.find_trusted_server(&host, port).cloned()) {
            None => {
                "Certificat du serveur : aucune empreinte enregistrée pour cette adresse ; elle sera enregistrée au premier contact (un \
                     certificat reconnu par une autorité n'est jamais épinglé)."
                    .to_owned()
            }
            Some(trusted) => format!(
                "Certificat du serveur : empreinte SHA-256 {}, auto-signé, enregistré le {}.",
                trusted.fingerprint_sha256,
                to_local(trusted.first_seen_utc).format("%d/%m/%Y %H:%M")
            ),
        }
    }

    /// Retire l'empreinte tout de suite, sans attendre Enregistrer : c'est ce qui debloque un poste devant un serveur reinstalle.
    async fn forget_fingerprint(&self) {
        let Some((host, port)) = self.typed_https() else {
            self.set_status("Aucune empreinte à oublier : l'adresse n'est pas en https.", true);
            return;
        };
        if !self.options.config.update(|config| config.forget_trusted_server(&host, port)) {
            self.set_status(format!("Aucune empreinte enregistrée pour {host}:{port}."), false);
            return;
        }
        self.trusted_changed.raise();
        match self.save_config().await {
            Ok(()) => self.set_status(
                format!("Empreinte oubliée : le prochain contact avec {host}:{port} enregistrera le certificat présenté."),
                false,
            ),
            Err(problem) => self.set_status(
                format!("Empreinte oubliée en mémoire, mais enregistrement impossible : {problem}"),
                true,
            ),
        }
    }

    async fn save_config(&self) -> Result<(), String> {
        let config = self.options.config.clone();
        let saved = written(move || config.save().map_err(|error| error.to_string())).await;
        saved.unwrap_or_else(|| Err(INTERRUPTED.to_owned()))
    }

    /// Sur l'adresse telle que saisie, meme pas encore enregistree ; le resultat s'affiche dans la ligne d'etat du service.
    async fn check_updates(&self) {
        if let Some(updates) = &self.options.updates {
            updates.check_now(self.update_feed().as_deref()).await;
        }
    }

    // ---- micro

    pub fn microphone_channel_options(&self) -> Vec<Rc<InputChannelOption>> {
        self.microphone_channel_options.get()
    }

    pub fn selected_microphone_channel(&self) -> Option<Rc<InputChannelOption>> {
        let (offset, count) = self.microphone_channel.get();
        self.microphone_channel_options.with(|options| {
            let chosen = options.iter().find(|option| option.matches(offset, count));
            chosen.or(options.first()).cloned()
        })
    }

    pub fn set_selected_microphone_channel(&self, option: Option<Rc<InputChannelOption>>) {
        if let Some(option) = option {
            let offset = if option.count == 0 { 0 } else { option.offset.max(0) };
            self.microphone_channel.set((offset, option.count));
        }
    }

    fn on_microphone_changed(&self, device: &Rc<DeviceOption>) {
        // Autre entree : ses canaux ; un canal qu'elle n'a pas revient a « tous les canaux ».
        let options = InputChannelOption::list(channels_of(&self.input_devices, device));
        let (offset, count) = self.microphone_channel.get();
        if !options.iter().any(|option| option.matches(offset, count)) {
            self.microphone_channel.set((0, 0));
        }
        self.microphone_channel_options.set(options);
    }

    // ---- raccourcis

    /// Conflits ecrits sur chaque ligne (regle T6) : meme touche qu'une autre commande ou geste illisible, qui bloquent l'enregistrement, ou touche qui a un
    /// autre sens dans le reste du poste, simple avertissement.
    fn refresh_shortcut_conflicts(&self) {
        let reserved = self.options.reserved;
        let gestures: Vec<String> = self.shortcuts.iter().map(|row| row.gesture.get().trim().to_owned()).collect();
        for (row, gesture) in self.shortcuts.iter().zip(&gestures) {
            let twin = || {
                self.shortcuts.iter().zip(&gestures).find(|(other, theirs)| {
                    !Rc::ptr_eq(other, row) && catalog::same_gesture(theirs, gesture) && reserved(other.definition, theirs).is_none()
                })
            };
            let blocking = if !catalog::is_valid_gesture(gesture) {
                Some(format!("Touche illisible : « {gesture} »"))
            } else {
                reserved(row.definition, gesture)
                    .or_else(|| twin().map(|(twin, _)| format!("Même touche que « {} » : choisissez-en une autre", twin.label())))
            };
            row.is_blocking.set(blocking.is_some());
            row.conflict.set(blocking.unwrap_or_else(|| {
                let usual = catalog::meaning_of(row.definition.default_gesture);
                let other_meaning = catalog::meaning_of(gesture).filter(|meaning| !row.is_default() && Some(*meaning) != usual);
                other_meaning.map_or_else(String::new, |meaning| {
                    format!(
                        "Ailleurs dans le poste, {} veut dire : {}",
                        catalog::display(gesture),
                        meaning.meaning_text()
                    )
                })
            }));
        }
    }

    /// Conflits qui bloquent l'enregistrement.
    pub fn shortcut_conflict_count(&self) -> usize {
        self.shortcuts.iter().filter(|row| row.is_blocking.get()).count()
    }

    fn reset_shortcuts(&self) {
        for row in &self.shortcuts {
            row.restore_default();
        }
        self.set_status("Raccourcis remis par défaut (à enregistrer).", false);
    }

    /// Cle → geste, pour dupliquer un poste.
    pub fn export_shortcuts_json(&self) -> String {
        let gestures: IndexMap<&str, String> = self
            .shortcuts
            .iter()
            .map(|row| (row.definition.key, row.gesture.get().trim().to_owned()))
            .collect();
        let json = presentation_json::SETTINGS.to_vec(&gestures).unwrap_or_default();
        String::from_utf8(json).unwrap_or_default()
    }

    /// Rend le nombre de raccourcis lus.
    pub fn import_shortcuts_json(&self, json: &str) -> Result<usize, String> {
        let read = presentation_json::SETTINGS.from_str::<Option<IndexMap<String, Option<String>>>>(json.trim_start_matches('\u{feff}'));
        let gestures = read.map_err(|error| error.to_string())?.unwrap_or_default();
        let mut count = 0;
        for row in &self.shortcuts {
            let gesture = gestures.get(row.definition.key).and_then(Option::as_deref).map(str::trim);
            if let Some(gesture) = gesture.filter(|gesture| !gesture.is_empty()) {
                row.gesture.set(gesture);
                count += 1;
            }
        }
        Ok(count)
    }

    async fn export_shortcuts(&self) {
        let (path, json) = (self.folder().join("raccourcis.json"), self.export_shortcuts_json());
        let shown = path.display().to_string();
        match written(move || std::fs::write(path, json)).await {
            Some(Ok(())) => self.set_status(format!("Raccourcis exportés dans {shown}"), false),
            Some(Err(error)) => self.set_status(format!("Export impossible : {error}"), true),
            None => self.set_status(format!("Export impossible : {INTERRUPTED}"), true),
        }
    }

    async fn import_shortcuts(&self) {
        let folder = self.log_directory();
        let file = self.options.dialogs.pick_file("Raccourcis (*.json)|*.json", Some(&folder)).await;
        let Some(file) = file else { return };
        let text = match blocking(move || std::fs::read_to_string(file)).await {
            Some(text) => text.map_err(|error| error.to_string()),
            None => Err("lecture interrompue".to_owned()),
        };
        match text.and_then(|json| self.import_shortcuts_json(&json)) {
            Ok(count) => {
                let s = if count > 1 { "s" } else { "" };
                self.set_status(format!("{count} raccourci{s} importé{s} (à enregistrer)."), false);
            }
            Err(problem) => self.set_status(format!("Import impossible : {problem}"), true),
        }
    }

    // ---- journal

    pub fn log_level_options(&self) -> Vec<Rc<LogLevelOption>> {
        LogLevelOption::all().into()
    }

    /// Niveau choisi dans la liste ecrite en francais, lie a `log_level`.
    pub fn selected_log_level(&self) -> Rc<LogLevelOption> {
        let level = self.log_level.get();
        let options = LogLevelOption::all();
        options.iter().find(|option| option.value == level).unwrap_or(&options[0]).clone()
    }

    pub fn set_selected_log_level(&self, option: Option<Rc<LogLevelOption>>) {
        if let Some(option) = option {
            self.log_level.set(option.value);
        }
    }

    // ---- brouillon

    /// Les reglages en vigueur, avec ce que dit le formulaire.
    pub fn build_draft(&self) -> ClientConfig {
        self.fill(self.options.config.read(ClientConfig::draft))
    }

    /// Le formulaire seul. Ce que d'autres ecrans enregistrent pendant ce temps (volumes, stations, themes, fenetres) n'y est pas : ce n'est pas une
    /// modification en attente ici.
    fn form(&self) -> ClientConfig {
        self.fill(ClientConfig::default())
    }

    fn fill(&self, mut draft: ClientConfig) -> ClientConfig {
        let filled = |text: &Observable<String>| text.with(|text| Some(text.trim().to_owned()).filter(|text| !text.is_empty()));
        draft.server_url = self.server_url.get().trim().to_owned();
        draft.client_name = self.client_name.get().trim().to_owned();
        draft.air_mode = if self.studio_local_by_default.get() {
            "StudioLocal"
        } else {
            "Remote"
        }
        .to_owned();
        draft.update_url = filled(&self.update_url);
        draft.server_path_prefix = filled(&self.server_path_prefix);
        draft.client_path_prefix = filled(&self.client_path_prefix);
        draft.cache_bytes = i64::from(self.cache_mb.get()) * MEGABYTE;
        draft.log_level = self.log_level.get();
        draft.reduce_motion = self.reduce_motion.get();
        for bus in &self.buses {
            let config = bus.to_config();
            match bus.kind {
                BusKind::Air => draft.air = config,
                BusKind::AirB => draft.air_b = Some(config).filter(|config| config.device_id.as_deref() != Some(SAME_AS_PLAYER_A)),
                BusKind::Pfl => draft.pfl = config,
                BusKind::Cartwall => draft.cartwall = config,
            }
        }
        let (offset, count) = self.microphone_channel.get();
        draft.microphone = MicrophoneConfig {
            device_id: self.microphone.with(|device| device.id.clone()),
            latency_ms: self.microphone_latency_ms.get(),
            channel_count: count as i32,
            channel_offset: if count == 0 { 0 } else { offset },
            on_air_level_db: self.microphone_on_air_level_db.get(),
        };
        draft.voice_tracking = VoiceTrackingConfig {
            high_pass_hz: self.high_pass_hz.get(),
            gate_enabled: self.gate_enabled.get(),
            gate_threshold_dbfs: self.gate_threshold_dbfs.get(),
            compressor_enabled: self.compressor_enabled.get(),
            compressor_threshold_dbfs: self.compressor_threshold_dbfs.get(),
            compressor_ratio: self.compressor_ratio.get(),
            makeup_gain_db: self.makeup_gain_db.get(),
            limiter_enabled: self.limiter_enabled.get(),
            limiter_ceiling_dbfs: self.limiter_ceiling_dbfs.get(),
            takes_directory: filled(&self.takes_directory),
        };
        draft.shortcuts.clear();
        for row in self.shortcuts.iter().filter(|row| !row.is_default()) {
            draft.set_shortcut(row.definition.key, row.gesture.get().trim().to_owned());
        }
        draft
    }

    /// Quelque chose de « Ce poste » a change depuis l'ouverture ou le dernier enregistrement.
    pub fn is_dirty(&self) -> bool {
        self.baseline.with(|baseline| *baseline != self.form()) || self.console.is_dirty()
    }

    /// Erreurs du brouillon : configuration, gestes, doublons, console.
    pub fn validate(&self, draft: &ClientConfig) -> Vec<String> {
        let mut errors = draft.validate();
        for row in &self.shortcuts {
            if !row.gesture.with(|gesture| catalog::is_valid_gesture(gesture)) {
                errors.push(format!("Raccourci « {} » : geste illisible ({})", row.label(), row.display()));
            }
        }
        errors.extend(catalog::conflicts(&catalog::resolve(Some(&draft.shortcuts))));
        for row in &self.shortcuts {
            if let Some(reserved) = (self.options.reserved)(row.definition, row.gesture.get().trim()) {
                errors.push(format!("Raccourci « {} » : {reserved}", row.label()));
            }
        }
        if self.is_air_locked && !self.options.config.read(|config| config.air.same_as(&draft.air)) {
            errors.push(
                "Ce poste tient l'antenne : la sortie antenne ne peut pas changer maintenant (rendez d'abord la main au serveur)"
                    .to_owned(),
            );
        }
        errors.extend(self.console.validate());
        errors
    }

    // ---- actions

    /// Enregistrer : valide, applique, ecrit client.json et console.json.
    pub(crate) async fn apply(&self) {
        let draft = self.build_draft();
        let errors = self.validate(&draft);
        if !errors.is_empty() {
            self.set_status(errors.join(" · "), true);
            return;
        }
        self.is_busy.set(true);
        let (text, is_error) = match self.commit(draft).await {
            Ok(text) => (text, false),
            Err(problem) => (problem, true),
        };
        self.is_busy.set(false);
        self.set_status(text, is_error);
    }

    /// Ce qui se change pendant l'enregistrement reste a enregistrer.
    async fn commit(&self, draft: ClientConfig) -> Result<String, String> {
        let (form, console) = (self.form(), self.console.build_mapping());
        let has_console = self.options.console_service.is_some() || self.console.is_dirty();
        let previous = self.options.config.read(ClientConfig::draft);
        let result = self.options.applier.apply(previous, draft.clone()).await;
        if !result.ok {
            return Err(result.messages.join(" · "));
        }
        self.options.config.update(|config| copy_into(config, &draft));
        self.save_config()
            .await
            .map_err(|problem| format!("Enregistrement impossible : {problem}"))?;
        if has_console {
            self.save_console(console)
                .await
                .map_err(|problem| format!("Console : enregistrement impossible : {problem}"))?;
        }
        self.baseline.set(form);
        let mut messages = result.messages;
        if result.restart_required {
            messages.push("Certains réglages audio prendront effet au prochain lancement".to_owned());
        }
        Ok(if messages.is_empty() {
            "Paramètres enregistrés.".to_owned()
        } else {
            format!("Paramètres enregistrés · {}", messages.join(" · "))
        })
    }

    /// Ecrite a cote des reglages ; la liaison n'est rouverte que si l'adresse ou le decoupage a change.
    async fn save_console(&self, mapping: ConsoleMapping) -> Result<(), String> {
        let saving = mapping.clone();
        let saved = written(move || saving.save(None).map_err(|error| error.to_string())).await;
        saved.unwrap_or_else(|| Err(INTERRUPTED.to_owned()))?;
        if let Some(service) = &self.options.console_service {
            service.apply(mapping.clone());
        }
        self.console.committed(mapping);
        Ok(())
    }

    /// Rien n'est perdu, les fichiers sont retelecharges au besoin : question normale, le verbe en vert.
    async fn clear_cache(&self) {
        let question = ConfirmRequest::normal(
            "Vider le cache de ce poste ?",
            "Les fichiers audio mis en cache sur ce poste sont supprimés ; ils seront retéléchargés au besoin.",
            "Vider le cache",
        );
        if !self.options.dialogs.confirm(question).await {
            return;
        }
        let cache = self.folder().join("cache");
        match blocking(move || empty(&cache)).await {
            Some(Ok((count, bytes))) => {
                let s = if count > 1 { "s" } else { "" };
                self.set_status(
                    format!("Cache vidé : {count} fichier{s}, {} Mo.", bytes / MEGABYTE.unsigned_abs()),
                    false,
                );
            }
            Some(Err(error)) => self.set_status(format!("Cache : {error}"), true),
            None => self.set_status(format!("Cache : {INTERRUPTED}"), true),
        }
    }

    /// Les listes restent celles de l'ouverture ; on signale seulement ce qui est branche.
    async fn refresh_devices(&self) {
        let catalog = self.options.catalog.clone();
        let Some(devices) = blocking(move || AudioDevices::of(&*catalog)).await else {
            return;
        };
        // La premiere ligne est « par defaut ».
        let outputs = DeviceOption::outputs(&devices.outputs, &[]).len() - 1;
        let inputs = devices.inputs.len();
        let s = |count: usize| if count > 1 { "s" } else { "" };
        self.set_status(
            format!(
                "{outputs} sortie{} et {inputs} entrée{} détectée{} ; rouvrez la fenêtre pour actualiser les listes.",
                s(outputs),
                s(inputs),
                s(outputs + inputs)
            ),
            false,
        );
    }
}

const INTERRUPTED: &str = "écriture interrompue";

/// Canaux annonces par une entree ; « par défaut » : ceux de l'entree par defaut du systeme.
fn channels_of(inputs: &[Rc<DeviceOption>], device: &DeviceOption) -> usize {
    if device.id.is_some() {
        return device.channels;
    }
    let default = inputs.iter().find(|input| input.id.is_some() && input.is_default);
    default.map_or(0, |input| input.channels)
}

fn copy_into(target: &mut ClientConfig, source: &ClientConfig) {
    target.server_url = source.server_url.clone();
    target.client_name = source.client_name.clone();
    target.air_mode = source.air_mode.clone();
    target.update_url = source.update_url.clone();
    target.server_path_prefix = source.server_path_prefix.clone();
    target.client_path_prefix = source.client_path_prefix.clone();
    target.cache_bytes = source.cache_bytes;
    target.air = source.air.clone();
    target.air_b = source.air_b.clone();
    target.pfl = source.pfl.clone();
    target.cartwall = source.cartwall.clone();
    target.microphone = source.microphone.clone();
    target.voice_tracking = source.voice_tracking.clone();
    target.shortcuts = source.shortcuts.clone();
    target.log_level = source.log_level.clone();
    target.reduce_motion = source.reduce_motion;
    target.config_version = ClientConfig::CURRENT_VERSION;
}

/// Supprime les fichiers du dossier ; un fichier occupe reste. Rend leur nombre et leur taille.
fn empty(folder: &Path) -> std::io::Result<(usize, u64)> {
    if !folder.is_dir() {
        return Ok((0, 0));
    }
    let (mut count, mut bytes) = (0, 0);
    for entry in std::fs::read_dir(folder)? {
        let Ok(entry) = entry else { continue };
        let size = entry
            .metadata()
            .ok()
            .filter(std::fs::Metadata::is_file)
            .map(|metadata| metadata.len());
        if let Some(size) = size
            && std::fs::remove_file(entry.path()).is_ok()
        {
            count += 1;
            bytes += size;
        }
    }
    Ok((count, bytes))
}
