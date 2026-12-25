//! Porte de `Alerts/DiscordAlertMessage.cs`.
//!
//! Le message envoye a Discord pour une [`AlertNotice`](super::AlertNotice) (ADR-0053) : un embed en francais clair, couleur selon la gravite (vert pour
//! une fin), avec la station, son heure, l'evenement et le detail. `allowed_mentions` vide : aucun message ne peut mentionner qui que ce soit.

use chrono::TimeDelta;
use radio_contracts::{DateTime, TimeZone, json, text};
use radio_server_data::AlertSeverity;
use serde::Serialize;

use super::{AlertGrouper, AlertNotice, AlertNoticeKind, alert_events, alert_text};

/// Station telle qu'un message la nomme.
#[derive(Debug, Clone)]
pub struct AlertStationInfo {
    pub code: String,
    pub name: String,
    pub time_zone: TimeZone,
}

pub const COLOR_CRITICAL: i32 = 0xE74C3C;
pub const COLOR_WARNING: i32 = 0xF39C12;
pub const COLOR_INFO: i32 = 0x3498DB;
pub const COLOR_RECOVERED: i32 = 0x2ECC71;
const SENDER: &str = "Radio Playout";

/// Discord refuse un message de plus de 6 000 caracteres, tous embeds confondus ; un seul embed reste bien en dessous (1 500 de description).
pub const MAX_MESSAGE_SIZE: usize = 5500;
const MAX_DESCRIPTION: usize = 1500;

#[derive(Debug, Clone, Serialize)]
pub struct Field {
    pub name: &'static str,
    pub value: String,
    pub inline: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Embed {
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub color: i32,
    pub timestamp: String,
    pub fields: Vec<Field>,
}

impl Embed {
    /// Caracteres comptes par Discord dans sa limite d'un message.
    pub fn size(&self) -> usize {
        let fields: usize = self.fields.iter().map(|f| text::len(f.name) + text::len(&f.value)).sum();
        text::len(&self.title) + self.description.as_deref().map_or(0, text::len) + fields
    }
}

#[derive(Serialize)]
struct Mentions {
    parse: [&'static str; 0],
}

#[derive(Serialize)]
struct Message<'m> {
    username: &'static str,
    allowed_mentions: Mentions,
    embeds: &'m [Embed],
}

fn field(name: &'static str, value: impl Into<String>) -> Field {
    Field {
        name,
        value: value.into(),
        inline: true,
    }
}

fn stamp(utc: DateTime) -> String {
    utc.naive().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn local(utc: DateTime, zone: TimeZone, format: &str) -> String {
    utc.in_zone(zone).naive().format(format).to_string()
}

pub fn build(n: &AlertNotice, station: Option<&AlertStationInfo>) -> Embed {
    let ev = n.event;
    let recovered = n.kind == AlertNoticeKind::Recovered;
    let title = match n.kind {
        AlertNoticeKind::Recovered => ev.recovery_title.unwrap_or(ev.label).to_owned(),
        AlertNoticeKind::Update => format!("{} : toujours en cours", ev.label),
        AlertNoticeKind::Occurred if n.count > 1 => format!("{} ({} fois)", ev.label, n.count),
        _ => ev.label.to_owned(),
    };
    let zone = station.map_or(TimeZone::UTC, |s| s.time_zone);
    let who = match (&n.station_code, station) {
        (None, _) => "Tout le serveur".to_owned(),
        (Some(code), None) => alert_text::clean(Some(code), 120),
        (Some(_), Some(s)) => format!(
            "{} ({})",
            alert_text::clean(Some(&s.name), 100),
            alert_text::clean(Some(&s.code), 40)
        ),
    };
    let hour = if station.is_none() { "Heure (UTC)" } else { "Heure de la station" };
    let severity = if recovered {
        "Rétabli"
    } else {
        alert_events::severity_label(ev.severity)
    };
    let mut fields = vec![
        field("Station", who),
        field(hour, local(n.at_utc, zone, "%d/%m/%Y %H:%M:%S")),
        field("Événement", ev.label),
        field("Gravité", severity),
    ];
    if matches!(n.kind, AlertNoticeKind::Opened | AlertNoticeKind::Update) {
        fields.push(field("Depuis", local(n.since_utc, zone, "%d/%m %H:%M:%S")));
    }
    Embed {
        title: alert_text::clean(Some(&title), 240),
        description: describe(n),
        color: if recovered { COLOR_RECOVERED } else { color(ev.severity) },
        timestamp: stamp(n.at_utc),
        fields,
    }
}

fn describe(n: &AlertNotice) -> Option<String> {
    let cleaned = n.details.iter().map(|d| alert_text::clean(Some(d), 500));
    let mut lines: Vec<String> = cleaned.filter(|d| !d.is_empty()).collect();
    let lasted = alert_text::duration(n.duration.unwrap_or(TimeDelta::zero()));
    match n.kind {
        AlertNoticeKind::Recovered => {
            let again = if n.count > 1 {
                format!(" Le problème s'est produit {} fois.", n.count)
            } else {
                String::new()
            };
            let head = if n.was_announced {
                format!("{} après {lasted}.{again}", n.event.recovery_title.unwrap_or_default())
            } else {
                format!(
                    "« {} » est survenu puis s'est résolu pendant le délai de regroupement ({lasted}).{again}",
                    n.event.label
                )
            };
            lines.insert(0, head);
        }
        AlertNoticeKind::Opened if n.count >= AlertGrouper::FLAP_THRESHOLD => {
            lines.push(format!("Le problème revient sans cesse : {} fois en peu de temps.", n.count));
        }
        AlertNoticeKind::Update if n.count > 1 => {
            lines.push(format!("{} nouveaux signalements depuis le dernier message.", n.count));
        }
        AlertNoticeKind::Update => lines.push("Nouveau signalement depuis le dernier message.".to_owned()),
        AlertNoticeKind::Occurred if n.count > lines.len() && !lines.is_empty() => {
            lines.push(format!("… et {} autre(s) depuis le dernier message.", n.count - lines.len()));
        }
        _ => {}
    }
    (!lines.is_empty()).then(|| alert_text::shorten(&lines.join("\n"), MAX_DESCRIPTION))
}

pub fn color(severity: AlertSeverity) -> i32 {
    match severity {
        AlertSeverity::Critical => COLOR_CRITICAL,
        AlertSeverity::Warning => COLOR_WARNING,
        _ => COLOR_INFO,
    }
}

/// Corps de la requete pour un ou plusieurs embeds (10 au plus selon Discord ; l'[`AlertHub`](crate::alerts::AlertHub) en met moins).
pub fn payload(embeds: &[Embed]) -> String {
    let message = Message {
        username: SENDER,
        allowed_mentions: Mentions { parse: [] },
        embeds,
    };
    json::HTTP.to_string(&message).expect("message Discord")
}

/// Message du bouton « Envoyer un test » : il ne se confond pas avec une panne.
pub fn test_payload(webhook_name: &str, at_utc: DateTime) -> String {
    payload(&[Embed {
        title: "Test d'alerte".to_owned(),
        description: Some(
            "Ce salon recevra les alertes choisies pour ce webhook. Aucune panne en cours : c'est un essai demandé depuis l'administration."
                .to_owned(),
        ),
        color: COLOR_INFO,
        timestamp: stamp(at_utc),
        fields: vec![
            field("Webhook", alert_text::clean(Some(webhook_name), 120)),
            field("Heure (UTC)", local(at_utc, TimeZone::UTC, "%d/%m/%Y %H:%M:%S")),
        ],
    }])
}
