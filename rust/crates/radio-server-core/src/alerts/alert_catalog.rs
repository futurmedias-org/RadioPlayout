//! Porte de `Alerts/AlertCatalog.cs`.

use std::collections::HashSet;

use chrono::TimeDelta;
use radio_contracts::{DateTime, text};
use radio_server_data::{AlertSeverity, AlertWebhookRow};

use super::AlertWebhookService;

/// Un evenement d'alerte (ADR-0053).
#[derive(Debug, PartialEq, Eq)]
pub struct AlertEventDefinition {
    /// Cle stable : en base, dans les webhooks.
    pub key: &'static str,
    pub label: &'static str,
    pub severity: AlertSeverity,
    /// Explication de l'administration.
    pub help: &'static str,
    /// Present : probleme qui a une fin annoncee.
    pub recovery_title: Option<&'static str>,
    /// Duree sous laquelle un probleme isole n'est pas annonce (une reconnexion de quelques secondes ne vaut pas un message).
    pub confirm_seconds: i64,
    /// Evenement ajoute apres la publication du catalogue ; un webhook deja enregistre n'a pas pu le refuser, il le recoit tant qu'il ne l'a pas
    /// decoche (voir [`alert_events::chosen_by`]).
    pub on_by_default: bool,
}

impl AlertEventDefinition {
    pub fn has_end(&self) -> bool {
        self.recovery_title.is_some()
    }

    pub fn confirm(&self) -> TimeDelta {
        TimeDelta::seconds(self.confirm_seconds)
    }

    const fn event(key: &'static str, label: &'static str, severity: AlertSeverity, help: &'static str) -> Self {
        AlertEventDefinition {
            key,
            label,
            severity,
            help,
            recovery_title: None,
            confirm_seconds: 0,
            on_by_default: false,
        }
    }

    const fn ends(self, recovery_title: &'static str, confirm_seconds: i64) -> Self {
        AlertEventDefinition {
            recovery_title: Some(recovery_title),
            confirm_seconds,
            ..self
        }
    }

    const fn on_by_default(self) -> Self {
        AlertEventDefinition {
            on_by_default: true,
            ..self
        }
    }
}

/// Catalogue des evenements : un evenement nouveau tient en une ligne ici et un [`AlertSignal`] la ou il se produit. La page d'administration, le filtre
/// des webhooks, le regroupement et le message Discord en decoulent. Une cle ne change plus une fois publiee : elle est gardee en base.
pub mod alert_events {
    use indexmap::IndexSet;
    use radio_server_data::AlertSeverity::{self, Critical, Info, Warning};

    use super::{AlertEventDefinition, AlertRule};

