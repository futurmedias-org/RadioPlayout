//! Porte de `ConsoleMapping.cs`.

use std::collections::HashSet;
use std::io;
use std::net::Ipv6Addr;
use std::path::{Path, PathBuf};

use radio_contracts::text::{eq_ignore_case, is_blank};
use radio_contracts::{record, wire_enum};
use uuid::Uuid;

use crate::automation_json;
use crate::remote::console_framing::ConsoleFraming;
use crate::remote::console_labels;
use crate::remote::console_learning::{ConsoleSignature, ConsoleTrigger};

wire_enum! {
    /// Pilote de console de studio du poste.
    pub enum ConsoleDriver {
        None = 0,
        /// DHD RM2200D : trames TCP sur le port 2200 (le PC ecoute la console, rien n'est renvoye), decouverte UDP sur 2201.
        DhdRm2200d = 1,
    }
}

wire_enum! {
    /// Impulsion (le front actif agit, comme un clic) ou suivi (le front actif demarre, le front relache arrete).
    pub enum ConsoleRuleMode { Pulse = 0, Tally = 1 }
}

wire_enum! {
    /// Ce que fait le relachement d'un deck suivi (mode Tally) : arret net ou fondu.
    pub enum ConsoleReleaseAction { Stop = 0, Fade = 1 }
}

wire_enum! {
    /// Ce qui declenche une regle depuis le protocole decode (ADR-0038, complement du 2026-09-24) : le fader a l'antenne (bit 0x4000 de l'etat de la tranche : ouvert et
    /// ON), la voie ON (bit 0x2000), une touche par son identifiant, ou — l'ancien mecanisme — une trame apprise par l'exemple (touches non identifiees).
    pub enum ConsoleTriggerKind {
        Learned = 0,
        FaderOnAir = 1,
        FaderOn = 2,
        Key = 3,
    }
}

wire_enum! {
    /// Action du poste declenchee par une regle de console.
    pub enum ConsoleActionKind {
        DeckAPlay = 0,
        DeckBPlay = 1,
        DeckAPfl = 2,
        DeckBPfl = 3,
        /// Case du cartwall (`cart_index`, 1 = premiere case de la page affichee).
        Cartwall = 4,
        PlayNext = 5,
        Fade = 6,
        Stop = 7,
        ModeAuto = 8,
        ModeAssist = 9,
        ModeLive = 10,
        /// Declencheur REST envoye au serveur (cle `server_key`) : les liaisons du serveur font le reste (listes d'actions nommees).
        ServerTrigger = 11,
    }
}

record! {
    /// Une regle : un declencheur (fader a l'antenne, voie ON, touche, ou trame apprise) et l'action du poste.
    pub struct ConsoleRule {
        pub id: String = ConsoleRule::new_id(),
        pub label: String,
        pub is_enabled: bool = true,
        /// Nature du declencheur ; les nouvelles regles suivent le fader a l'antenne.
        pub trigger: ConsoleTriggerKind = ConsoleTriggerKind::FaderOnAir,
        /// Trame de l'etat actif (fader ouvert, touche enfoncee), en hexadecimal ; vide = declencheur non appris (regles Learned, ou Key sans identifiant).
        pub on_hex: Option<String>,
        pub on_mask_hex: Option<String>,
        /// Trame de l'etat relache (fader ferme, touche relachee) ; vide = la regle n'agit qu'a l'activation.
        pub off_hex: Option<String>,
        pub off_mask_hex: Option<String>,
        pub action: ConsoleActionKind,
        pub mode: ConsoleRuleMode = ConsoleRuleMode::Tally,
        pub release: ConsoleReleaseAction,
        /// Case du cartwall, 1 = premiere case.
        pub cart_index: i32 = 1,
        /// Cle du declencheur REST (action ServerTrigger) ; « :off » lui est ajoute au relachement d'une regle suivie.
        pub server_key: Option<String>,
        /// Numero de fader (1..16) : le fader suivi par les declencheurs FaderOnAir / FaderOn ; informatif pour les autres.
        pub channel: Option<i32>,
        /// Identifiant 16 bits de la touche (declencheur Key), rempli par « Écouter la touche ».
        pub key_id: Option<i32>,
    }
}

fn signature_hex(s: Option<&ConsoleSignature>) -> (Option<String>, Option<String>) {
    let mask = s.filter(|s| !s.is_exact()).map(ConsoleSignature::mask_hex);
    (s.map(ConsoleSignature::compact_hex), mask)
}

impl ConsoleRule {
    pub const MAX_FADER: i32 = 16;

