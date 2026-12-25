//! Alertes Discord et versions du poste (`Alerts` et `Updates` du C#).

#[path = "../common/mod.rs"]
mod common;

mod alert_grouper;
mod alert_hub;
mod alert_webhook_service;
mod discord_alert_message;
mod discord_webhook_url;
mod fake_discord;
mod poste_feed_mirror;
