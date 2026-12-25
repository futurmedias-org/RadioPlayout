//! Referentiel de la programmation : horloges, sequences, grille, regles, campagnes, evenements et listes d'actions.

use axum::http::StatusCode;
use radio_contracts::{
    ActionListDto, AdCampaignDto, CategoryRuleDto, ClockDto, EventDto, GridAssignmentDto, GridExceptionDto, MusicTemplateDto,
    RotationRulesDto, TriggerBindingDto, perm,
};
use radio_server_core::CoreError;
use radio_server_data::{Category, params};
use serde::Serialize;

use super::{body_text, flag, id, instant, number, station};
use crate::error::ApiError;
use crate::http::body::DEFAULT_LIMIT;
use crate::http::{Ctx, Reply, Routes, empty, error, error_response, ok, with_type};
use crate::security::RouteDecision;

pub(super) fn map(routes: &mut Routes) {
    let see = RouteDecision::OnStation(&[perm::PROGRAMMATION_VOIR]);
    clocks(routes, &see);
    grid(routes, &see);
    rules(routes, &see);
    events(routes, &see);
}

radio_contracts::record! {
    pub struct CopyDayRequest {
        pub from_day: i32,
        pub to_day: i32,
        pub log_list_id: i32,
    }
}

fn clocks(routes: &mut Routes, see: &RouteDecision) {
    let edit = RouteDecision::OnStation(&[perm::PROGRAMMATION_HORLOGES]);
    routes.get("/api/stations/{code}/clocks", *see, async |ctx: Ctx| {
        let st = station(&ctx).await?;
        Ok(ok(&ctx.scheduling.clocks(st.id).await?))
    });
    // Creneaux Condition (contrat 1.30) : le contrat annonce par le poste suit l'enregistrement ; plus ancien, il n'ecrase pas une horloge qui en contient un (409).
    routes
        .put("/api/stations/{code}/clocks", edit, async |mut ctx: Ctx| {
            let dto: ClockDto = ctx.json(DEFAULT_LIMIT).await?;
            let st = station(&ctx).await?;
            let dto = ClockDto { station_id: st.id, ..dto };
            let announced = ctx.announced_contract().unwrap_or_default();
            Ok(ok(&ctx.scheduling.save_clock(&dto, Some(announced)).await?))
        })
        .run_to_end();
    routes
        .delete("/api/stations/{code}/clocks/{id:int}", edit, async |ctx: Ctx| {
            let id = id(&ctx, "id")?;
            let st = station(&ctx).await?;
            Ok(ok(&ctx.scheduling.delete_clock(st.id, id).await?))
        })
        .run_to_end();
    routes.get("/api/stations/{code}/templates", *see, async |ctx: Ctx| {
        let st = station(&ctx).await?;
        Ok(ok(&ctx.scheduling.templates(st.id).await?))
    });
    routes
        .put("/api/stations/{code}/templates", edit, async |mut ctx: Ctx| {
            let dto: MusicTemplateDto = ctx.json(DEFAULT_LIMIT).await?;
            let st = station(&ctx).await?;
            let dto = MusicTemplateDto { station_id: st.id, ..dto };
            Ok(ok(&ctx.scheduling.save_template(&dto).await?))
        })
        .run_to_end();
    routes
        .delete("/api/stations/{code}/templates/{id:int}", edit, delete_template)
        .run_to_end();
}

/// Suppression d'une sequence qui ne sert plus (contrat 1.28) ; la regle et ses phrases sont aussi rendues par la liste des sequences.
async fn delete_template(ctx: Ctx) -> Reply {
    let id: i32 = id(&ctx, "id")?;
    let st = station(&ctx).await?;
    let all = ctx.scheduling.templates(st.id).await?;
    let Some(found) = all.into_iter().find(|t| t.id == id) else {
        let detail = format!("n° {id} n'est pas une séquence de {}", ctx.route_value("code"));
        return Ok(error(StatusCode::NOT_FOUND, "séquence inconnue", Some(&detail)));
    };
    let mut details = format!("{} « {} » par l'API", found.code, found.name);
    let (reply, done) = match ctx.scheduling.delete_template(st.id, id).await {
        Ok(true) => {
            let dto = MusicTemplateDto {
                delete_blockers: Some(Vec::new()),
                ..found
            };
            (ok(&dto), true)
        }
        // Une autre demande l'a supprimee juste avant (double clic, deux postes) : pas un echec, l'audit le dit.
        Ok(false) => {
            details += " : déjà supprimée par une autre demande";
            let detail = format!("La séquence {} a déjà été supprimée.", found.code);
            (error(StatusCode::NOT_FOUND, "séquence inconnue", Some(&detail)), true)
        }
        Err(failure @ CoreError::InvalidOperation(_)) => (error_response(&ApiError::from(failure)), false),
        Err(failure) => return Err(failure.into()),
    };
    let user = ctx.user()?.user_name();
    ctx.audit
        .write(user, "sequence.delete", Some(st.id), Some(&details), ctx.remote(), done)
        .await;
    Ok(reply)
}

