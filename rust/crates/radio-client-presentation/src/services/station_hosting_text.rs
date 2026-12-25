//! Mots de l'hebergement d'une station : toujours ecrits, jamais la couleur seule ; un etat inconnu ne s'ecrit pas.

use radio_contracts::{
    station_hosting_states::{ERROR, ON_AIR, PENDING, STARTING, STOPPED, STOPPING},
    text,
};

use crate::shell::Severity;

/// Puce de la liste des stations ; vide sans etat.
pub fn pill(state: Option<&str>) -> String {
    match state.unwrap_or_default() {
        ON_AIR => "À L'ANTENNE",
        STARTING => "DÉMARRAGE",
        STOPPING => "ARRÊT EN COURS",
        STOPPED => "ARRÊTÉE",
        PENDING => "EN ATTENTE",
        ERROR => "EN ERREUR",
        other => return text::upper(other),
    }
    .to_owned()
}

/// Puce de la bande d'etat et de la barre de titre quand l'antenne ne tourne pas sur le serveur.
pub fn chip(state: Option<&str>) -> &'static str {
    match state.unwrap_or_default() {
        ON_AIR => "ANTENNE OK",
        STARTING => "ANTENNE EN DÉMARRAGE",
        STOPPING => "ANTENNE EN COURS D'ARRÊT",
        PENDING => "ANTENNE EN ATTENTE",
        ERROR => "ANTENNE EN ERREUR",
        _ => "ANTENNE ARRÊTÉE",
    }
}

/// L'etat dans une phrase.
pub fn words(state: Option<&str>) -> &'static str {
    match state.unwrap_or_default() {
        ON_AIR => "à l'antenne",
        STARTING => "en cours de démarrage",
        STOPPING => "en cours d'arrêt",
        PENDING => "en attente d'une place sur le serveur",
        ERROR => "en erreur",
        _ => "arrêtée",
    }
}

pub fn severity_of(state: Option<&str>) -> Severity {
    match state.unwrap_or_default() {
        ON_AIR => Severity::Ok,
        STARTING | STOPPING => Severity::Info,
        ERROR => Severity::Error,
        _ => Severity::Warning,
    }
}

pub fn icon_of(state: Option<&str>) -> &'static str {
    match state.unwrap_or_default() {
        ON_AIR => "Icon.radio-tower",
        STARTING | STOPPING => "Icon.loader-circle",
        PENDING => "Icon.hourglass",
        ERROR => "Icon.circle-alert",
        _ => "Icon.circle-stop",
    }
}

/// Titre de l'etat vide de l'ecran Antenne.
pub fn title(state: Option<&str>) -> &'static str {
    match state.unwrap_or_default() {
        STARTING => "L'antenne démarre sur le serveur",
        STOPPING => "L'antenne s'arrête sur le serveur",
        PENDING => "Antenne en attente sur le serveur",
        ERROR => "Antenne en erreur sur le serveur",
        _ => "Antenne arrêtée sur le serveur",
    }
}

/// Pourquoi, a la fin d'une phrase : « : station désactivée ».
pub(crate) fn because(reason: Option<&str>) -> String {
    match reason.map(str::trim).filter(|r| !r.is_empty()) {
        Some(reason) => format!(" : {}", reason.trim_end_matches('.')),
        None => String::new(),
    }
}

/// Ce qui se passe et quoi faire, pour l'etat vide de l'ecran Antenne.
pub fn explain(station: &str, state: Option<&str>, reason: Option<&str>) -> String {
    let why = because(reason);
    match state.unwrap_or_default() {
        STARTING => format!("L'antenne de {station} démarre sur le serveur{why}. Ce poste s'y branche tout seul dès qu'elle tourne."),
        STOPPING => format!("L'antenne de {station} s'arrête sur le serveur{why}. Elle redémarre depuis l'administration (Stations)."),
        PENDING => {
            format!("L'antenne de {station} attend une place sur le serveur{why}. Ce poste s'y branche tout seul dès qu'elle tourne.")
        }
        ERROR => {
            format!(
                "L'antenne de {station} n'a pas pu démarrer sur le serveur{why}. Un nouvel essai se demande depuis l'administration (Stations)."
            )
        }
        _ => format!("L'antenne de {station} ne tourne pas sur le serveur{why}. Elle démarre depuis l'administration (Stations)."),
    }
}

/// Ce qui reste disponible sans antenne.
pub const STILL_AVAILABLE: &str = "La Médiathèque, la Programmation et la préparation des voix restent disponibles ; ce poste se branche sur l'antenne dès qu'elle tourne.";