    /// Le declencheur est complet : fader choisi, touche identifiee, ou trame apprise.
    pub fn is_learned(&self) -> bool {
        match self.trigger {
            ConsoleTriggerKind::FaderOnAir | ConsoleTriggerKind::FaderOn => Self::is_valid_fader(self.channel),
            ConsoleTriggerKind::Key => self.key_id.is_some() || self.has_on_signature(),
            _ => self.has_on_signature(),
        }
    }

    pub fn has_on_signature(&self) -> bool {
        !is_blank(self.on_hex.as_deref())
    }

    pub fn has_release(&self) -> bool {
        !is_blank(self.off_hex.as_deref())
    }

    pub fn is_typed(&self) -> bool {
        self.trigger != ConsoleTriggerKind::Learned
    }

    pub fn on_signature(&self) -> Option<ConsoleSignature> {
        ConsoleSignature::try_parse(self.on_hex.as_deref(), self.on_mask_hex.as_deref())
    }

    pub fn off_signature(&self) -> Option<ConsoleSignature> {
        ConsoleSignature::try_parse(self.off_hex.as_deref(), self.off_mask_hex.as_deref())
    }

    /// Le front relache a un sens pour cette regle (mode Suivi d'une action qui le connait).
    pub fn release_matters(&self) -> bool {
        self.mode == ConsoleRuleMode::Tally && Self::uses_mode(self.action)
    }

    pub fn is_valid_fader(fader: Option<i32>) -> bool {
        fader.is_some_and(|f| (1..=Self::MAX_FADER).contains(&f))
    }

    /// Declencheur pour le reconnaisseur ; `None` tant que la regle n'est pas complete.
    pub fn to_trigger(&self) -> Option<ConsoleTrigger> {
        let fader = self.channel.filter(|_| Self::is_valid_fader(self.channel));
        match self.trigger {
            ConsoleTriggerKind::FaderOnAir => Some(ConsoleTrigger::for_fader(&self.id, fader?, true, self.release_matters())),
            ConsoleTriggerKind::FaderOn => Some(ConsoleTrigger::for_fader(&self.id, fader?, false, self.release_matters())),
            ConsoleTriggerKind::Key if self.key_id.is_some() => {
                Some(ConsoleTrigger::for_key(&self.id, self.key_id?, self.release_matters()))
            }
            ConsoleTriggerKind::Key | ConsoleTriggerKind::Learned => {
                Some(ConsoleTrigger::learned(&self.id, self.on_signature()?, self.off_signature()))
            }
            ConsoleTriggerKind::Unknown(_) => None,
        }
    }

    pub fn set_on(&mut self, s: Option<&ConsoleSignature>) {
        (self.on_hex, self.on_mask_hex) = signature_hex(s);
    }

    pub fn set_off(&mut self, s: Option<&ConsoleSignature>) {
        (self.off_hex, self.off_mask_hex) = signature_hex(s);
    }

    pub fn new_id() -> String {
        Uuid::new_v4().simple().to_string()[..8].to_owned()
    }

    /// Le mode Pulse / Tally a un sens pour cette action.
    pub fn uses_mode(a: ConsoleActionKind) -> bool {
        matches!(
            a,
            ConsoleActionKind::DeckAPlay
                | ConsoleActionKind::DeckBPlay
                | ConsoleActionKind::DeckAPfl
                | ConsoleActionKind::DeckBPfl
                | ConsoleActionKind::Cartwall
                | ConsoleActionKind::ServerTrigger
        )
    }

    pub fn uses_release(a: ConsoleActionKind) -> bool {
        matches!(a, ConsoleActionKind::DeckAPlay | ConsoleActionKind::DeckBPlay)
    }

    /// Action de transport (PLAY d'un deck et son STOP / FADE de relachement, PLAY NEXT, FADE, STOP) : ignoree en AUTO (verrou de transport, complement ADR-0008 du
    /// 2026-10). PFL, cartwall, modes et declencheur serveur restent actifs.
    pub fn is_transport(a: ConsoleActionKind) -> bool {
        matches!(
            a,
            ConsoleActionKind::DeckAPlay
                | ConsoleActionKind::DeckBPlay
                | ConsoleActionKind::PlayNext
                | ConsoleActionKind::Fade
                | ConsoleActionKind::Stop
        )
    }
}