fn grid(routes: &mut Routes, see: &RouteDecision) {
    let edit = RouteDecision::OnStation(&[perm::PROGRAMMATION_GRILLE]);
    routes.get("/api/stations/{code}/grid", *see, async |ctx: Ctx| {
        let list = number(&ctx, "list")?;
        let st = station(&ctx).await?;
        Ok(ok(&ctx.scheduling.grid(st.id, list).await?))
    });
    routes
        .put("/api/stations/{code}/grid", edit, async |mut ctx: Ctx| {
            let cells: Vec<GridAssignmentDto> = ctx.json(DEFAULT_LIMIT).await?;
            let st = station(&ctx).await?;
            ctx.scheduling.set_grid(st.id, &cells).await?;
            Ok(ok(&true))
        })
        .run_to_end();
    routes
        .post("/api/stations/{code}/grid/copy-day", edit, async |mut ctx: Ctx| {
            let req: CopyDayRequest = ctx.json(DEFAULT_LIMIT).await?;
            let st = station(&ctx).await?;
            ctx.scheduling.copy_day(st.id, req.from_day, req.to_day, req.log_list_id).await?;
            Ok(ok(&true))
        })
        .run_to_end();
    routes.get("/api/stations/{code}/grid/exceptions", *see, async |ctx: Ctx| {
        let list = number(&ctx, "list")?;
        let st = station(&ctx).await?;
        Ok(ok(&ctx.scheduling.exceptions(st.id, None, list).await?))
    });
    routes
        .post("/api/stations/{code}/grid/exceptions", edit, async |mut ctx: Ctx| {
            let dto: GridExceptionDto = ctx.json(DEFAULT_LIMIT).await?;
            let st = station(&ctx).await?;
            Ok(ok(&ctx.scheduling.add_exception(st.id, &dto).await?))
        })
        .run_to_end();
    routes
        .delete("/api/stations/{code}/grid/exceptions/{id:int}", edit, async |ctx: Ctx| {
            let id = id(&ctx, "id")?;
            let st = station(&ctx).await?;
            Ok(ok(&ctx.scheduling.delete_exception(st.id, id).await?))
        })
        .run_to_end();
}

/// Le resultat ecrit par le C# pour une regle de categorie : un resultat dans un resultat.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Nested {
    value: bool,
    status_code: u16,
}

fn rules(routes: &mut Routes, see: &RouteDecision) {
    let edit = RouteDecision::OnStation(&[perm::PROGRAMMATION_REGLES]);
    let sell = RouteDecision::OnStation(&[perm::PROGRAMMATION_CAMPAGNES]);
    routes.get("/api/stations/{code}/rules", *see, async |ctx: Ctx| {
        let st = station(&ctx).await?;
        Ok(ok(&ctx.scheduling.rules(st.id).await?))
    });
    routes
        .put("/api/stations/{code}/rules", edit, async |mut ctx: Ctx| {
            let dto: RotationRulesDto = ctx.json(DEFAULT_LIMIT).await?;
            let st = station(&ctx).await?;
            ctx.scheduling.save_rules(st.id, &dto).await?;
            Ok(empty(StatusCode::NO_CONTENT))
        })
        .run_to_end();
    routes.get("/api/stations/{code}/rules/categories", *see, async |ctx: Ctx| {
        let st = station(&ctx).await?;
        Ok(ok(&ctx.scheduling.category_rules(st.id).await?))
    });
    routes
        .put("/api/stations/{code}/rules/categories", edit, async |mut ctx: Ctx| {
            let dto: CategoryRuleDto = ctx.json(DEFAULT_LIMIT).await?;
            let st = station(&ctx).await?;
            // Le droit vaut pour cette station : la categorie d'une autre est inconnue ici (le C# l'ecrivait quand meme).
            let mut db = ctx.context.db.context();
            let mine = db
                .query::<Category>()
                .filter("`Id` = ? AND `StationId` = ?", params![dto.category_id, st.id]);
            if !mine.any().await? {
                return Err(CoreError::Argument(format!("Catégorie #{} inconnue", dto.category_id)).into());
            }
            ctx.scheduling.save_category_rule(&dto).await?;
            Ok(ok(&Nested {
                value: true,
                status_code: 200,
            }))
        })
        .run_to_end();
    routes.get("/api/stations/{code}/campaigns", *see, async |ctx: Ctx| {
        let all = flag(&ctx, "all")?.unwrap_or(false);
        let st = station(&ctx).await?;
        Ok(ok(&ctx.scheduling.campaigns(st.id, all).await?))
    });
    routes
        .put("/api/stations/{code}/campaigns", sell, async |mut ctx: Ctx| {
            let dto: AdCampaignDto = ctx.json(DEFAULT_LIMIT).await?;
            let st = station(&ctx).await?;
            let dto = AdCampaignDto { station_id: st.id, ..dto };
            Ok(ok(&ctx.scheduling.save_campaign(&dto).await?))
        })
        .run_to_end();
    routes
        .delete("/api/stations/{code}/campaigns/{id:int}", sell, async |ctx: Ctx| {
            let id = id(&ctx, "id")?;
            let st = station(&ctx).await?;
            Ok(ok(&ctx.scheduling.delete_campaign(st.id, id).await?))
        })
        .run_to_end();
    routes.get("/api/stations/{code}/campaigns/{id:int}/report", *see, async |ctx: Ctx| {
        let id = id(&ctx, "id")?;
        let (from, to) = (instant(&ctx, "from")?, instant(&ctx, "to")?);
        let st = station(&ctx).await?;
        Ok(ok(&ctx.scheduling.campaign_report(st.id, id, from, to).await?))
    });
}

