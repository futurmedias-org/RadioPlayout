//! Configuration du poste (version 2) : ce qui ne vient pas du serveur. Porte de `ClientConfig.cs`.
//!
//! Le fichier client.json contient [`ClientSettings`] ; [`ClientConfig`] y ajoute ce qui ne s'écrit jamais (jeton de la session ouverte, emplacement). [`SharedConfig`] est la
//! configuration vivante du poste, que l'interface, la politique de certificat et le renouvellement du jeton lisent et modifient ensemble.

use std::fmt;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use indexmap::IndexMap;
use radio_audio::recording::{AudioInputSettings, InputChannelMap, VoiceProcessorSettings};
use radio_audio::{AudioApi, AudioFormat};
use radio_automation::Event;
use radio_contracts::{DateTime, json, record, text};

use crate::client_folders;
use crate::client_themes::ThemePresetConfig;
use crate::error::Result;
use crate::files::{self, http_url, lock};
use crate::listen_volume::ListenChannel;
use crate::media_store::PathMapping;
use crate::{audio_api_policy, station_ordering};

record! {
    /// Réglages d'une sortie du poste (un bus : antenne, casque PFL, cartwall).
    pub struct AudioBusConfig {
        /// Identifiant du périphérique (WASAPI : id d'endpoint ; ASIO : « asio:Nom » ; Core Audio : UID) ; `None` = périphérique par défaut.
        pub device_id: Option<String>,
        /// « WasapiShared » (défaut), « WasapiExclusive », « Asio » ou « CoreAudio ». Sous macOS, toute valeur ouvre Core Audio ([`audio_api_policy::resolve`]).
        pub api: String = "WasapiShared".to_owned(),
        pub latency_ms: i32 = 20,
        /// Premier canal du périphérique où part la stéréo du bus : 0 = canaux 1-2 (défaut), 2 = canaux 3-4… Pour les périphériques multicanaux (matrice virtuelle, carte Dante, VBAN) ;
        /// les autres canaux restent muets.
        pub channel_offset: i32,
    }
}

impl AudioBusConfig {
    pub fn same_as(&self, other: &AudioBusConfig) -> bool {
        self.device_id == other.device_id
            && text::eq_ignore_case(&self.api, &other.api)
            && self.latency_ms == other.latency_ms
            && self.channel_offset == other.channel_offset
    }
}

record! {
    /// Micro du poste (Paramètres › Micro et voice tracking) : le même pour les prises du voice tracking et pour le micro à l'antenne du studio local.
    pub struct MicrophoneConfig {
        pub device_id: Option<String>,
        pub latency_ms: i32 = 20,
        /// Canaux lus sur un périphérique multicanal (Dante AVIO, matrice virtuelle, VBAN) : 0 (défaut) = tous, convertis par le pilote ; 1 = le canal `channel_offset` + 1 en mono, recopié
        /// à gauche et à droite ; 2 = la paire `channel_offset` + 1 et + 2 en stéréo.
        pub channel_count: i32,
        /// Premier canal lu (0 = canal 1), quand `channel_count` vaut 1 ou 2.
        pub channel_offset: i32,
        /// Niveau du micro à l'antenne (studio local), en dB, après le traitement de la voix : 0 = tel quel.
        pub on_air_level_db: f64,
    }
}

impl MicrophoneConfig {
    /// Niveaux proposés pour le micro à l'antenne, en dB.
    pub const MIN_ON_AIR_LEVEL_DB: f64 = -30.0;
    pub const MAX_ON_AIR_LEVEL_DB: f64 = 12.0;

    pub fn same_as(&self, other: &MicrophoneConfig) -> bool {
        self.same_input_as(other) && self.on_air_level_db == other.on_air_level_db
    }

    /// Même entrée à ouvrir (périphérique, latence, canaux) : sinon le micro se rouvre.
    pub fn same_input_as(&self, other: &MicrophoneConfig) -> bool {
        self.device_id == other.device_id
            && self.latency_ms == other.latency_ms
            && self.effective_channel_count() == other.effective_channel_count()
            && (self.effective_channel_count() == 0 || self.channel_offset == other.channel_offset)
    }

