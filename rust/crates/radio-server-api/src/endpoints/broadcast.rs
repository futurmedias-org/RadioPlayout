//! Encodeurs, titre en cours et sorties de diffusion (Icecast, SHOUTcast).
//!
//! Le mot de passe d'une source ne s'ecrit que dans un sens (contrat 1.7) : jamais renvoye ; un envoi avec un mot de passe vide garde celui qui est enregistre. Chaque
//! changement s'applique tout de suite en ne redemarrant que la sortie concernee, jamais l'antenne.

use axum::http::StatusCode;
use radio_contracts::{BroadcastOutputUpsertDto, EncoderProfileDto, EncoderStatusDto, ItemKind, perm};
use radio_server_core::encoders::EncoderProfileService;
use radio_server_encoders::NowPlayingOptions;

use super::media::refused;
use super::{id, station};
use crate::admin_operations;
use crate::http::body::DEFAULT_LIMIT;
use crate::http::{Ctx, Failure, Reply, Routes, empty, error, ok};
use crate::security::RouteDecision;

pub(super) fn map(routes: &mut Routes) {
    let see = RouteDecision::OnStation(&[perm::DIFFUSION_VOIR]);
    let edit = RouteDecision::OnStation(&[perm::DIFFUSION_ENCODEURS]);
    let outputs = RouteDecision::OnStation(&[perm::DIFFUSION_SORTIES]);
    routes.get("/api/stations/{code}/encoders", see, async |ctx: Ctx| {
        let st = station(&ctx).await?;
        let mut all = ctx.encoders.get(st.id).await?;
        all.iter_mut().for_each(|p| p.password.clear());
        Ok(ok(&all))
    });
    routes.put("/api/stations/{code}/encoders", edit, save_encoder).run_to_end();
    routes
        .delete("/api/stations/{code}/encoders/{name}", edit, async |ctx: Ctx| {
            let st = station(&ctx).await?;
            Ok(ok(&ctx.encoders.delete(st.id, ctx.route_value("name")).await?))
        })
        .run_to_end();
    routes.get("/api/stations/{code}/nowplaying", see, now_playing);
    routes
        .put("/api/stations/{code}/nowplaying", edit, async |mut ctx: Ctx| {
            let dto: NowPlayingDto = ctx.json(DEFAULT_LIMIT).await?;
            let st = station(&ctx).await?;
            ctx.encoders.save_now_playing(st.id, &dto.into_options()).await?;
            Ok(empty(StatusCode::NO_CONTENT))
        })
        .run_to_end();
    routes.get("/api/stations/{code}/outputs", outputs, async |ctx: Ctx| {
        let st = station(&ctx).await?;
        let statuses = statuses(&ctx);
        let all = ctx.encoders.get(st.id).await?;
        let all: Vec<_> = all
            .iter()
            .map(|p| EncoderProfileService::to_output(p, status_of(&statuses, &p.name)))
            .collect();
        Ok(ok(&all))
    });
    routes.put("/api/stations/{code}/outputs", outputs, save_output).run_to_end();
    routes
        .delete("/api/stations/{code}/outputs/{id:long}", outputs, delete_output)
        .run_to_end();
    routes.post("/api/stations/{code}/outputs/test", outputs, test_output);
}

radio_contracts::record! {
    /// Reglages du titre en cours tels que l'API les ecrit ; sans `kinds`, la musique seule change le titre.
    pub struct NowPlayingDto {
        pub title_format: String = "{artist} - {title}".into(),
        pub default_display: Option<String>,
        pub kinds: Option<Vec<ItemKind>>,
        pub text_file: Option<String>,
        pub json_file: Option<String>,
        pub xml_file: Option<String>,
        pub webhook_url: Option<String>,
        pub reset_on_other_kinds: bool,
    }
    computed { kinds_value: Vec<ItemKind> }
}

impl NowPlayingDto {
    fn kinds_value(&self) -> Vec<ItemKind> {
        self.kinds.clone().unwrap_or_else(|| vec![ItemKind::Music])
    }

    fn into_options(self) -> NowPlayingOptions {
        NowPlayingOptions {
            kinds: self.kinds_value(),
            title_format: self.title_format,
            default_display: self.default_display,
            text_file: self.text_file,
            json_file: self.json_file,
            xml_file: self.xml_file,
            webhook_url: self.webhook_url,
            reset_on_other_kinds: self.reset_on_other_kinds,
        }
    }
}

