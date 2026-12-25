//! Piges : reglages du logger d'antenne de la station tenue par ce serveur (qualite, retention), occupation du disque et etat de l'enregistrement. Memes regles que
//! `PUT S/airchecks/settings` : appliques a la prochaine heure ronde, enregistres en base.

use std::path::Path;
use std::sync::Arc;

use askama::Template;
use axum::http::StatusCode;
use radio_contracts::{AircheckSettingsDto, AudioLoggerStatusDto, aircheck_conventions, perm};
use radio_server_core::administration::StationInfo;
use radio_server_core::airchecks::AircheckArchiveStatus;
use radio_server_data::ServerSettingsStore;
use radio_server_encoders::AircheckCatalog;

use crate::admin::frame::{Frame, Head, audit, done, fail, refused, show};
use crate::admin::page_access::{Handler, Page, PageDecision};
use crate::admin::ui;
use crate::admin_operations;
use crate::error::ApiError;
use crate::hosting::StationRuntime;
use crate::http::{Ctx, Reply};

pub(super) static PAGE: Page = Page::new(
    "/admin/piges",
    PageDecision::Need(&[perm::PIGES_REGLER]),
    &[Handler::GET, Handler::POST],
)
.of_station();

#[derive(Template)]
#[template(path = "admin/piges.html")]
struct View {
    p: Frame,
    st: Option<StationInfo>,
    hosted: bool,
    settings: Option<AircheckSettingsDto>,
    logger: Option<AudioLoggerStatusDto>,
    /// Stockage S3 des piges de cette station, vu de ce processus ; ses reglages sont reserves a l'administrateur du serveur.
    archive: Option<AircheckArchiveStatus>,
}

pub(super) async fn handle(ctx: Ctx) -> Reply {
    let st = ctx.station.current.clone();
    let runtime = st.as_ref().and_then(|s| ctx.context.hosting.get(&s.code));
    let catalog = runtime.as_ref().and_then(|r| Some((r.clone(), r.airchecks.clone()?)));
    if ctx.handler == "post" {
        return save(ctx, st, catalog).await;
    }
    let settings = match &catalog {
        Some((runtime, catalog)) => {
            let store = ServerSettingsStore::new(&ctx.context.db);
            Some(admin_operations::aircheck_settings(runtime, catalog, &store).await?)
        }
        None => None,
    };
    let archive = ctx.context.aircheck_archive.as_ref();
    let view = View {
        p: Frame::new(&ctx, Head::new("Piges", "piges")).await?,
        hosted: runtime.is_some(),
        settings,
        logger: catalog.as_ref().and_then(|(r, _)| r.audio_logger_status()),
        archive: catalog.as_ref().and_then(|(r, _)| archive?.status_of(r.station_code())),
        st,
    };
    show(StatusCode::OK, &view)
}

async fn save(ctx: Ctx, st: Option<StationInfo>, catalog: Option<(Arc<StationRuntime>, Arc<AircheckCatalog>)>) -> Reply {
    let here = ctx.station.here(&ctx);
    let (Some(st), Some((runtime, catalog))) = (st, catalog) else {
        return fail(&ctx, "Piges indisponibles pour cette station sur ce serveur.", &here).await;
    };
    let input = ctx.input();
    let store = ServerSettingsStore::new(&ctx.context.db);
    let (days, kbps) = (input.int("RetentionDays").unwrap_or(0), input.int("BitrateKbps").unwrap_or(0));
    match admin_operations::update_aircheck_settings(&runtime, &catalog, &store, days, Some(kbps)).await {
        Ok((_, changes)) => {
            audit(&ctx, "airchecks.settings", Some(st.id), &changes).await;
            let message = format!("Réglages des piges enregistrés ({changes}) : ils s'appliquent à la prochaine heure ronde.");
            done(&ctx, message, &here).await
        }
        Err(ApiError::Refused { title, detail }) => {
            refused(&ctx, "airchecks.settings", Some(st.id), &format!("{title} : {detail}")).await;
            fail(&ctx, format!("Réglage refusé ({title}) : {detail}."), &here).await
        }
        Err(failure) => Err(failure.into()),
    }
}

fn file_name(path: &str) -> &str {
    Path::new(path).file_name().and_then(|n| n.to_str()).unwrap_or(path)
}

/// Taille d'une heure de pige.
fn hour_size(kbps: &i32) -> String {
    ui::bytes(i64::from(*kbps) * 1000 / 8 * 3600)
}