    /// Sélection réellement appliquée : 0, 1 ou 2 (une valeur hors de la liste revient à « tous les canaux »).
    pub fn effective_channel_count(&self) -> usize {
        match self.channel_count {
            1 => 1,
            2 => 2,
            _ => 0,
        }
    }

    fn first_channel(&self) -> usize {
        usize::try_from(self.channel_offset).unwrap_or(0)
    }

    /// Sélection écrite comme sur une console : « Canal 2 », « 1-2 », « tous les canaux ».
    pub fn channel_label(&self) -> String {
        InputChannelMap::label(self.first_channel(), self.effective_channel_count())
    }

    /// Paramètres d'ouverture de l'entrée au format `format`, canaux choisis compris.
    pub fn to_input_settings(&self, api: AudioApi, format: AudioFormat) -> AudioInputSettings {
        let count = self.effective_channel_count();
        AudioInputSettings {
            channel_offset: if count == 0 { 0 } else { self.first_channel() },
            channel_count: count,
            ..AudioInputSettings::new(api, self.device_id.clone(), format, self.latency_ms.clamp(5, 200) as u32)
        }
    }
}

record! {
    /// Traitement de la voix à l'enregistrement (sous-ensemble utile de [`VoiceProcessorSettings`]) et dossier des prises.
    pub struct VoiceTrackingConfig {
        pub high_pass_hz: f64 = 80.0,
        pub gate_enabled: bool = true,
        pub gate_threshold_dbfs: f64 = -45.0,
        pub compressor_enabled: bool = true,
        pub compressor_threshold_dbfs: f64 = -18.0,
        pub compressor_ratio: f64 = 3.0,
        pub makeup_gain_db: f64 = 4.0,
        pub limiter_enabled: bool = true,
        pub limiter_ceiling_dbfs: f64 = -1.0,
        /// Dossier des prises locales ; `None` = le dossier « vt » des réglages.
        pub takes_directory: Option<String>,
    }
}

impl VoiceTrackingConfig {
    pub fn to_processor_settings(&self) -> VoiceProcessorSettings {
        VoiceProcessorSettings {
            high_pass_hz: self.high_pass_hz,
            gate_enabled: self.gate_enabled,
            gate_threshold_dbfs: self.gate_threshold_dbfs,
            compressor_enabled: self.compressor_enabled,
            compressor_threshold_dbfs: self.compressor_threshold_dbfs,
            compressor_ratio: self.compressor_ratio,
            makeup_gain_db: self.makeup_gain_db,
            limiter_enabled: self.limiter_enabled,
            limiter_ceiling_dbfs: self.limiter_ceiling_dbfs,
            ..VoiceProcessorSettings::DEFAULT
        }
    }

    pub fn same_as(&self, other: &VoiceTrackingConfig) -> bool {
        self == other
    }
}

record! {
    /// Volumes d'écoute du poste, en pourcents (0 à 100) : ce qu'on entend au casque dans l'éditeur de cue, l'éditeur de mix et la pré-écoute. Ils ne changent ni l'antenne ni le gain d'un
    /// élément. Un fichier d'avant ces clés donne 100 % partout.
    pub struct ListenVolumeConfig {
        pub cue_percent: i32 = ListenVolumeConfig::FULL_PERCENT,
        pub mix_percent: i32 = ListenVolumeConfig::FULL_PERCENT,
        pub pfl_percent: i32 = ListenVolumeConfig::FULL_PERCENT,
    }
}

impl ListenVolumeConfig {
    pub const FULL_PERCENT: i32 = 100;

    /// Un fichier édité à la main ne peut pas pousser le casque au-delà de 100 % ni donner un volume négatif.
    pub fn normalize(&mut self) {
        for percent in [&mut self.cue_percent, &mut self.mix_percent, &mut self.pfl_percent] {
            *percent = (*percent).clamp(0, Self::FULL_PERCENT);
        }
    }