record! {
    /// Fichier `console.json`, sans son emplacement.
    pub struct ConsoleMappingFile {
        pub version: i32 = ConsoleMapping::CURRENT_VERSION,
        pub driver: ConsoleDriver,
        pub host: String,
        pub port: i32 = ConsoleMapping::DEFAULT_PORT,
        pub framing: ConsoleFraming = ConsoleFraming::Dhd,
        /// Capture brute des trames dans `%LocalAppData%\RadioPlayout\console\capture-<date>.log` (diagnostic, decodage ulterieur).
        pub capture_enabled: bool,
        pub rules: Vec<ConsoleRule>,
    }
}

/// Configuration de la console du poste : pilote, adresse, decoupage des trames, capture, regles. Fichier `%LocalAppData%\RadioPlayout\console.json`, importable /
/// exportable tel quel (un poste se duplique en copiant le fichier). Version 2 (2026-09-24) : decoupage DHD par defaut et declencheurs types ; un fichier de version 1
/// garde ses regles apprises.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ConsoleMapping {
    pub file: ConsoleMappingFile,
    pub storage_path: Option<PathBuf>,
}

impl ConsoleMapping {
    pub const CURRENT_VERSION: i32 = 2;
    pub const DEFAULT_PORT: i32 = 2200;
    pub const DISCOVERY_PORT: i32 = 2201;

    pub fn is_configured(&self) -> bool {
        self.driver != ConsoleDriver::None && !self.host.trim().is_empty()
    }

    pub fn default_path() -> PathBuf {
        settings_dir().join("console.json")
    }

    pub fn default_capture_directory() -> PathBuf {
        settings_dir().join("console")
    }

    /// Sans chemin : [`default_path`](Self::default_path). Un fichier absent ou illisible donne une configuration vide, la fenetre Parametres redemande.
    pub fn load(path: Option<&Path>) -> Self {
        let path = path.map_or_else(Self::default_path, Path::to_owned);
        let read = automation_json::read_text(&path).ok().and_then(|json| Self::parse(&json).ok());
        ConsoleMapping {
            storage_path: Some(path),
            ..read.unwrap_or_default()
        }
    }

    /// Lit un fichier ; un fichier de version 1 (avant le decodage du protocole) passe du decoupage « Blocs de 16 » au decoupage DHD et ses regles, toutes apprises par
    /// l'exemple, restent des declencheurs Learned.
    pub fn parse(json: &str) -> Result<Self, serde_json::Error> {
        let mut file: ConsoleMappingFile = automation_json::from_str(json)?.unwrap_or_default();
        let legacy = file.version < 2;
        for r in &mut file.rules {
            if r.id.trim().is_empty() {
                r.id = ConsoleRule::new_id();
            }
            if legacy {
                r.trigger = ConsoleTriggerKind::Learned;
            }
        }
        if legacy && file.framing == ConsoleFraming::Blocks16 {
            file.framing = ConsoleFraming::Dhd;
        }
        file.version = file.version.max(Self::CURRENT_VERSION);
        Ok(ConsoleMapping { file, storage_path: None })
    }

    /// Sans chemin : celui d'ou la configuration vient, sinon [`default_path`](Self::default_path).
    pub fn save(&self, path: Option<&Path>) -> io::Result<()> {
        let path = path
            .or(self.storage_path.as_deref())
            .map_or_else(Self::default_path, Path::to_owned);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut tmp = path.clone().into_os_string();
        tmp.push(".tmp");
        std::fs::write(&tmp, self.to_json())?;
        std::fs::rename(&tmp, &path)
    }

    pub fn to_json(&self) -> String {
        automation_json::to_string(&self.file)
    }

    /// Meme connexion (pilote, adresse, port, decoupage) : un changement impose de reconnecter.
    pub fn same_link_as(&self, other: &ConsoleMapping) -> bool {
        self.driver == other.driver
            && eq_ignore_case(self.host.trim(), other.host.trim())
            && self.port == other.port
            && self.framing == other.framing
    }

    /// Declencheurs des regles actives et completes.
    pub fn triggers(&self) -> impl Iterator<Item = ConsoleTrigger> {
        self.rules.iter().filter(|r| r.is_enabled).filter_map(ConsoleRule::to_trigger)
    }