#[derive(Serialize)]
struct Imported {
    events: usize,
    bindings: usize,
    lists: usize,
}

fn events(routes: &mut Routes, see: &RouteDecision) {
    let edit = RouteDecision::OnStation(&[perm::PROGRAMMATION_EVENEMENTS]);
    routes.get("/api/stations/{code}/events", *see, async |ctx: Ctx| {
        let st = station(&ctx).await?;
        Ok(ok(&ctx.events.get_events(st.id).await?))
    });
    routes
        .put("/api/stations/{code}/events", edit, async |mut ctx: Ctx| {
            let dto: EventDto = ctx.json(DEFAULT_LIMIT).await?;
            let st = station(&ctx).await?;
            let dto = EventDto { station_id: st.id, ..dto };
            Ok(ok(&ctx.events.save_event(&dto, Some(ctx.user()?.user_name())).await?))
        })
        .run_to_end();
    routes
        .delete("/api/stations/{code}/events/{name}", edit, async |ctx: Ctx| {
            let st = station(&ctx).await?;
            Ok(ok(&ctx.events.delete_event(st.id, ctx.route_value("name")).await?))
        })
        .run_to_end();
    routes.get("/api/stations/{code}/bindings", *see, async |ctx: Ctx| {
        let st = station(&ctx).await?;
        Ok(ok(&ctx.events.get_bindings(st.id).await?))
    });
    routes
        .put("/api/stations/{code}/bindings", edit, async |mut ctx: Ctx| {
            let dto: TriggerBindingDto = ctx.json(DEFAULT_LIMIT).await?;
            let st = station(&ctx).await?;
            let dto = TriggerBindingDto { station_id: st.id, ..dto };
            Ok(ok(&ctx.events.save_binding(&dto).await?))
        })
        .run_to_end();
    routes
        .delete("/api/stations/{code}/bindings/{id:long}", edit, async |ctx: Ctx| {
            let id = id(&ctx, "id")?;
            let st = station(&ctx).await?;
            Ok(ok(&ctx.events.delete_binding(st.id, id).await?))
        })
        .run_to_end();
    routes.get("/api/stations/{code}/actionlists", *see, async |ctx: Ctx| {
        let st = station(&ctx).await?;
        Ok(ok(&ctx.events.get_lists(st.id).await?))
    });
    routes
        .put("/api/stations/{code}/actionlists", edit, async |mut ctx: Ctx| {
            let dto: ActionListDto = ctx.json(DEFAULT_LIMIT).await?;
            let st = station(&ctx).await?;
            let dto = ActionListDto { station_id: st.id, ..dto };
            Ok(ok(&ctx.events.save_list(&dto).await?))
        })
        .run_to_end();
    routes
        .delete("/api/stations/{code}/actionlists/{name}", edit, async |ctx: Ctx| {
            let st = station(&ctx).await?;
            Ok(ok(&ctx.events.delete_list(st.id, ctx.route_value("name")).await?))
        })
        .run_to_end();
    routes.get("/api/stations/{code}/events/export", edit, async |ctx: Ctx| {
        let st = station(&ctx).await?;
        Ok(with_type(StatusCode::OK, "application/xml", ctx.events.export_xml(st.id).await?))
    });
    routes.post("/api/stations/{code}/events/import", edit, import_events).run_to_end();
}

async fn import_events(mut ctx: Ctx) -> Reply {
    let replace = flag(&ctx, "replace")?.unwrap_or(false);
    let st = station(&ctx).await?;
    let xml = body_text(&mut ctx).await?;
    let result = ctx.events.import_xml(st.id, &xml, replace).await;
    if result.is_ok() || super::media::refused(&result) {
        let details = format!("replace={}", if replace { "True" } else { "False" });
        ctx.audit
            .log(ctx.user()?.user_name(), "events.import", Some(st.id), Some(&details), ctx.remote())
            .await;
    }
    let done = result?;
    Ok(ok(&Imported {
        events: done.events,
        bindings: done.bindings,
        lists: done.lists,
    }))
}
