//! Rapports de diffusion : resume et export.

use axum::http::StatusCode;
use axum::http::header::CONTENT_DISPOSITION;
use radio_contracts::{AsRunExportFormat, perm};
use radio_server_core::grid_time::find_time_zone;
use radio_server_core::reporting::ReportService;

use super::{instant, known, stamp, station};
use crate::http::files::disposition;
use crate::http::{Ctx, Reply, Routes, ok, with_type};
use crate::security::RouteDecision;

pub(super) fn map(routes: &mut Routes) {
    routes.get(
        "/api/stations/{code}/reports/summary",
        RouteDecision::OnStation(&[perm::RAPPORTS_VOIR]),
        async |ctx: Ctx| {
            let (from, to) = (instant(&ctx, "from")?, instant(&ctx, "to")?);
            let st = station(&ctx).await?;
            Ok(ok(&ctx.reports.summary(st.id, from, to).await?))
        },
    );
    routes.get(
        "/api/stations/{code}/reports/export",
        RouteDecision::OnStation(&[perm::RAPPORTS_EXPORTER]),
        export,
    );
}

async fn export(ctx: Ctx) -> Reply {
    let (from, to) = (instant(&ctx, "from")?, instant(&ctx, "to")?);
    let st = station(&ctx).await?;
    let format = known(ctx.query.first("format"), AsRunExportFormat::parse).unwrap_or(AsRunExportFormat::Csv);
    let content = ctx.reports.export(st.id, from, to, format, &st.code).await?;
    let details = format!("{format} {} -> {}", stamp(from), stamp(to));
    let user = ctx.user()?.user_name();
    ctx.audit
        .log(user, "report.export", Some(st.id), Some(&details), ctx.remote())
        .await;
    let zone = find_time_zone(Some(&st.time_zone));
    let name = ReportService::file_name_for(&st.code, format, from.in_zone(zone), to.in_zone(zone));
    ctx.set_header(CONTENT_DISPOSITION, &disposition(&name));
    Ok(with_type(
        StatusCode::OK,
        match format {
            AsRunExportFormat::Xml => "application/xml",
            _ => "text/csv; charset=utf-8",
        },
        content,
    ))
}