    pub fn of(&self, channel: ListenChannel) -> i32 {
        match channel {
            ListenChannel::Cue => self.cue_percent,
            ListenChannel::Mix => self.mix_percent,
            ListenChannel::Pfl => self.pfl_percent,
        }
    }

    pub fn set(&mut self, channel: ListenChannel, percent: i32) {
        match channel {
            ListenChannel::Cue => self.cue_percent = percent,
            ListenChannel::Mix => self.mix_percent = percent,
            ListenChannel::Pfl => self.pfl_percent = percent,
        }
    }
}

record! {
    /// Serveur dont le certificat a été accepté au premier contact (TOFU, ADR-0039) : hôte, port, empreinte SHA-256 « AB:CD:… » et date du premier contact. Un certificat reconnu par une
    /// autorité publique n'est jamais épinglé.
    pub struct TrustedServerConfig {
        pub host: String,
        pub port: i32,
        pub fingerprint_sha256: String,
        pub first_seen_utc: DateTime,
    }
}

impl TrustedServerConfig {
    pub fn matches(&self, host: &str, port: u16) -> bool {
        self.port == i32::from(port) && text::eq_ignore_case(&self.host, host)
    }
}

record! {
    /// Place de la fenêtre principale, gardée d'une session à l'autre : position en pixels d'écran, taille hors plein écran, plein écran.
    pub struct WindowPlacementConfig {
        pub x: i32,
        pub y: i32,
        pub width: f64,
        pub height: f64,
        pub maximized: bool,
    }
}

record! {
    /// Un écran du rail affiché dans sa propre fenêtre, et la place de cette fenêtre.
    pub struct DetachedScreenConfig {
        pub key: String,
        pub place: WindowPlacementConfig,
    }
}