    pub static SILENCE: AlertEventDefinition = AlertEventDefinition::event(
        "silence",
        "Silence à l'antenne",
        Critical,
        "Plus aucun son alors que le serveur tient l'antenne.",
    )
    .ends("Retour du son", 5);
    pub static STATION_DOWN: AlertEventDefinition = AlertEventDefinition::event(
        "station-panne",
        "Station en panne",
        Critical,
        "La station ne démarre pas, attend une place libre, ou son moteur audio est figé.",
    )
    .ends("Station de nouveau à l'antenne", 10);
    pub static STATION_STOPPED: AlertEventDefinition = AlertEventDefinition::event(
        "station-arret",
        "Station arrêtée",
        Warning,
        "La station a quitté l'antenne de ce serveur : désactivée, supprimée ou retirée de sa liste.",
    )
    .ends("Station redémarrée", 10);
    pub static OUTPUT_DOWN: AlertEventDefinition = AlertEventDefinition::event(
        "sortie",
        "Sortie déconnectée",
        Critical,
        "Un flux ne joint plus son serveur de diffusion, ou n'envoie plus rien.",
    )
    .ends("Sortie reconnectée", 20);
    pub static PROCESSING: AlertEventDefinition = AlertEventDefinition::event(
        "traitement",
        "Stereo Tool hors traitement",
        Warning,
        "Les sorties traitées passent le son brut : panne de Stereo Tool ou bypass demandé.",
    )
    .ends("Stereo Tool de nouveau actif", 20);
    pub static AIRCHECKS: AlertEventDefinition = AlertEventDefinition::event(
        "piges",
        "Piges interrompues",
        Warning,
        "L'enregistrement de l'antenne est arrêté ou bloqué.",
    )
    .ends("Piges rétablies", 30);
    pub static AIRCHECK_ARCHIVE: AlertEventDefinition = AlertEventDefinition::event(
        "piges-envoi",
        "Piges en retard d'envoi sur S3",
        Warning,
        "Les piges ne partent plus vers le stockage S3 depuis plus de deux heures, l'espace disque baisse avec des fichiers en attente, ou des heures envoyées ne sont plus dans le bucket. L'antenne et l'enregistrement continuent.",
    )
    .ends("Envoi des piges rétabli", 30)
    .on_by_default();
    pub static DATABASE: AlertEventDefinition = AlertEventDefinition::event(
        "base",
        "Base de données injoignable",
        Warning,
        "L'antenne continue, ses écritures attendent le retour de la base.",
    )
    .ends("Base de données rétablie", 30);
    pub static SECOURS_INACTIVE: AlertEventDefinition = AlertEventDefinition::event(
        "secours",
        "Flux de secours sans source",
        Warning,
        "Une station couverte par le flux de secours n'a plus de sortie locale active : si le serveur s'arrête, rien ne prend le relais.",
    )
    .ends("Flux de secours de nouveau prêt", 30)
    .on_by_default();
    pub static UNREADABLE_FILE: AlertEventDefinition = AlertEventDefinition::event(
        "fichier",
        "Fichier illisible",
        Warning,
        "Un élément de la playlist n'a pas pu être lu ou reste introuvable.",
    );
    pub static GENERATION_FAILED: AlertEventDefinition = AlertEventDefinition::event(
        "generation",
        "Génération en échec",
        Warning,
        "La génération automatique de la programmation n'a pas abouti.",
    )
    .ends("Génération de nouveau réussie", 0);
    pub static LOW_HORIZON: AlertEventDefinition = AlertEventDefinition::event(
        "horizon",
        "Peu d'heures planifiées d'avance",
        Warning,
        "La programmation s'arrête sous le seuil d'alerte de la station.",
    )
    .ends("Programmation de nouveau planifiée", 0);
    pub static SERVER_STARTED: AlertEventDefinition = AlertEventDefinition::event(
        "demarrage",
        "Serveur démarré",
        Info,
        "Le serveur d'antenne vient de démarrer ou de redémarrer.",
    );

    static CATALOG: [&AlertEventDefinition; 13] = [
        &SILENCE,
        &STATION_DOWN,
        &STATION_STOPPED,
        &OUTPUT_DOWN,
        &PROCESSING,
        &AIRCHECKS,
        &AIRCHECK_ARCHIVE,
        &DATABASE,
        &SECOURS_INACTIVE,
        &UNREADABLE_FILE,
        &GENERATION_FAILED,
        &LOW_HORIZON,
        &SERVER_STARTED,
    ];

