//! Les pages de l'administration (`Admin/Pages`), une par module : son acces (`PAGE`), son modele et ses gestionnaires (`handle`).

mod alerte;
mod alertes;
mod compte;
mod comptes;
mod diffusion;
mod index;
mod journal;
mod login;
mod login_code;
mod login_enrol;
mod logout;
mod mediatheque;
mod mon_compte;
mod piges;
mod piges_s3;
mod postes;
mod refus;
mod sortie;
mod stations;
mod stereo_tool;
mod telecharger;
mod theme;
mod voice_tracks;

use std::future::Future;

use axum::http::{Method, StatusCode};
use radio_contracts::{AccountAccess, PermissionCategory, access_summary};
use radio_server_core::CoreError;
use radio_server_data::DbError;

use super::page_access::{Page, PageDecision};
use crate::error::{ApiError, Result};
use crate::http::{Ctx, Failure, Reply, Routes, empty};
use crate::security::RouteDecision;

pub(super) fn map(routes: &mut Routes) {
    page(routes, &alerte::PAGE, alerte::handle);
    page(routes, &alertes::PAGE, alertes::handle);
    page(routes, &compte::PAGE, compte::handle);
    page(routes, &comptes::PAGE, comptes::handle);
    page(routes, &diffusion::PAGE, diffusion::handle);
    page(routes, &index::PAGE, index::handle);
    page(routes, &journal::PAGE, journal::handle);
    page(routes, &login::PAGE, login::handle);
    page(routes, &login_code::PAGE, login_code::handle);
    page(routes, &login_enrol::PAGE, login_enrol::handle);
    page(routes, &logout::PAGE, logout::handle);
    page(routes, &mediatheque::PAGE, mediatheque::handle);
    page(routes, &mon_compte::PAGE, mon_compte::handle);
    page(routes, &piges::PAGE, piges::handle);
    page(routes, &piges_s3::PAGE, piges_s3::handle);
    page(routes, &postes::PAGE, postes::handle);
    page(routes, &refus::PAGE, refus::handle);
    page(routes, &sortie::PAGE, sortie::handle);
    page(routes, &stations::PAGE, stations::handle);
    page(routes, &stereo_tool::PAGE, stereo_tool::handle);
    page(routes, &telecharger::PAGE, telecharger::handle);
    page(routes, &theme::PAGE, theme::handle);
    page(routes, &voice_tracks::PAGE, voice_tracks::handle);
}

/// Ce qu'une page demande va au bout, son audit compris, meme si le navigateur raccroche. Une panne y donne une 500 sans texte.
fn page<F: Future<Output = Reply> + Send + 'static>(routes: &mut Routes, page: &'static Page, handle: fn(Ctx) -> F) {
    routes
        .methods(
            &[Method::GET, Method::HEAD, Method::POST],
            page.template,
            RouteDecision::Page(PageDecision::Page(page)),
            move |ctx| async move {
                handle(ctx).await.or_else(|failure| match failure {
                    Failure::Error(error) => {
                        tracing::error!("Page {} en echec : {error}", page.template);
                        Ok(empty(StatusCode::INTERNAL_SERVER_ERROR))
                    }
                    reply => Err(reply),
                })
            },
        )
        .run_to_end();
}

/// Un refus du metier, a montrer sur la page et a noter dans l'audit ; une panne, non.
fn is_refusal(failure: &ApiError) -> bool {
    match failure {
        ApiError::Core(error) => is_core_refusal(error),
        ApiError::Permission(_) | ApiError::Escalation(_) | ApiError::Refused { .. } => true,
        ApiError::TotpKeyUnavailable(_) => false,
    }
}

fn is_core_refusal(failure: &CoreError) -> bool {
    match failure {
        CoreError::Argument(_) | CoreError::InvalidOperation(_) => true,
        CoreError::Db(error) => matches!(error, DbError::InvalidOperation(_) | DbError::ReadOnly(_)),
        CoreError::NotFound(_) | CoreError::Format(_) | CoreError::Io(_) => false,
    }
}

fn core_refusal(failure: CoreError) -> Result<String> {
    refusal(failure.into())
}

/// Le message d'un refus, ou la panne.
fn refusal(failure: ApiError) -> Result<String> {
    if is_refusal(&failure) {
        Ok(failure.to_string())
    } else {
        Err(failure)
    }
}

/// Resume des droits d'un compte (`_AccessSummary`).
struct AccessSummaryView {
    title: &'static str,
    /// La phrase seule, quand il n'y a pas de lignes a montrer.
    sentence: Option<&'static str>,
    lines: Vec<SummaryLine>,
    note: Option<&'static str>,
}

struct SummaryLine {
    category: String,
    place: String,
    labels: String,
}

impl AccessSummaryView {
    fn new(
        title: &'static str,
        access: &AccountAccess,
        stations: &[String],
        catalog: Option<&[PermissionCategory]>,
        note: Option<&'static str>,
    ) -> Self {
        let lines = access_summary::lines(access, stations, catalog);
        Self {
            title,
            sentence: access_summary::sentence(access, &lines),
            lines: lines
                .into_iter()
                .map(|line| SummaryLine {
                    category: line.category,
                    place: line.r#where,
                    labels: line.labels.join(", "),
                })
                .collect(),
            note,
        }
    }
}