record! {
    /// Contenu de client.json. Le mot de passe n'y est jamais écrit, ni aucun jeton (contrat 1.23 : « Rester connecté » garde la session protégée dans session.dat,
    /// [`SessionVault`](crate::SessionVault)). Un fichier de version 1 est migré à la lecture (ancien périphérique unique appliqué au PFL et au cartwall).
    pub struct ClientSettings {
        pub config_version: i32 = ClientConfig::CURRENT_VERSION,
        pub server_url: String,
        pub last_user: Option<String>,
        /// Dernière station ouverte sur ce poste : proposée de nouveau à la connexion ; absente du compte, la première de `station_order`.
        pub last_station: Option<String>,
        /// Ordre des stations voulu sur ce poste (barre de titre, écran de connexion, Paramètres), par code de station ([`station_ordering`]). Vide = l'ordre du serveur.
        pub station_order: Vec<String>,
        /// Jeton écrit en clair par un poste antérieur : lu une fois pour passer dans le coffre ([`ClientConfig::take_legacy_session_token`]), jamais réécrit. Toujours `None` après la lecture.
        pub session_token: Option<String>; omit_null,
        /// « Rester connecté », coché à la dernière connexion : la case reprend ce choix (une préférence, pas un secret).
        pub stay_signed_in: bool,
        /// « Remote » (télécommande, défaut) ou « StudioLocal ».
        pub air_mode: String = "Remote".to_owned(),
        pub client_name: String = files::machine_name(),
        /// Préfixe serveur → préfixe client (lettre réseau) pour lire les fichiers en SMB ; vide = téléchargement HTTP.
        pub server_path_prefix: Option<String>,
        pub client_path_prefix: Option<String>,
        pub cache_bytes: i64 = 2 * 1024 * 1024 * 1024,
        pub air: AudioBusConfig,
        /// Carte son propre au player B (studio local) ; `None` = le player B sort sur le bus antenne comme le player A.
        pub air_b: Option<AudioBusConfig>,
        pub pfl: AudioBusConfig,
        pub cartwall: AudioBusConfig,
        pub microphone: MicrophoneConfig,
        pub voice_tracking: VoiceTrackingConfig,
        /// Volumes d'écoute (cue, mix, PFL) : se règlent sur les écrans qui écoutent et s'enregistrent tout de suite, hors du brouillon des Paramètres.
        pub listen_volume: ListenVolumeConfig,
        /// Raccourcis remappés : clé de commande → geste (« Ctrl+Return », « F10 »…), casse de la clé indifférente ([`ClientConfig::shortcut`]). Absent = valeur par défaut.
        pub shortcuts: IndexMap<String, String>,
        /// Niveau du journal du poste : Information (défaut), Debug, Warning.
        pub log_level: String = "Information".to_owned(),
        /// Toujours réduire les animations, quel que soit le réglage du système. Faux (défaut) = suivre le système.
        pub reduce_motion: bool,
        /// Place de la fenêtre principale ; `None` tant qu'elle n'a jamais été fermée (elle s'ouvre alors en plein écran disponible).
        pub main_window: Option<WindowPlacementConfig>,
        /// Écrans détachés à la dernière fermeture (clé de l'écran, place) : ils se rouvrent dans leur fenêtre tant que l'écran qui les affichait est branché.
        pub detached_screens: Vec<DetachedScreenConfig>,
        /// Thèmes sur mesure enregistrés sur ce poste (Paramètres › Apparence, ADR-0050) : les valeurs proposées, jamais une palette complète.
        pub theme_presets: Vec<ThemePresetConfig>,
        /// Thème appliqué à ce poste (identifiant dans `theme_presets`) ; `None` = le thème d'origine.
        pub active_theme_id: Option<String>,
        /// Adresse du flux de mise à jour du poste (ADR-0037) ; vide = « adresse du serveur + /updates/ », voir [`ClientConfig::effective_update_url`].
        pub update_url: Option<String>,
        /// Certificats de serveurs acceptés au premier contact (ADR-0039) ; « Oublier l'empreinte » retire l'entrée.
        pub trusted_servers: Vec<TrustedServerConfig>,
        /// Champs de la version 1, lus pour la migration seulement (jamais réécrits une fois migrés).
        pub audio_device_id: Option<String>; omit_null,
        pub audio_api: Option<String>; omit_null,
    }
}

/// Configuration du poste : une valeur, qu'on copie pour en faire un brouillon ([`draft`](Self::draft)). Les champs du fichier se lisent et se modifient directement.
#[derive(Clone, Default, PartialEq)]
pub struct ClientConfig {
    settings: ClientSettings,
    /// Jeton de la session ouverte, en mémoire seulement (contrat 1.23, ADR-0016) : il sert à changer d'antenne sans repasser par la connexion. Il ne s'écrit jamais.
    pub session_token: Option<String>,
    legacy_session_token: Option<String>,
    /// Fichier d'où vient la configuration (et où elle se sauve) ; `None` = emplacement par défaut.
    pub storage_path: Option<PathBuf>,
}

impl Deref for ClientConfig {
    type Target = ClientSettings;
    fn deref(&self) -> &ClientSettings {
        &self.settings
    }
}

impl DerefMut for ClientConfig {
    fn deref_mut(&mut self) -> &mut ClientSettings {
        &mut self.settings
    }
}

/// Sans les jetons : une configuration peut finir dans un journal.
impl fmt::Debug for ClientConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClientConfig")
            .field("storage_path", &self.storage_path)
            .field("server_url", &self.server_url)
            .field("session_token", &self.session_token.as_ref().map(|_| "…"))
            .finish_non_exhaustive()
    }
}

impl From<ClientSettings> for ClientConfig {
    /// Migre des réglages lus ailleurs que par [`ClientConfig::parse`].
    fn from(settings: ClientSettings) -> Self {
        let mut config = ClientConfig {
            settings,
            ..ClientConfig::default()
        };
        config.migrate();
        config
    }
}

impl ClientConfig {
    pub const CURRENT_VERSION: i32 = 2;

