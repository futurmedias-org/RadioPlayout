//! Alertes Discord (ADR-0053) : liste des webhooks, adresse masquee, etat d'envoi vu de ce processus, bouton « Envoyer un test », catalogue des evenements.
//! Modification et suppression : [`alerte`](super::alerte).

use askama::Template;
use axum::http::StatusCode;
use radio_contracts::{DateTime, perm, text};
use radio_server_core::alerts::{
    AlertWebhookService, AlertWebhookStatus, AlertWebhookView, DiscordSendOutcome, DiscordSendResult, DiscordWebhookClient,
    DiscordWebhookUrl, alert_events, discord_alert_message,
};
use radio_server_data::AlertSeverity;

use crate::admin::frame::{Frame, Head, done, fail, note, show};
use crate::admin::page_access::{Handler, Page, PageDecision};
use crate::admin::ui;
use crate::http::{Ctx, Reply};

pub(super) static PAGE: Page = Page::new(
    "/admin/alertes",
    PageDecision::Need(&[perm::SERVEUR_ALERTES]),
    &[Handler::GET, Handler::post("test")],
);

#[derive(Template)]
#[template(path = "admin/alertes.html")]
struct View {
    p: Frame,
    /// Ce processus envoie les alertes.
    sends: bool,
    webhooks: Vec<(AlertWebhookView, Option<AlertWebhookStatus>)>,
}

pub(super) async fn handle(ctx: Ctx) -> Reply {
    if ctx.handler == "test" {
        return test(ctx).await;
    }
    let hub = &ctx.context.alerts;
    let webhooks = AlertWebhookService::new(&ctx.context.db).list().await?;
    let view = View {
        p: Frame::new(&ctx, Head::new("Alertes", "alertes")).await?,
        sends: hub.is_some(),
        webhooks: webhooks
            .into_iter()
            .map(|w| {
                let status = hub.as_ref().and_then(|h| h.status_of(w.id));
                (w, status)
            })
            .collect(),
    };
    show(StatusCode::OK, &view)
}

async fn test(ctx: Ctx) -> Reply {
    let id = ctx.input().int("Id").unwrap_or(0);
    let service = AlertWebhookService::new(&ctx.context.db);
    let Some(webhook) = service.get(id).await? else {
        return fail(&ctx, "Webhook introuvable : actualisez la page.", PAGE.template).await;
    };
    let url = service.resolve_url(id).await?;
    let result = send_test(&ctx, &webhook.name, url.as_ref()).await;
    let (name, reason, success) = (&webhook.name, &result.reason, result.success());
    note(&ctx, "alert.webhook.test", None, &format!("{name} : {reason}"), success).await;
    if success {
        let message = format!("Test envoyé sur « {name} » : regardez le salon Discord.");
        done(&ctx, message, PAGE.template).await
    } else {
        fail(&ctx, format!("Test en échec sur « {name} » : {reason}."), PAGE.template).await
    }
}

/// Un seul essai, le temps d'une requete : le resultat s'affiche tel quel, sans tache de fond ni nouvel essai.
pub(super) async fn send_test(ctx: &Ctx, name: &str, url: Option<&DiscordWebhookUrl>) -> DiscordSendResult {
    let Some(url) = url else {
        return DiscordSendResult {
            outcome: DiscordSendOutcome::Rejected,
            reason: "l'adresse enregistrée n'est pas valide".into(),
            status: None,
            retry_after: None,
            quiet_for: None,
            elapsed_ms: 0,
        };
    };
    let context = &ctx.context;
    let client = context.alert_client.clone();
    let client = client.or_else(|| context.alerts.as_ref().map(|h| h.client().clone()));
    let client = client.unwrap_or_else(DiscordWebhookClient::shared);
    client
        .send(url, discord_alert_message::test_payload(name, DateTime::utc_now()))
        .await
}

fn severity_tone(severity: &AlertSeverity) -> &'static str {
    match severity {
        AlertSeverity::Critical => "error",
        AlertSeverity::Warning => "warning",
        _ => "info",
    }
}

/// « 5 min », « 90 s ».
fn delay(seconds: &i32) -> String {
    match seconds % 60 {
        0 => format!("{} min", seconds / 60),
        _ => format!("{seconds} s"),
    }
}
