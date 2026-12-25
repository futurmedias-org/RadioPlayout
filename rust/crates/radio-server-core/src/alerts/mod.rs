//! Alertes Discord du serveur (ADR-0053) : catalogue des evenements, regroupement, webhooks en base et envoi.
//!
//! Les sources d'alertes (surveillance d'une station, generation) appellent [`AlertHub::raise`], qui ne fait jamais attendre.

mod alert_catalog;
mod alert_grouper;
mod alert_hub;
pub mod alert_text;
mod alert_webhook_service;
pub mod discord_alert_message;
mod discord_webhook_client;
mod discord_webhook_url;

pub use alert_catalog::{AlertEventDefinition, AlertPhase, AlertRule, AlertSignal, alert_events};
pub use alert_grouper::{AlertGrouper, AlertNotice, AlertNoticeKind};
pub use alert_hub::{AlertHub, AlertHubOptions, AlertWebhookStatus};
pub use alert_webhook_service::{AlertWebhookInput, AlertWebhookService, AlertWebhookView};
pub use discord_alert_message::AlertStationInfo;
pub use discord_webhook_client::{DiscordSendOutcome, DiscordSendResult, DiscordWebhookClient};
pub use discord_webhook_url::DiscordWebhookUrl;