    pub fn new() -> Self {
        Self::default()
    }

    pub fn default_path() -> PathBuf {
        client_folders::path_of("client.json")
    }

    /// Fichier absent ou corrompu : configuration vide, l'écran de connexion redemande.
    pub fn load(path: Option<&Path>) -> Self {
        let path = path.map_or_else(Self::default_path, Path::to_path_buf);
        let mut config = files::read_all_text(&path)
            .ok()
            .and_then(|json| Self::parse(&json).ok())
            .unwrap_or_default();
        config.storage_path = Some(path);
        config
    }

    /// Lit une configuration (v1 ou v2) et la migre à la version courante.
    pub fn parse(json: &str) -> Result<Self> {
        Ok(json::from_str::<Option<ClientSettings>>(json)?.unwrap_or_default().into())
    }

    /// v1 → v2 : le périphérique unique devient celui du PFL et du cartwall ; l'antenne reste sur le périphérique par défaut.
    fn migrate(&mut self) {
        self.legacy_session_token = self.settings.session_token.take();
        self.listen_volume.normalize();
        // Un fichier v1 n'a pas de configVersion (la valeur par défaut est donc la courante) : la présence des anciens champs fait foi.
        let device_id = self.audio_device_id.take();
        let api = self.audio_api.take().filter(|a| !a.is_empty());
        if api.is_some() || device_id.as_ref().is_some_and(|d| !d.is_empty()) {
            let bus = AudioBusConfig {
                device_id,
                api: api.unwrap_or_else(|| "WasapiShared".to_owned()),
                ..AudioBusConfig::default()
            };
            self.pfl = bus.clone();
            self.cartwall = bus;
            self.config_version = 2;
        }
        self.config_version = self.config_version.max(2);
        // Deux clés qui ne diffèrent que par la casse : la dernière gagne, à la place de la première.
        for (key, gesture) in std::mem::take(&mut self.shortcuts) {
            self.set_shortcut(&key, gesture);
        }
        self.station_order = station_ordering::clean(&self.station_order);
    }

    /// Geste remappé d'une commande.
    pub fn shortcut(&self, command: &str) -> Option<&str> {
        let entry = self.shortcuts.iter().find(|(k, _)| text::eq_ignore_case(k, command));
        entry.map(|(_, gesture)| gesture.as_str())
    }

    pub fn set_shortcut(&mut self, command: &str, gesture: String) {
        match self.shortcuts.iter_mut().find(|(k, _)| text::eq_ignore_case(k, command)) {
            Some((_, current)) => *current = gesture,
            None => {
                self.shortcuts.insert(command.to_owned(), gesture);
            }
        }
    }

    /// Vrai si un geste était remappé.
    pub fn remove_shortcut(&mut self, command: &str) -> bool {
        let before = self.shortcuts.len();
        self.shortcuts.retain(|k, _| !text::eq_ignore_case(k, command));
        self.shortcuts.len() < before
    }

    /// Écrit la configuration à son emplacement, ou à `path`. Le fichier n'est remplacé qu'une fois le nouveau entier.
    pub fn save(&self, path: Option<&Path>) -> Result<()> {
        let path = path
            .or(self.storage_path.as_deref())
            .map_or_else(Self::default_path, Path::to_path_buf);
        files::create_parent(&path)?;
        files::write_atomic(&path, self.to_json()?.as_bytes())?;
        Ok(())
    }

    /// Erreur seulement si un réglage n'est pas un nombre fini, que JSON ne sait pas écrire.
    pub fn to_json(&self) -> Result<String> {
        Ok(files::native_newlines(json::FILE.to_string(&self.settings)?))
    }

    /// Copie pour l'édition (brouillon) : les réglages et leur emplacement, sans le jeton de la session.
    pub fn draft(&self) -> Self {
        ClientConfig {
            session_token: None,
            legacy_session_token: None,
            ..self.clone()
        }
    }