    /// Tous les evenements, dans l'ordre de l'administration.
    pub fn all() -> &'static [&'static AlertEventDefinition] {
        &CATALOG
    }

    pub fn find(key: Option<&str>) -> Option<&'static AlertEventDefinition> {
        CATALOG.iter().copied().find(|e| Some(e.key) == key)
    }

    /// Marque d'un evenement refuse, gardee avec les evenements du webhook : « !secours ».
    const REFUSED: char = '!';

    /// Evenements que recoit un webhook : ceux qu'il a coches, et ceux apparus depuis qu'il a ete enregistre, qu'il n'a pas pu refuser. Sans cela, un
    /// evenement ajoute au catalogue n'arriverait dans aucun salon existant, et personne ne le saurait. Decoche et enregistre, il est refuse pour de bon.
    pub fn chosen_by(stored_events: &str) -> Vec<String> {
        let stored: Vec<&str> = AlertRule::split_list(stored_events).collect();
        let chosen = stored.iter().copied().filter(|k| !k.starts_with(REFUSED));
        let refused = |key: &str| stored.iter().any(|k| k.strip_prefix(REFUSED) == Some(key));
        let since = CATALOG.iter().filter(|e| e.on_by_default && !refused(e.key)).map(|e| e.key);
        let keys: IndexSet<&str> = chosen.chain(since).collect();
        keys.into_iter().map(str::to_owned).collect()
    }

    /// Forme gardee en base : les evenements coches, plus le refus de ceux qu'on recevrait sinon.
    pub fn to_stored(chosen: &[impl AsRef<str>]) -> String {
        let is_chosen = |key: &str| chosen.iter().any(|k| k.as_ref() == key);
        let kept = CATALOG.iter().filter(|e| is_chosen(e.key)).map(|e| e.key.to_owned());
        let refused = CATALOG
            .iter()
            .filter(|e| e.on_by_default && !is_chosen(e.key))
            .map(|e| format!("{REFUSED}{}", e.key));
        kept.chain(refused).collect::<Vec<_>>().join(",")
    }

    pub fn severity_label(severity: AlertSeverity) -> &'static str {
        match severity {
            Critical => "Critique",
            Warning => "Attention",
            _ => "Information",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlertPhase {
    /// Un probleme commence (ou revient) pour un sujet.
    Problem,
    /// Le probleme de ce sujet est termine.
    Resolved,
    /// Le suivi de ce sujet s'arrete sans rien annoncer (la station s'arrete : son silence n'a plus de sens).
    Cancelled,
    /// Fait ponctuel, sans fin a annoncer.
    Occurred,
}

/// Ce qu'une source signale a l'[`AlertHub`](super::AlertHub).
#[derive(Debug, Clone)]
pub struct AlertSignal {
    pub event: &'static AlertEventDefinition,
    pub phase: AlertPhase,
    /// Aucune = tout le serveur.
    pub station_code: Option<String>,
    /// Distingue plusieurs problemes d'un meme evenement (le nom d'une sortie).
    pub subject: String,
    /// Texte libre, nettoye avant de quitter le serveur.
    pub detail: Option<String>,
    pub at_utc: DateTime,
    pub since_utc: Option<DateTime>,
}

impl AlertSignal {
    fn new(event: &'static AlertEventDefinition, phase: AlertPhase, station: Option<&str>, detail: Option<&str>) -> Self {
        AlertSignal {
            event,
            phase,
            station_code: station.map(str::to_owned),
            subject: String::new(),
            detail: detail.map(str::to_owned),
            at_utc: DateTime::utc_now(),
            since_utc: None,
        }
    }

    pub fn problem(event: &'static AlertEventDefinition, station: Option<&str>, detail: Option<&str>) -> Self {
        Self::new(event, AlertPhase::Problem, station, detail)
    }

    pub fn resolved(event: &'static AlertEventDefinition, station: Option<&str>, detail: Option<&str>) -> Self {
        Self::new(event, AlertPhase::Resolved, station, detail)
    }

    pub fn cancelled(event: &'static AlertEventDefinition, station: Option<&str>) -> Self {
        Self::new(event, AlertPhase::Cancelled, station, None)
    }

    pub fn occurred(event: &'static AlertEventDefinition, station: Option<&str>, detail: Option<&str>) -> Self {
        Self::new(event, AlertPhase::Occurred, station, detail)
    }

    pub fn about(self, subject: &str) -> Self {
        AlertSignal {
            subject: subject.to_owned(),
            ..self
        }
    }

    pub fn at(self, at_utc: DateTime) -> Self {
        AlertSignal { at_utc, ..self }
    }

    pub fn since(self, since_utc: Option<DateTime>) -> Self {
        AlertSignal { since_utc, ..self }
    }
}

/// Ce qu'un webhook veut recevoir : ses stations (aucune = toutes), ses evenements, sa gravite minimale, son delai de regroupement.
#[derive(Debug, Clone)]
pub struct AlertRule {
    /// Codes en majuscules : la casse ne compte pas.
    stations: HashSet<String>,
    events: HashSet<String>,
    min_severity: AlertSeverity,
    pub group_delay: TimeDelta,
}

impl AlertRule {
    /// Un evenement de tout le serveur (sans station) passe le filtre de stations : son message ne nomme aucune station.
    pub fn matches(&self, event: &AlertEventDefinition, station_code: Option<&str>) -> bool {
        self.events.contains(event.key)
            && event.severity.value() >= self.min_severity.value()
            && station_code.is_none_or(|code| self.stations.is_empty() || self.stations.contains(&text::upper(code)))
    }

    pub fn from_row(row: &AlertWebhookRow) -> Self {
        let seconds = row
            .group_seconds
            .clamp(AlertWebhookService::MIN_GROUP_SECONDS, AlertWebhookService::MAX_GROUP_SECONDS);
        AlertRule {
            stations: Self::split_list(&row.stations).map(text::upper).collect(),
            events: alert_events::chosen_by(&row.events).into_iter().collect(),
            min_severity: row.min_severity,
            group_delay: TimeDelta::seconds(seconds.into()),
        }
    }

    /// Valeurs separees par des virgules, sans les vides.
    pub fn split_list(list: &str) -> impl Iterator<Item = &str> {
        list.split(',').map(str::trim).filter(|part| !part.is_empty())
    }
}
