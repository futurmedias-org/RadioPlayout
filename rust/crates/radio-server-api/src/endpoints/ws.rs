//! `/ws/stations/{code}` : l'etat d'antenne, les niveaux et les changements d'une station, pousses aux postes.

use axum::extract::FromRequestParts;
use axum::extract::ws::WebSocketUpgrade;
use axum::http::StatusCode;
use futures_util::FutureExt;
use radio_contracts::{AccessChangedDto, perm};

use super::{not_hosted, station};
use crate::http::{Ctx, Reply, Routes, empty};
use crate::security::{RouteDecision, refusal};
use crate::ws_hub::{WsAccessState, WsAccessWatch};

pub(super) fn map(routes: &mut Routes) {
    routes.any(
        "/ws/stations/{code}",
        RouteDecision::OwnCredential(
            "jeton porteur lu dans ?access_token=, puis antenne.voir, revu tant que la connexion dure",
            &[perm::ANTENNE_VOIR],
        ),
        open,
    );
}

/// Refuse a l'ouverture avec le droit manquant, en clair ; ouvert, le droit est revu regulierement : les commandes passent par REST et ont le leur.
async fn open(mut ctx: Ctx) -> Reply {
    let Ok(upgrade) = WebSocketUpgrade::from_request_parts(&mut ctx.parts, &()).await else {
        return Ok(empty(StatusCode::BAD_REQUEST));
    };
    let Some(viewer) = ctx.principal.clone() else {
        return Ok(empty(StatusCode::UNAUTHORIZED));
    };
    let code = ctx.route_value("code").to_owned();
    if !ctx.access.is_allowed(&viewer, perm::ANTENNE_VOIR, Some(&code)).await? {
        return Ok(refusal(&ctx, perm::ANTENNE_VOIR, Some(&code)).await);
    }
    let Some(hub) = ctx.hubs.get(&code) else {
        let st = station(&ctx).await?;
        return Ok(not_hosted(&ctx, &code, st.is_enabled));
    };
    let services = ctx.services().clone();
    Ok(upgrade.on_upgrade(move |socket| async move {
        let name = viewer.user_name().to_owned();
        let watch = WsAccessWatch {
            period: services.access_sweep,
            read: Box::new(move || {
                let (services, viewer, code) = (services.clone(), viewer.clone(), code.clone());
                async move {
                    let rights = services.access.for_principal(&viewer).await?;
                    Ok(WsAccessState {
                        can_watch: services.access.allows(&rights, viewer.user_name(), perm::ANTENNE_VOIR, Some(&code)),
                        fingerprint: rights.fingerprint(),
                        changed: AccessChangedDto {
                            is_enabled: rights.is_enabled,
                            is_super_admin: rights.is_super_admin,
                            rules: rights.rules.clone(),
                        },
                    })
                }
                .boxed()
            }),
        };
        hub.serve(socket, &name, Some(watch)).await;
    }))
}