    /// Jeton laissé en clair dans client.json par un poste antérieur : rendu une fois (pour le coffre), puis oublié, et le fichier se réécrit sans lui.
    pub fn take_legacy_session_token(&mut self) -> Option<String> {
        self.legacy_session_token.take().filter(|t| !t.is_empty())
    }

    /// Flux de mise à jour réellement utilisé : `update_url` s'il est renseigné, sinon dérivé du serveur ; `None` sans serveur configuré.
    pub fn effective_update_url(&self) -> Option<String> {
        Self::derive_update_url(self.update_url.as_deref(), Some(&self.server_url))
    }

    /// Règle de dérivation, partagée avec la fenêtre Paramètres : adresse explicite prioritaire, sinon serveur + « /updates/ » ; toujours terminée par « / ».
    pub fn derive_update_url(update_url: Option<&str>, server_url: Option<&str>) -> Option<String> {
        if let Some(url) = update_url.map(str::trim).filter(|u| !u.is_empty()) {
            return Some(format!("{}/", url.trim_end_matches('/')));
        }
        http_url(server_url)?;
        Some(format!("{}/updates/", server_url?.trim().trim_end_matches('/')))
    }

    /// Vrai quand l'adresse du serveur est en https (liaison chiffrée).
    pub fn is_server_encrypted(&self) -> bool {
        http_url(Some(&self.server_url)).is_some_and(|u| u.scheme() == "https")
    }

    pub fn has_server(&self) -> bool {
        http_url(Some(&self.server_url)).is_some()
    }

    pub fn mapping(&self) -> Option<PathMapping> {
        let prefix = |p: &Option<String>| p.clone().filter(|p| !p.is_empty());
        Some(PathMapping {
            server_prefix: prefix(&self.server_path_prefix)?,
            client_prefix: prefix(&self.client_path_prefix)?,
        })
    }

    pub fn find_trusted_server(&self, host: &str, port: u16) -> Option<&TrustedServerConfig> {
        self.trusted_servers.iter().find(|t| t.matches(host, port))
    }

    /// Empreinte du serveur configuré (hôte et port de `server_url`) ; `None` en http ou sans premier contact.
    pub fn trusted_server_for_current_url(&self) -> Option<&TrustedServerConfig> {
        let url = http_url(Some(&self.server_url)).filter(|u| u.scheme() == "https")?;
        self.find_trusted_server(url.host_str()?, url.port_or_known_default()?)
    }

    /// Enregistre (ou remplace) l'empreinte de hôte:port.
    pub fn trust(&mut self, host: &str, port: u16, fingerprint: &str, first_seen_utc: DateTime) {
        self.trusted_servers.retain(|t| !t.matches(host, port));
        self.trusted_servers.push(TrustedServerConfig {
            host: host.trim().to_lowercase(),
            port: i32::from(port),
            fingerprint_sha256: Self::normalize_fingerprint(fingerprint),
            first_seen_utc,
        });
    }

    /// « Oublier l'empreinte » : vrai si une entrée existait.
    pub fn forget_trusted_server(&mut self, host: &str, port: u16) -> bool {
        let before = self.trusted_servers.len();
        self.trusted_servers.retain(|t| !t.matches(host, port));
        self.trusted_servers.len() < before
    }

    /// Empreinte au format canonique : hexadécimal majuscule, octets séparés par « : ».
    pub fn normalize_fingerprint(fingerprint: &str) -> String {
        let hex: Vec<char> = fingerprint
            .chars()
            .filter(char::is_ascii_hexdigit)
            .map(|c| c.to_ascii_uppercase())
            .collect();
        if hex.len() != 64 {
            return text::upper(fingerprint.trim());
        }
        let bytes: Vec<String> = hex.chunks(2).map(|pair| pair.iter().collect()).collect();
        bytes.join(":")
    }

