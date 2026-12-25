//! Versions du poste servies par ce serveur (ADR-0055) : la version de chaque systeme, le lien de son installateur pour une premiere installation, ce que propose
//! la source et ce qui retient une version plus recente. Les postes installes se mettent a jour seuls depuis ce flux.

use askama::Template;
use axum::http::StatusCode;
use radio_contracts::perm;
use radio_server_core::updates::{PosteFeedMirror, PosteFeedStatus};

use crate::admin::frame::{Frame, Head, audit, done, fail, show};
use crate::admin::page_access::{Handler, Page, PageDecision};
use crate::admin::ui;
use crate::http::url::escape;
use crate::http::{Ctx, Reply};

pub(super) static PAGE: Page = Page::new(
    "/admin/postes",
    PageDecision::Need(&[perm::SERVEUR_POSTES]),
    &[Handler::GET, Handler::post("check")],
);

#[derive(Template)]
#[template(path = "admin/postes.html")]
struct View {
    p: Frame,
    has_feed: bool,
    /// Les versions se reprennent d'une source ; sinon, elles se deposent a la main.
    has_source: bool,
    channels: Vec<PosteFeedStatus>,
}

pub(super) async fn handle(ctx: Ctx) -> Reply {
    if ctx.handler == "check" {
        return check(ctx).await;
    }
    let view = View {
        p: Frame::new(&ctx, Head::new("Postes", "postes")).await?,
        has_feed: ctx.context.updates_root.is_some(),
        has_source: ctx.context.poste_feed.is_some(),
        channels: channels(&ctx),
    };
    show(StatusCode::OK, &view)
}

async fn check(ctx: Ctx) -> Reply {
    let Some(feed) = &ctx.context.poste_feed else {
        let refusal = "Aucune source de versions sur ce serveur : RADIO_UPDATES_SOURCE n'est pas réglée.";
        return fail(&ctx, refusal, PAGE.template).await;
    };
    feed.run_now();
    audit(&ctx, "poste.updates.check", None, "reprise des versions du poste demandée").await;
    let message = "Vérification lancée : une nouvelle version se télécharge en arrière-plan, actualisez la page dans une minute.";
    done(&ctx, message, PAGE.template).await
}

/// Ce que sert ce serveur, par systeme.
pub(super) fn channels(ctx: &Ctx) -> Vec<PosteFeedStatus> {
    match (&ctx.context.poste_feed, &ctx.context.updates_root) {
        (Some(feed), _) => feed.status(),
        (None, Some(root)) => PosteFeedMirror::read_served(root, &PosteFeedMirror::CHANNELS),
        (None, None) => Vec::new(),
    }
}

pub(super) fn system_label(channel: &str) -> &str {
    match channel {
        "win" => "Windows",
        "osx" => "macOS",
        channel => channel,
    }
}

fn system_detail(channel: &str) -> &'static str {
    match channel {
        "win" => {
            "Windows 10 ou 11, 64 bits. SmartScreen avertit au premier lancement de l'installateur tant qu'il n'est pas signé : « Informations complémentaires », puis « Exécuter quand même »."
        }
        "osx" => {
            "Mac Apple Silicon, macOS 12 ou plus. Tant que l'installateur n'est pas notarisé : Réglages Système, Confidentialité et sécurité, « Ouvrir quand même »."
        }
        _ => "",
    }
}