async fn now_playing(ctx: Ctx) -> Reply {
    let st = station(&ctx).await?;
    let stored = ctx.encoders.get_now_playing_row(st.id).await?.is_some();
    let options = ctx.encoders.get_now_playing(st.id, &st.code).await?;
    Ok(ok(&NowPlayingDto {
        title_format: options.title_format,
        default_display: options.default_display,
        kinds: stored.then_some(options.kinds),
        text_file: options.text_file,
        json_file: options.json_file,
        xml_file: options.xml_file,
        webhook_url: options.webhook_url,
        reset_on_other_kinds: options.reset_on_other_kinds,
    }))
}

async fn save_encoder(mut ctx: Ctx) -> Reply {
    let dto: EncoderProfileDto = ctx.json(DEFAULT_LIMIT).await?;
    let st = station(&ctx).await?;
    let mut dto = EncoderProfileDto { station_id: st.id, ..dto };
    if dto.password.is_empty() {
        let all = ctx.encoders.get(st.id).await?;
        let same = |p: &EncoderProfileDto| if dto.id > 0 { p.id == dto.id } else { p.name == dto.name };
        if let Some(previous) = all.into_iter().find(same) {
            dto.password = previous.password;
        }
    }
    let result = ctx.encoders.save(&dto).await;
    if result.is_ok() || refused(&result) {
        let user = ctx.user()?.user_name();
        ctx.audit
            .write(user, "encoder.save", Some(st.id), Some(&dto.name), ctx.remote(), result.is_ok())
            .await;
    }
    let mut saved = result?;
    saved.password.clear();
    reload(&ctx).await?;
    Ok(ok(&saved))
}

/// Applique les reglages a la station si son antenne tourne ici.
async fn reload(ctx: &Ctx) -> Result<(), Failure> {
    let runtime = ctx.context.hosting.get(ctx.route_value("code"));
    if let Some(encoders) = runtime.as_ref().and_then(|r| r.encoders.as_ref()) {
        encoders.reload().await?;
    }
    Ok(())
}

fn statuses(ctx: &Ctx) -> Vec<EncoderStatusDto> {
    let runtime = ctx.context.hosting.get(ctx.route_value("code"));
    runtime.and_then(|r| r.encoders.as_ref().map(|e| e.statuses())).unwrap_or_default()
}

fn status_of(statuses: &[EncoderStatusDto], name: &str) -> Option<EncoderStatusDto> {
    statuses.iter().find(|s| s.name == name).cloned()
}

async fn save_output(mut ctx: Ctx) -> Reply {
    let dto: BroadcastOutputUpsertDto = ctx.json(DEFAULT_LIMIT).await?;
    let st = station(&ctx).await?;
    let before = match dto.id {
        id if id > 0 => ctx.encoders.get_by_id(st.id, id).await?,
        _ => None,
    };
    let result = ctx.encoders.save_output(st.id, &dto).await;
    if result.is_ok() || refused(&result) {
        let details = admin_operations::output_audit_text(&dto, before.is_none());
        let user = ctx.user()?.user_name();
        ctx.audit
            .write(user, "output.save", Some(st.id), Some(&details), ctx.remote(), result.is_ok())
            .await;
    }
    let saved = result?;
    reload(&ctx).await?;
    let status = status_of(&statuses(&ctx), &saved.name);
    Ok(ok(&EncoderProfileService::to_output(&saved, status)))
}

async fn delete_output(ctx: Ctx) -> Reply {
    let id: i64 = id(&ctx, "id")?;
    let st = station(&ctx).await?;
    let removed = ctx.encoders.delete_by_id(st.id, id).await?;
    let details = match &removed {
        None => format!("#{id} inconnue"),
        Some(gone) => format!("{} ({}:{}{})", gone.name, gone.host, gone.port, gone.mount),
    };
    let user = ctx.user()?.user_name();
    ctx.audit
        .write(user, "output.delete", Some(st.id), Some(&details), ctx.remote(), removed.is_some())
        .await;
    if removed.is_none() {
        return Ok(error(StatusCode::NOT_FOUND, "sortie introuvable", Some("actualisez la liste")));
    }
    reload(&ctx).await?;
    Ok(ok(&true))
}

/// Une sortie qui diffuse deja occupe son point de montage : le serveur refuserait une seconde source, le test le dit sans essayer.
async fn test_output(mut ctx: Ctx) -> Reply {
    let dto: BroadcastOutputUpsertDto = ctx.json(DEFAULT_LIMIT).await?;
    let st = station(&ctx).await?;
    let (result, details) = admin_operations::test_output(&ctx.encoders, st.id, &dto, &statuses(&ctx)).await?;
    let user = ctx.user()?.user_name();
    ctx.audit
        .write(user, "output.test", Some(st.id), Some(&details), ctx.remote(), result.success)
        .await;
    Ok(ok(&result))
}