    /// Vrai pour une empreinte SHA-256 « AB:CD:… » (32 octets).
    pub fn is_fingerprint(fingerprint: &str) -> bool {
        fingerprint.len() == 95
            && fingerprint.bytes().enumerate().all(|(i, b)| match i % 3 {
                2 => b == b':',
                _ => matches!(b, b'0'..=b'9' | b'A'..=b'F'),
            })
    }

    /// Règles de cohérence ; chaque message est affichable tel quel. Vide = valide.
    pub fn validate(&self) -> Vec<String> {
        let blank = |t: &str| t.trim().is_empty();
        let mut errors: Vec<String> = Vec::new();
        let mut check = |broken: bool, message: &str| {
            if broken {
                errors.push(message.to_owned());
            }
        };
        check(
            !blank(&self.server_url) && !self.has_server(),
            "Adresse du serveur invalide : attendu http://hote:port ou https://…",
        );
        let update_url = self.update_url.as_deref().filter(|u| !blank(u));
        check(
            update_url.is_some() && http_url(update_url).is_none(),
            "Adresse des mises à jour invalide : attendu http://hote:port/updates/ (ou vide pour la déduire du serveur)",
        );
        check(blank(&self.client_name), "Le nom du poste est obligatoire");
        check(
            !matches!(self.air_mode.as_str(), "Remote" | "StudioLocal"),
            "Mode d'antenne inconnu : Remote ou StudioLocal",
        );
        let buses = [
            ("antenne", Some(&self.air)),
            ("PFL", Some(&self.pfl)),
            ("cartwall", Some(&self.cartwall)),
            ("player B", self.air_b.as_ref()),
        ];
        for (name, bus) in buses.into_iter().filter_map(|(name, bus)| Some((name, bus?))) {
            check(!(5..=200).contains(&bus.latency_ms), &format!("Latence {name} : entre 5 et 200 ms"));
            match audio_api_policy::parse(&bus.api).filter(|a| *a != AudioApi::Null) {
                None => check(
                    true,
                    &format!("API audio {name} inconnue : WasapiShared, WasapiExclusive, Asio ou CoreAudio"),
                ),
                Some(api) => {
                    let asio = |id: &String| id.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("asio:"));
                    check(
                        bus.device_id.as_ref().is_some_and(|id| asio(id) != (api == AudioApi::Asio)),
                        &format!("Périphérique {name} : un pilote ASIO demande l'API Asio (et inversement)"),
                    );
                }
            }
        }
        let mic = &self.microphone;
        check(!(5..=200).contains(&mic.latency_ms), "Latence micro : entre 5 et 200 ms");
        check(
            !(0..=2).contains(&mic.channel_count),
            "Canal du micro : tous, un canal ou une paire",
        );
        check(!(0..=255).contains(&mic.channel_offset), "Canal du micro : entre 1 et 256");
        check(
            !(MicrophoneConfig::MIN_ON_AIR_LEVEL_DB..=MicrophoneConfig::MAX_ON_AIR_LEVEL_DB).contains(&mic.on_air_level_db),
            "Niveau du micro à l'antenne : entre -30 et +12 dB",
        );
        check(self.cache_bytes < 100 * 1024 * 1024, "Cache local : au moins 100 Mo");
        let empty = |p: &Option<String>| p.as_ref().is_none_or(String::is_empty);
        check(
            empty(&self.server_path_prefix) != empty(&self.client_path_prefix),
            "Correspondance de chemins : renseigner les deux préfixes, ou aucun",
        );
        // Une valeur indéfinie (NaN) n'est hors d'aucun intervalle, comme en C#.
        let outside = |v: f64, min: f64, max: f64| v < min || v > max;
        let vt = &self.voice_tracking;
        check(
            outside(vt.high_pass_hz, 0.0, 300.0),
            "Voice tracking : coupe-bas entre 0 (aucun) et 300 Hz",
        );
        check(
            outside(vt.gate_threshold_dbfs, -80.0, 0.0),
            "Voice tracking : seuil de gate entre -80 et 0 dBFS",
        );
        check(
            outside(vt.compressor_threshold_dbfs, -40.0, 0.0),
            "Voice tracking : seuil de compression entre -40 et 0 dBFS",
        );
        check(outside(vt.compressor_ratio, 1.0, 20.0), "Voice tracking : ratio entre 1 et 20");
        check(
            outside(vt.makeup_gain_db, 0.0, 24.0),
            "Voice tracking : gain de rattrapage entre 0 et 24 dB",
        );
        check(
            outside(vt.limiter_ceiling_dbfs, -6.0, 0.0),
            "Voice tracking : plafond du limiteur entre -6 et 0 dBFS",
        );
        check(
            !matches!(self.log_level.as_str(), "Information" | "Debug" | "Warning"),
            "Niveau de journal : Information, Debug ou Warning",
        );
        for (command, gesture) in &self.shortcuts {
            check(blank(gesture), &format!("Raccourci vide pour « {command} »"));
        }
        for t in &self.trusted_servers {
            if blank(&t.host) || !(1..=65535).contains(&t.port) {
                check(true, "Certificat épinglé : hôte et port (1 à 65535) obligatoires");
            } else {
                check(
                    !Self::is_fingerprint(&t.fingerprint_sha256),
                    &format!(
                        "Certificat épinglé pour « {}:{} » : empreinte SHA-256 attendue sous la forme AB:CD:… (32 octets)",
                        t.host, t.port
                    ),
                );
            }
        }
        errors
    }
}

