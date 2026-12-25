//! Disposition du cartwall d'une station.

use axum::http::StatusCode;
use radio_automation::cartwall::CartwallLayout;
use radio_contracts::perm;

use super::{body_text, station};
use crate::http::{Ctx, Reply, Routes, empty, error, with_type};
use crate::security::RouteDecision;

pub(super) fn map(routes: &mut Routes) {
    routes.get(
        "/api/stations/{code}/cartwall",
        RouteDecision::OnStation(&[perm::CARTWALL_VOIR]),
        async |ctx: Ctx| {
            let st = station(&ctx).await?;
            Ok(with_type(
                StatusCode::OK,
                "application/json",
                ctx.cartwall.get(st.id).await?.to_json(),
            ))
        },
    );
    routes
        .put(
            "/api/stations/{code}/cartwall",
            RouteDecision::OnStation(&[perm::CARTWALL_MODIFIER]),
            save,
        )
        .run_to_end();
}

async fn save(mut ctx: Ctx) -> Reply {
    let st = station(&ctx).await?;
    let content = body_text(&mut ctx).await?;
    let saved = match CartwallLayout::from_json(&content) {
        Ok(layout) => ctx
            .cartwall
            .save(st.id, &layout, Some(ctx.user()?.user_name()))
            .await
            .map_err(|e| e.to_string()),
        Err(error) => Err(error.to_string()),
    };
    Ok(match saved {
        Ok(()) => empty(StatusCode::NO_CONTENT),
        Err(text) => error(StatusCode::BAD_REQUEST, "disposition invalide", Some(&text)),
    })
}
