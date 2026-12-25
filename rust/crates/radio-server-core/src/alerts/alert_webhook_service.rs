//! Porte de `Alerts/AlertWebhookService.cs`.

use indexmap::IndexSet;
use radio_contracts::{DateTime, text};
use radio_server_data::{AlertSeverity, AlertWebhookRow, DbError, RadioDb, Tracked, params};

use super::{AlertRule, DiscordWebhookUrl, alert_events};
use crate::error::{CoreError, Result};

/// Un webhook tel que l'administration le voit : jamais l'adresse en clair, seulement sa forme masquee.
#[derive(Debug, Clone)]
pub struct AlertWebhookView {
    pub id: i32,
    pub name: String,
    pub masked_url: String,
    pub url_valid: bool,
    pub is_enabled: bool,
    pub stations: Vec<String>,
    pub events: Vec<String>,
    pub min_severity: AlertSeverity,
    pub group_seconds: i32,
    pub updated_at_utc: DateTime,
}

/// Saisie de l'administration.
#[derive(Clone)]
pub struct AlertWebhookInput {
    pub name: String,
    /// Absente ou vide : garder l'adresse enregistree.
    pub url: Option<String>,
    pub is_enabled: bool,
    /// Vide : toutes.
    pub stations: Vec<String>,
    pub events: Vec<String>,
    pub min_severity: AlertSeverity,
    pub group_seconds: i32,
}

/// Webhooks d'alerte en base (ADR-0053) : lecture sans le secret, enregistrement valide. Une saisie refusee est un [`CoreError::Argument`], dont le
/// message ne recopie jamais l'adresse saisie.
#[derive(Clone)]
pub struct AlertWebhookService {
    db: RadioDb,
}

impl AlertWebhookService {
    pub const MIN_GROUP_SECONDS: i32 = 30;
    pub const MAX_GROUP_SECONDS: i32 = 3600;
    pub const DEFAULT_GROUP_SECONDS: i32 = 300;
    pub const INVALID_URL_MESSAGE: &str = "Adresse refusée : il faut l'adresse complète d'un webhook Discord (https://discord.com/api/webhooks/…), copiée depuis les réglages du salon.";
    pub const ADDRESS_IN_NAME_MESSAGE: &str = "Le nom ne doit pas contenir d'adresse : collez-la dans le champ Adresse.";

    pub fn new(db: &RadioDb) -> Self {
        AlertWebhookService { db: db.clone() }
    }

    /// Le nom passe au journal et a l'audit : l'adresse collee au mauvais endroit n'y entre pas.
    pub fn looks_like_address(name: Option<&str>) -> bool {
        name.is_some_and(|n| n.contains("://") || n.to_ascii_lowercase().contains("/webhooks/"))
    }

    pub async fn list(&self) -> std::result::Result<Vec<AlertWebhookView>, DbError> {
        let rows = self.db.context().query::<AlertWebhookRow>().order_by("`Name`").to_list().await?;
        Ok(rows.iter().map(to_view).collect())
    }

    pub async fn get(&self, id: i32) -> std::result::Result<Option<AlertWebhookView>, DbError> {
        Ok(self.row(id).await?.as_ref().map(to_view))
    }

    /// Adresse enregistree d'un webhook, validee a nouveau ; `None` si inconnu ou non valide. A ne donner qu'au client HTTP.
    pub async fn resolve_url(&self, id: i32) -> std::result::Result<Option<DiscordWebhookUrl>, DbError> {
        Ok(self.row(id).await?.and_then(|row| DiscordWebhookUrl::parse(Some(&row.url))))
    }

    async fn row(&self, id: i32) -> std::result::Result<Option<AlertWebhookRow>, DbError> {
        self.db
            .context()
            .query::<AlertWebhookRow>()
            .filter("`Id` = ?", params![id])
            .first()
            .await
    }

