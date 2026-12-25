//! Les stations d'un compte.

use std::collections::HashMap;

use axum::http::StatusCode;
use radio_contracts::{EncoderProfileDto, StationSummaryDto};
use radio_server_core::encoders::HouseIcecast;
use radio_server_data::{EncoderProfileRow, MediaItem, Station, UserRow, params};

use crate::error::Result;
use crate::http::{Ctx, Routes, Services, error, ok};
use crate::security::RouteDecision;

pub(super) fn map(routes: &mut Routes) {
    routes.get(
        "/api/stations",
        RouteDecision::SignedIn("ses propres stations : celles où il a au moins un droit"),
        async |ctx: Ctx| {
            Ok(match ctx.users.get(ctx.user()?.user_id()).await? {
                None => error(StatusCode::NOT_FOUND, "compte inconnu", None),
                Some(user) => ok(&stations_for(&ctx, &user).await?),
            })
        },
    );
}

/// Une station existe pour ce compte s'il y a au moins un droit ; relu en base, c'est ce que voit le poste a sa connexion.
pub async fn stations_for(services: &Services, user: &UserRow) -> Result<Vec<StationSummaryDto>> {
    let rights = services.users.access_of(user.id).await?;
    let mut db = services.context.db.context();
    let mut visible = db
        .query::<Station>()
        .filter("`IsEnabled` = ?", params![true])
        .order_by("`Code`")
        .to_list()
        .await?;
    visible.retain(|s| rights.can_see_station(&s.code));
    let ids: Vec<i32> = visible.iter().map(|s| s.id).collect();
    let mut urls = stream_urls(services, &ids).await?;
    let mut result = Vec::with_capacity(visible.len());
    for s in visible {
        let media = db
            .query::<MediaItem>()
            .filter("`StationId` = ? AND `IsMissing` = ?", params![s.id, false])
            .count()
            .await?;
        // Contrat 1.15 (ADR-0049) : hebergement et adresse du flux.
        let hosting = services.context.hosting.describe(&s.code, s.is_enabled);
        result.push(StationSummaryDto {
            media_count: i32::try_from(media).unwrap_or(i32::MAX),
            hosted: Some(hosting.hosted),
            state: Some(hosting.state),
            state_reason: hosting.reason,
            stream_url: urls.remove(&s.id),
            id: s.id,
            code: s.code,
            name: s.name,
            time_zone: s.time_zone,
            is_enabled: s.is_enabled,
        });
    }
    Ok(result)
}

/// Adresse publique du flux de chaque station (Icecast maison, ADR-0049) ; absente si elle est inconnue.
pub async fn stream_urls(services: &Services, station_ids: &[i32]) -> Result<HashMap<i32, String>> {
    let icecast = services.context.icecast.as_ref();
    let mut urls = HashMap::new();
    if icecast.is_none_or(|i| i.public_url.is_none()) {
        return Ok(urls);
    }
    let mut db = services.context.db.context();
    for id in station_ids {
        let rows = db
            .query::<EncoderProfileRow>()
            .filter("`StationId` = ?", params![*id])
            .to_list()
            .await?;
        let profiles: Vec<EncoderProfileDto> = rows.iter().map(EncoderProfileRow::to_dto).collect();
        if let Some(url) = HouseIcecast::stream_url(icecast, &profiles) {
            urls.insert(*id, url);
        }
    }
    Ok(urls)
}
