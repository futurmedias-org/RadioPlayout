//! Un webhook d'alerte (ADR-0053) : creation, modification, test, suppression. L'adresse est en ecriture seule, comme un mot de passe : jamais renvoyee dans la
//! page, champ vide = inchangee ; le texte saisi n'est jamais reaffiche ni recopie dans un message, un journal ou l'audit.

use std::borrow::Borrow;

use askama::Template;
use axum::http::StatusCode;
use radio_contracts::{perm, text};
use radio_server_core::administration::{StationAdminService, StationInfo};
use radio_server_core::alerts::{
    AlertWebhookInput, AlertWebhookService, AlertWebhookView, DiscordSendResult, DiscordWebhookUrl, alert_events,
};
use radio_server_data::AlertSeverity;

use super::alertes::send_test;
use super::core_refusal;
use crate::admin::frame::{Frame, Head, audit, done, fail, note, refused, show};
use crate::admin::page_access::{Handler, Page, PageDecision};
use crate::admin::ui;
use crate::http::{Ctx, Reply, empty};

pub(super) static PAGE: Page = Page::new(
    "/admin/alertes/webhook",
    PageDecision::Need(&[perm::SERVEUR_ALERTES]),
    &[Handler::GET, Handler::post("save"), Handler::post("test"), Handler::post("delete")],
);

const LIST: &str = "/admin/alertes";

#[derive(Template)]
#[template(path = "admin/alerte.html")]
struct View {
    p: Frame,
    id: String,
    i: Typed,
    existing: Option<AlertWebhookView>,
    stations: Vec<StationInfo>,
    test_result: Option<DiscordSendResult>,
}

impl View {
    /// Aucune adresse valable n'est enregistree.
    fn needs_url(&self) -> bool {
        !self.existing.as_ref().is_some_and(|w| w.url_valid)
    }
}

/// Les champs, sans l'adresse : elle n'a aucun chemin vers la page.
struct Typed {
    name: String,
    is_enabled: bool,
    some: bool,
    stations: Vec<String>,
    events: Vec<String>,
    min_severity: AlertSeverity,
    group_seconds: i32,
}

impl Typed {
    fn new() -> Self {
        Self {
            name: String::new(),
            is_enabled: true,
            some: false,
            stations: Vec::new(),
            events: alert_events::all().iter().map(|e| e.key.to_owned()).collect(),
            min_severity: AlertSeverity::Info,
            group_seconds: AlertWebhookService::DEFAULT_GROUP_SECONDS,
        }
    }

    fn saved(w: &AlertWebhookView) -> Self {
        Self {
            name: w.name.clone(),
            is_enabled: w.is_enabled,
            some: !w.stations.is_empty(),
            stations: w.stations.clone(),
            events: w.events.clone(),
            min_severity: w.min_severity,
            group_seconds: w.group_seconds,
        }
    }

    fn read(ctx: &Ctx) -> Self {
        let input = ctx.input_of("Input.");
        Self {
            name: input.string("Name").unwrap_or_default(),
            is_enabled: input.flag("IsEnabled"),
            some: input.text("Scope") == Some("some"),
            stations: input.texts("Stations"),
            events: input.texts("Events"),
            min_severity: input
                .read("MinSeverity", |v| AlertSeverity::parse(v).filter(|s| s.name().is_some()))
                .unwrap_or(AlertSeverity::Info),
            group_seconds: input.int("GroupSeconds").unwrap_or(AlertWebhookService::DEFAULT_GROUP_SECONDS),
        }
    }

    fn has_event(&self, key: &str) -> bool {
        self.events.iter().any(|e| e == key)
    }

    fn has_station(&self, code: &str) -> bool {
        self.stations.iter().any(|s| text::eq_ignore_case(s, code))
    }
}

/// Ce que la page montre en plus de la saisie.
#[derive(Default)]
struct Outcome {
    error: Option<String>,
    test_result: Option<DiscordSendResult>,
}

impl Outcome {
    fn error(message: impl Into<String>) -> Self {
        Self {
            error: Some(message.into()),
            test_result: None,
        }
    }
}

pub(super) async fn handle(ctx: Ctx) -> Reply {
    let id = ctx.input().int("Id").unwrap_or(0);
    let service = AlertWebhookService::new(&ctx.context.db);
    let existing = match id {
        1.. => match service.get(id).await? {
            None => return Ok(empty(StatusCode::NOT_FOUND)),
            existing => existing,
        },
        _ => None,
    };
    match ctx.handler {
        "save" => save(ctx, &service, id, existing).await,
        "test" => test(ctx, &service, id, existing).await,
        "delete" => delete(ctx, &service, existing).await,
        _ => {
            let typed = existing.as_ref().map_or_else(Typed::new, Typed::saved);
            render(&ctx, id, typed, existing, Outcome::default()).await
        }
    }
}

async fn render(ctx: &Ctx, id: i32, typed: Typed, existing: Option<AlertWebhookView>, outcome: Outcome) -> Reply {
    let title = match &existing {
        None => "Nouveau webhook".to_owned(),
        Some(w) => format!("Webhook « {} »", w.name),
    };
    let head = Head::new(title, "alertes").back(LIST, "Alertes").error(outcome.error);
    let view = View {
        p: Frame::new(ctx, head).await?,
        id: id.to_string(),
        i: typed,
        existing,
        stations: StationAdminService::new(&ctx.context.db).list().await?,
        test_result: outcome.test_result,
    };
    show(StatusCode::OK, &view)
}