    /// Cree (id 0) ou modifie un webhook. Rend la vue et le fait que l'adresse a change.
    pub async fn save(&self, id: i32, input: &AlertWebhookInput) -> Result<(AlertWebhookView, bool)> {
        let name = input.name.trim();
        if name.is_empty() {
            return Err(CoreError::argument("Donnez un nom au webhook (le salon, par exemple)."));
        }
        if text::len(name) > 128 {
            return Err(CoreError::argument("Nom de 128 caractères au plus."));
        }
        if Self::looks_like_address(Some(name)) {
            return Err(CoreError::argument(Self::ADDRESS_IN_NAME_MESSAGE));
        }
        let url = match input.url.as_deref().filter(|u| !u.trim().is_empty()) {
            Some(typed) => Some(DiscordWebhookUrl::parse(Some(typed)).ok_or_else(|| CoreError::argument(Self::INVALID_URL_MESSAGE))?),
            None => None,
        };
        if !(Self::MIN_GROUP_SECONDS..=Self::MAX_GROUP_SECONDS).contains(&input.group_seconds) {
            return Err(CoreError::argument(format!(
                "Délai de regroupement de {} à {} secondes.",
                Self::MIN_GROUP_SECONDS,
                Self::MAX_GROUP_SECONDS
            )));
        }
        if input.min_severity.name().is_none() {
            return Err(CoreError::argument("Gravité inconnue."));
        }
        if !alert_events::all().iter().any(|e| input.events.iter().any(|key| key == e.key)) {
            return Err(CoreError::argument("Choisissez au moins un événement."));
        }
        let mut seen = IndexSet::new();
        let codes = input.stations.iter().map(|c| c.trim()).filter(|c| !c.is_empty());
        let stations = codes.filter(|c| seen.insert(text::upper(c))).collect::<Vec<_>>().join(",");
        if text::len(&stations) > 2048 {
            return Err(CoreError::argument("Trop de stations : choisissez « Toutes les stations »."));
        }

        let mut db = self.db.context();
        let taken = db.query::<AlertWebhookRow>().filter("`Id` <> ? AND `Name` = ?", params![id, name]);
        if taken.any().await? {
            return Err(CoreError::argument(format!("Un webhook s'appelle déjà « {name} ».")));
        }
        let mut row = if id > 0 {
            let row = db
                .query::<AlertWebhookRow>()
                .filter("`Id` = ?", params![id])
                .tracked_first()
                .await?;
            row.ok_or_else(|| CoreError::argument("Webhook introuvable : actualisez la page."))?
        } else if url.is_none() {
            return Err(CoreError::argument(Self::INVALID_URL_MESSAGE));
        } else {
            Tracked::new(AlertWebhookRow::default())
        };
        let mut url_changed = false;
        if let Some(url) = url {
            let secret = url.secret();
            url_changed = secret != row.url;
            row.url = secret;
        }
        row.name = name.to_owned();
        row.is_enabled = input.is_enabled;
        row.stations = stations;
        row.events = alert_events::to_stored(&input.events);
        row.min_severity = input.min_severity;
        row.group_seconds = input.group_seconds;
        row.updated_at_utc = DateTime::utc_now();
        if id > 0 {
            db.update(&mut row).await?;
        } else {
            db.add(&mut *row).await?;
        }
        Ok((to_view(&row), url_changed))
    }

    pub async fn delete(&self, id: i32) -> std::result::Result<Option<AlertWebhookView>, DbError> {
        let mut db = self.db.context();
        let row = db.query::<AlertWebhookRow>().filter("`Id` = ?", params![id]).first().await?;
        let Some(row) = row else { return Ok(None) };
        db.remove(&row).await?;
        Ok(Some(to_view(&row)))
    }

    /// Texte d'audit : ce qui est regle et le fait que l'adresse change, jamais l'adresse.
    pub fn audit_text(w: &AlertWebhookView, url_changed: bool, created: bool) -> String {
        format!(
            "{} : {}, stations {}, événements {}, gravité minimale {}, regroupement {} s{}{}",
            w.name,
            if w.is_enabled { "actif" } else { "désactivé" },
            if w.stations.is_empty() {
                "toutes".to_owned()
            } else {
                w.stations.join(",")
            },
            w.events.join(","),
            alert_events::severity_label(w.min_severity),
            w.group_seconds,
            if url_changed { " · adresse modifiée" } else { "" },
            if created { " (création)" } else { "" }
        )
    }
}

fn to_view(r: &AlertWebhookRow) -> AlertWebhookView {
    AlertWebhookView {
        id: r.id,
        name: r.name.clone(),
        masked_url: DiscordWebhookUrl::mask(Some(&r.url)),
        url_valid: DiscordWebhookUrl::parse(Some(&r.url)).is_some(),
        is_enabled: r.is_enabled,
        stations: AlertRule::split_list(&r.stations).map(str::to_owned).collect(),
        events: alert_events::chosen_by(&r.events),
        min_severity: r.min_severity,
        group_seconds: r.group_seconds,
        updated_at_utc: r.updated_at_utc,
    }
}