    /// Regles de coherence ; chaque message est affichable tel quel. Vide = valide.
    pub fn validate(&self) -> Vec<String> {
        let mut errors = Vec::new();
        if self.driver != ConsoleDriver::None {
            let host = self.host.trim();
            if host.is_empty() {
                errors.push("Console : l'adresse IP de la console est obligatoire (visible dans RM2200D.exe)".to_owned());
            } else if !is_host_name(host) {
                errors.push(format!(
                    "Console : adresse « {} » illisible (attendu une adresse IP ou un nom d'hôte)",
                    self.host
                ));
            }
        }
        if !(1..=65535).contains(&self.port) {
            errors.push("Console : port entre 1 et 65535 (2200 pour le RM2200D)".to_owned());
        }
        let mut ids = HashSet::new();
        for r in &self.rules {
            let name = if r.label.trim().is_empty() { "(sans libellé)" } else { &r.label };
            if !ids.insert(&r.id) {
                errors.push(format!("Console : règle « {name} » en double (identifiant {})", r.id));
            }
            if r.has_on_signature() && r.on_signature().is_none() {
                errors.push(format!("Console : trame d'activation illisible pour « {name} »"));
            }
            if r.has_release() && r.off_signature().is_none() {
                errors.push(format!("Console : trame de relâchement illisible pour « {name} »"));
            }
            if r.action == ConsoleActionKind::Cartwall && !(1..=96).contains(&r.cart_index) {
                errors.push(format!("Console : « {name} » : numéro de case du cartwall entre 1 et 96"));
            }
            if r.action == ConsoleActionKind::ServerTrigger && is_blank(r.server_key.as_deref()) {
                errors.push(format!("Console : « {name} » : la clé du déclencheur serveur est obligatoire"));
            }
            match r.trigger {
                ConsoleTriggerKind::FaderOnAir | ConsoleTriggerKind::FaderOn => {
                    if !ConsoleRule::is_valid_fader(r.channel) {
                        errors.push(format!(
                            "Console : « {name} » : le déclencheur « {} » demande un numéro de fader entre 1 et 16 (bouton Écouter)",
                            console_labels::trigger(r.trigger)
                        ));
                    }
                    continue;
                }
                ConsoleTriggerKind::Key => {
                    if r.key_id.is_none() && !r.has_on_signature() {
                        errors.push(format!(
                            "Console : « {name} » : le déclencheur « Touche » demande l'identifiant de la touche (bouton Écouter la touche)"
                        ));
                    }
                    if r.key_id.is_some_and(|id| !(0..=0xFFFF).contains(&id)) {
                        errors.push(format!("Console : « {name} » : identifiant de touche entre 0x0000 et 0xFFFF"));
                    }
                }
                _ => {}
            }
            if r.channel.is_some_and(|c| !(1..=64).contains(&c)) {
                errors.push(format!("Console : « {name} » : numéro de fader entre 1 et 64"));
            }
        }
        errors
    }
}

impl std::ops::Deref for ConsoleMapping {
    type Target = ConsoleMappingFile;

    fn deref(&self) -> &ConsoleMappingFile {
        &self.file
    }
}

impl std::ops::DerefMut for ConsoleMapping {
    fn deref_mut(&mut self) -> &mut ConsoleMappingFile {
        &mut self.file
    }
}

/// Dossier des reglages du poste : RADIO_SETTINGS_DIR s'il est pose (tests, essais), sinon `%LocalAppData%\RadioPlayout` (`~/.local/share/RadioPlayout` sous Linux).
fn settings_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("RADIO_SETTINGS_DIR").filter(|d| !d.is_empty()) {
        let dir = PathBuf::from(dir.to_string_lossy().trim());
        return std::path::absolute(&dir).unwrap_or(dir);
    }
    let from_env = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let local = if cfg!(windows) {
        from_env("LOCALAPPDATA")
    } else {
        from_env("XDG_DATA_HOME")
            .filter(|p| p.is_absolute())
            .or_else(|| from_env("HOME").map(|home| home.join(".local/share")))
    };
    local.unwrap_or_default().join("RadioPlayout")
}

/// `Uri.CheckHostName(host) != Unknown` : adresse IPv4 ou IPv6 (avec ou sans crochets), ou nom d'hote, accents compris.
fn is_host_name(host: &str) -> bool {
    let is_ipv6 = |text: &str| {
        let address = text.split_once('%').map_or(text, |(address, _)| address);
        address.parse::<Ipv6Addr>().is_ok()
    };
    if host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).is_some_and(is_ipv6) || is_ipv6(host) {
        return true;
    }
    // Un nom peut finir par un point ; chaque partie commence par une lettre ou un chiffre et tient en 63 caracteres.
    let is_label = |label: &str| {
        label.chars().next().is_some_and(|c| c.is_ascii_alphanumeric() || c >= '\u{A0}')
            && label
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_') || c >= '\u{A0}')
            && label.chars().count() <= 63
    };
    host.strip_suffix('.').unwrap_or(host).split('.').all(is_label)
}