/// La configuration vivante du poste, partagée entre l'interface et les services. Copier la valeur copie la référence. Les verrous sont courts : ne rien appeler du poste depuis
/// [`read`](Self::read) ou [`update`](Self::update).
#[derive(Clone, Debug, Default)]
pub struct SharedConfig(Arc<Shared>);

#[derive(Debug, Default)]
struct Shared {
    config: Mutex<ClientConfig>,
    session_token_renewed: Event<str>,
}

impl SharedConfig {
    pub fn new(config: ClientConfig) -> Self {
        SharedConfig(Arc::new(Shared {
            config: Mutex::new(config),
            session_token_renewed: Event::new(),
        }))
    }

    pub fn load(path: Option<&Path>) -> Self {
        Self::new(ClientConfig::load(path))
    }

    pub fn read<R>(&self, f: impl FnOnce(&ClientConfig) -> R) -> R {
        f(&lock(&self.0.config))
    }

    pub fn update<R>(&self, f: impl FnOnce(&mut ClientConfig) -> R) -> R {
        f(&mut lock(&self.0.config))
    }

    pub fn snapshot(&self) -> ClientConfig {
        lock(&self.0.config).clone()
    }

    /// Écrit la configuration. Sous le verrou : deux écritures en même temps se partageraient le fichier temporaire.
    pub fn save(&self) -> Result<()> {
        lock(&self.0.config).save(None)
    }

    pub fn storage_path(&self) -> PathBuf {
        self.read(|c| c.storage_path.clone()).unwrap_or_else(ClientConfig::default_path)
    }

    /// Jeton de session neuf (renouvellement glissant, reconnexion, code du téléphone) : il remplace celui de la session ouverte, en mémoire. Ceux qui gardent la session (« Rester
    /// connecté » face à un serveur antérieur à 1.23) l'apprennent par [`session_token_renewed`](Self::session_token_renewed) ; rien ne s'écrit en clair.
    pub fn remember_session_token(&self, token: Option<&str>) {
        self.update(|c| c.session_token = token.map(str::to_owned));
        if let Some(token) = token {
            self.0.session_token_renewed.raise(token);
        }
    }

    /// Jeton de la session ouverte remplacé (renouvellement, reconnexion) : le coffre d'une session gardée par son jeton porteur le suit.
    pub fn session_token_renewed(&self) -> &Event<str> {
        &self.0.session_token_renewed
    }

    pub fn same_as(&self, other: &SharedConfig) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl From<ClientConfig> for SharedConfig {
    fn from(config: ClientConfig) -> Self {
        Self::new(config)
    }
}