/// L'adresse collee dans le champ du nom ne se reaffiche pas et ne va ni a l'audit ni au journal.
fn address_in_name(typed: &mut Typed) -> Option<Outcome> {
    AlertWebhookService::looks_like_address(Some(&typed.name)).then(|| {
        typed.name.clear();
        Outcome::error(AlertWebhookService::ADDRESS_IN_NAME_MESSAGE)
    })
}

/// Les stations choisies, connues du serveur ; aucune : toutes.
async fn scope(ctx: &Ctx, typed: &Typed) -> crate::error::Result<Result<Vec<String>, &'static str>> {
    if !typed.some {
        return Ok(Ok(Vec::new()));
    }
    let known = StationAdminService::new(&ctx.context.db).list().await?;
    let mut codes: Vec<String> = Vec::new();
    for asked in &typed.stations {
        if let Some(s) = known.iter().find(|s| text::eq_ignore_case(&s.code, asked))
            && !codes.contains(&s.code)
        {
            codes.push(s.code.clone());
        }
    }
    Ok(match codes.is_empty() {
        true => Err("Choisissez au moins une station, ou « Toutes les stations »."),
        false => Ok(codes),
    })
}

async fn save(ctx: Ctx, service: &AlertWebhookService, id: i32, existing: Option<AlertWebhookView>) -> Reply {
    let mut typed = Typed::read(&ctx);
    if let Some(refusal) = address_in_name(&mut typed) {
        return render(&ctx, id, typed, existing, refusal).await;
    }
    let stations = match scope(&ctx, &typed).await? {
        Ok(stations) => stations,
        Err(refusal) => return render(&ctx, id, typed, existing, Outcome::error(refusal)).await,
    };
    let input = AlertWebhookInput {
        name: typed.name.clone(),
        url: ctx.input_of("Input.").string("Url"),
        is_enabled: typed.is_enabled,
        stations,
        events: typed.events.clone(),
        min_severity: typed.min_severity,
        group_seconds: typed.group_seconds,
    };
    match service.save(id, &input).await {
        Ok((saved, url_changed)) => {
            let details = AlertWebhookService::audit_text(&saved, url_changed, existing.is_none());
            audit(&ctx, "alert.webhook.save", None, &details).await;
            let applied = match &ctx.context.alerts {
                Some(hub) => {
                    hub.refresh();
                    ""
                }
                None => " Le serveur qui tient l'antenne le prend en compte sous 30 s.",
            };
            let message = format!("Webhook « {} » enregistré.{applied}", saved.name);
            done(&ctx, message, &fiche(saved.id)).await
        }
        Err(failure) => {
            let refusal = core_refusal(failure)?;
            refused(&ctx, "alert.webhook.save", None, &format!("{} : {refusal}", typed.name)).await;
            render(&ctx, id, typed, existing, Outcome::error(refusal)).await
        }
    }
}

fn fiche(id: i32) -> String {
    format!("{}?id={id}", PAGE.template)
}

async fn test(ctx: Ctx, service: &AlertWebhookService, id: i32, existing: Option<AlertWebhookView>) -> Reply {
    let mut typed = Typed::read(&ctx);
    if let Some(refusal) = address_in_name(&mut typed) {
        return render(&ctx, id, typed, existing, refusal).await;
    }
    let name = match typed.name.trim() {
        "" => existing.as_ref().map_or("essai", |w| &w.name).to_owned(),
        name => name.to_owned(),
    };
    let url = match ctx.input_of("Input.").text("Url") {
        None => match existing {
            Some(_) => service.resolve_url(id).await?,
            None => None,
        }
        .ok_or(if id > 0 {
            "L'adresse enregistrée n'est pas valide : saisissez-la à nouveau."
        } else {
            "Saisissez l'adresse du webhook pour l'essayer."
        }),
        Some(typed) => match DiscordWebhookUrl::parse(Some(typed)) {
            Some(url) => Ok(url),
            None => {
                // Rien n'est appele : c'est ici que s'arrete une adresse interne.
                refused(&ctx, "alert.webhook.test", None, &format!("{name} : adresse refusée")).await;
                Err(AlertWebhookService::INVALID_URL_MESSAGE)
            }
        },
    };
    let outcome = match url {
        Err(refusal) => Outcome::error(refusal),
        Ok(url) => {
            let result = send_test(&ctx, &name, Some(&url)).await;
            let details = format!("{name} : {}", result.reason);
            note(&ctx, "alert.webhook.test", None, &details, result.success()).await;
            Outcome {
                error: None,
                test_result: Some(result),
            }
        }
    };
    render(&ctx, id, typed, existing, outcome).await
}

async fn delete(ctx: Ctx, service: &AlertWebhookService, existing: Option<AlertWebhookView>) -> Reply {
    let Some(existing) = existing else {
        return Ok(empty(StatusCode::NOT_FOUND));
    };
    if !ctx.input().flag("ConfirmDelete") {
        let refusal = "Cochez la case de confirmation pour supprimer le webhook.";
        return fail(&ctx, refusal, &fiche(existing.id)).await;
    }
    let Some(removed) = service.delete(existing.id).await? else {
        refused(&ctx, "alert.webhook.delete", None, &format!("#{} inconnu", existing.id)).await;
        return fail(&ctx, "Webhook introuvable : actualisez la page.", LIST).await;
    };
    audit(&ctx, "alert.webhook.delete", None, &removed.name).await;
    if let Some(hub) = &ctx.context.alerts {
        hub.refresh();
    }
    done(&ctx, format!("Webhook « {} » supprimé.", removed.name), LIST).await
}

fn severity_label(severity: impl Borrow<AlertSeverity>) -> &'static str {
    alert_events::severity_label(*severity.borrow())
}
