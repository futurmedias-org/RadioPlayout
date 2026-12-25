//! Log d'une station : heures, generation, edition des lignes, heure libre, ecrans, listes, echange de fichiers.
//!
//! Le log d'une heure deja chargee se modifie par ces routes seulement (contrat 1.35) : une ligne passee ou a l'antenne, lue dans la playlist de ce processus, ne bouge
//! plus. La playlist d'antenne ne change pas : « Recharger l'heure » l'y applique.

use axum::http::StatusCode;
use radio_automation::PlaylistEntry;
use radio_contracts::{
    ApiErrorDto, DateTime, FreeHourRequest, GenerationJobState, GenerationRequestDto, LoadedHourRegenerationDto,
    LoadedHourRegenerationRequest, LoadedHourReloadDto, LoadedHourReloadRequest, LogEntriesRemovalDto, LogEntriesRemovalRequest,
    LogEntryRemovalLineDto, LogListDto, ScreenMoveRequest, api_error_codes, loaded_hour_regeneration, media_delete_rules, perm,
};
use radio_server_core::CoreError;
use radio_server_core::grid_time::floor_hour;
use radio_server_core::scheduling::SchedulingError;
use radio_server_core::scheduling::log_loader::{RegenerateRequest, ReloadRequest, studio_holds_the_air};
use radio_server_core::scheduling::scheduling_service::{Author, LoadedHourEdit};
use radio_server_data::{DbError, Station};

use super::media::live_playlist;
use super::{air_audit, body_text, flag, hosted, hour, id, instant, number, stamp, station};
use crate::error::ApiError;
use crate::generation_jobs::{GenerationJobs, GenerationStart};
use crate::hosting::{StationRuntime, studio_holding};
use crate::http::body::DEFAULT_LIMIT;
use crate::http::{Ctx, Failure, Reply, Response, Routes, empty, error, json_reply, ok, with_type};
use crate::security::{RouteDecision, permission_refusal};

pub(super) fn map(routes: &mut Routes) {
    let see = RouteDecision::OnStation(&[perm::PROGRAMMATION_VOIR]);
    let generate = RouteDecision::OnStation(&[perm::PROGRAMMATION_GENERER]);
    let edit = RouteDecision::OnStation(&[perm::PROGRAMMATION_LOG]);
    routes.get("/api/stations/{code}/log/hours", see, async |ctx: Ctx| {
        let (from, to) = (instant(&ctx, "from")?, instant(&ctx, "to")?);
        let entries = flag(&ctx, "entries")?.unwrap_or(true);
        let list = list(&ctx)?;
        let st = station(&ctx).await?;
        Ok(ok(&ctx.scheduling.hours(st.id, from, to, entries, list).await?))
    });
    routes
        .post("/api/stations/{code}/log/generate/jobs", generate, start_job)
        .run_to_end();
    routes.get("/api/stations/{code}/log/generate/jobs/current", see, async |ctx: Ctx| {
        let st = station(&ctx).await?;
        Ok(match ctx.generations.current(st.id) {
            Some(job) => ok(&job),
            None => empty(StatusCode::NO_CONTENT),
        })
    });
    routes.get("/api/stations/{code}/log/generate/jobs/{id}", see, async |ctx: Ctx| {
        let st = station(&ctx).await?;
        Ok(match ctx.generations.get(st.id, ctx.route_value("id")) {
            Some(job) => ok(&job),
            None => error(
                StatusCode::NOT_FOUND,
                "génération inconnue",
                Some("ce serveur ne connaît pas (ou plus) cette génération : il a sans doute redémarré depuis son lancement"),
            ),
        })
    });
    // Le poste attend la fin dans la requete, mais la generation n'en depend pas : elle va au bout s'il coupe.
    routes.post("/api/stations/{code}/log/generate", generate, generate_now);
    routes.get("/api/stations/{code}/log/generate/preview", see, async |ctx: Ctx| {
        let (from, to) = (instant(&ctx, "from")?, instant(&ctx, "to")?);
        let list = list(&ctx)?;
        let st = station(&ctx).await?;
        Ok(ok(&ctx.scheduling.preview(st.id, from, to, list).await?))
    });
    routes
        .post("/api/stations/{code}/log/hours/{hour}/regenerate", generate, regenerate)
        .run_to_end();
    routes
        .post(
            "/api/stations/{code}/log/hours/{hour}/regenerate-loaded",
            RouteDecision::InHandler(
                "programmation.generer et antenne.heures sur la station : la suite tirée entre dans la playlist d'antenne",
                loaded_hour_regeneration::PERMISSIONS,
            ),
            regenerate_loaded,
        )
        .run_to_end();
    routes
        .post(
            "/api/stations/{code}/log/hours/{hour}/reload",
            RouteDecision::OnStation(&[perm::ANTENNE_HEURES]),
            reload,
        )
        .run_to_end();
    routes.get("/api/stations/{code}/log/hours/{hour}/export", see, export);
    routes
        .post("/api/stations/{code}/log/hours/{hour}/import", edit, import)
        .run_to_end();
    routes.get("/api/stations/{code}/log/lists", see, async |ctx: Ctx| {
        let st = station(&ctx).await?;
        Ok(ok(&ctx.scheduling.lists(st.id).await?))
    });
    routes
        .put("/api/stations/{code}/log/lists", edit, async |mut ctx: Ctx| {
            let dto: LogListDto = ctx.json(DEFAULT_LIMIT).await?;
            let st = station(&ctx).await?;
            let dto = LogListDto { station_id: st.id, ..dto };
            Ok(ok(&ctx.scheduling.save_list(&dto).await?))
        })
        .run_to_end();
    routes
        .delete("/api/stations/{code}/log/lists/{id:int}", edit, async |ctx: Ctx| {
            let id = id(&ctx, "id")?;
            let st = station(&ctx).await?;
            Ok(ok(&ctx.scheduling.delete_list(st.id, id).await?))
        })
        .run_to_end();
    routes
        .post("/api/stations/{code}/log/entries/{id:long}/replace", edit, replace)
        .run_to_end();
    routes
        .delete("/api/stations/{code}/log/entries/{id:long}", edit, async |ctx: Ctx| {
            let id = id(&ctx, "id")?;
            let st = station(&ctx).await?;
            Ok(ok(&ctx
                .scheduling
                .remove_entry(st.id, id, author(&ctx)?, Some(&loaded_edit(&ctx)))
                .await?))
        })
        .run_to_end();
    routes
        .post("/api/stations/{code}/log/entries/{id:long}/move", edit, async |mut ctx: Ctx| {
            let id = id(&ctx, "id")?;
            let req: MoveRequest = ctx.json(DEFAULT_LIMIT).await?;
            let st = station(&ctx).await?;
            Ok(ok(&ctx
                .scheduling
                .move_entry(st.id, id, req.position, author(&ctx)?, Some(&loaded_edit(&ctx)))
                .await?))
        })
        .run_to_end();
    routes
        .post("/api/stations/{code}/log/hours/{hour}/entries", edit, insert)
        .run_to_end();
    routes
        .put("/api/stations/{code}/log/hours/{hour}/free", edit, set_free)
        .run_to_end();
    routes
        .delete("/api/stations/{code}/log/hours/{hour}/screens/{id:int}", edit, remove_screen)
        .run_to_end();
    routes
        .delete(
            "/api/stations/{code}/log/hours/{hour}/screens/{listId:int}/entries/{entryId:long}",
            edit,
            remove_screen_line,
        )
        .run_to_end();
    routes
        .post("/api/stations/{code}/log/hours/{hour}/screens/{listId:int}/move", edit, move_screen)
        .run_to_end();
    routes.post(
        "/api/stations/{code}/log/hours/{hour}/screens/{listId:int}/move/preview",
        edit,
        preview_screen_move,
    );
    routes
        .post("/api/stations/{code}/log/entries/remove", edit, remove_entries)
        .run_to_end();
}

radio_contracts::record! {
    pub struct ReplaceRequest {
        pub media_item_id: Option<i64>,
    }
}

radio_contracts::record! {
    pub struct MoveRequest {
        pub position: i32,
    }
}

radio_contracts::record! {
    pub struct InsertRequest {
        pub position: i32,
        pub media_item_id: i64,
    }
}

/// Liste de log demandee ; la principale par defaut.
fn list(ctx: &Ctx) -> Result<i32, Failure> {
    Ok(number(ctx, "list")?.unwrap_or(LogListDto::MAIN_ID))
}

/// Audit des heures (ADR-0031) : chaque edition porte l'utilisateur et le poste (adresse) qui l'a faite.
fn author(ctx: &Ctx) -> Result<Author<'_>, Failure> {
    Ok(Author::new(ctx.user()?.user_name(), ctx.remote()))
}

fn loaded_edit(ctx: &Ctx) -> LoadedHourEdit {
    LoadedHourEdit::new(live_playlist(ctx), DateTime::utc_now())
}

/// Une generation tourne deja pour la station : 409 avec un code stable (contrat 1.27), qui la fait et depuis quand.
fn busy(detail: String) -> Response {
    coded("génération en cours", detail, api_error_codes::GENERATION_BUSY)
}

fn coded(title: &str, detail: String, code: &str) -> Response {
    json_reply(
        StatusCode::CONFLICT,
        &ApiErrorDto {
            error: title.into(),
            detail: Some(detail),
            code: Some(code.into()),
            ..Default::default()
        },
    )
}

async fn start(ctx: &mut Ctx, follow: bool) -> Result<GenerationStart, Failure> {
    let mut request: GenerationRequestDto = ctx.json(DEFAULT_LIMIT).await?;
    let st = station(ctx).await?;
    request.from_utc = utc(request.from_utc);
    request.to_utc = utc(request.to_utc);
    if !follow {
        request.job_token = None;
    }
    let user = ctx.user()?.user_name();
    match ctx.generations.start(&st, &request, user, ctx.remote()).await {
        Ok(start) => Ok(start),
        // Plus de 62 jours, plage d'heures invalide.
        Err(CoreError::Argument(text)) => Err(error(StatusCode::BAD_REQUEST, "demande de génération invalide", Some(&text)).into()),
        Err(failure) => Err(failure.into()),
    }
}

/// Sans fuseau, une date est en UTC.
fn utc(at: DateTime) -> DateTime {
    at.with_kind(radio_contracts::DateTimeKind::Utc)
}

/// Generation suivie (contrat 1.27) : la requete rend la main tout de suite, le poste relit l'etat. Meme demande, meme jeton : la meme generation (200).
async fn start_job(mut ctx: Ctx) -> Reply {
    Ok(match start(&mut ctx, true).await? {
        GenerationStart::Refused { refusal, .. } => busy(refusal),
        GenerationStart::Job { job, existing: true } => ok(&job),
        GenerationStart::Job { job, .. } => json_reply(StatusCode::ACCEPTED, &job),
    })
}

async fn generate_now(mut ctx: Ctx) -> Reply {
    let job = match start(&mut ctx, false).await? {
        GenerationStart::Refused { refusal, .. } => return Ok(busy(refusal)),
        GenerationStart::Job { job, .. } => job,
    };
    let done = ctx.generations.wait(&job.id).await?;
    Ok(match done.state {
        GenerationJobState::Succeeded => ok(&done.report),
        _ => error(StatusCode::INTERNAL_SERVER_ERROR, "génération interrompue", done.error.as_deref()),
    })
}

async fn regenerate(ctx: Ctx) -> Reply {
    let hour = hour(&ctx)?;
    let list = list(&ctx)?;
    let st = station(&ctx).await?;
    // Une generation suivie tient la station : refus tout de suite. Sinon le verrou s'attend 5 s, moins que le delai d'un poste.
    if let Some(text) = ctx.generations.busy_text(&st) {
        return Ok(busy(text));
    }
    let wait = Some(GenerationJobs::START_LOCK_WAIT);
    match ctx.scheduling.regenerate_hour(st.id, hour, None, list, wait).await {
        Ok(report) => Ok(ok(&report)),
        Err(SchedulingError::GenerationBusy(text)) => Ok(busy(text)),
        Err(failure) => Err(failure.into()),
    }
}

const NO_AUTOLOAD: &str = "chargement automatique désactivé sur ce serveur (--no-autoload) : la playlist n'y vient pas du log";

/// « Régénérer la suite » d'une heure chargee (contrat 1.26) : apercu sans ecriture, puis confirmation. Deux droits : generer (c'est un tirage) et charger les heures (la
/// suite entre dans la playlist d'antenne). Une confirmation est toujours tracee, refus et conflit compris.
async fn regenerate_loaded(mut ctx: Ctx) -> Reply {
    let hour = floor_hour(hour(&ctx)?);
    let request: Option<LoadedHourRegenerationRequest> = ctx.optional_json(DEFAULT_LIMIT).await?;
    let request = request.unwrap_or_default();
    let st = station(&ctx).await?;
    let code = ctx.route_value("code");
    let user = ctx.user()?;
    let rights = ctx.access.for_principal(user).await?;
    if let Some(missing) = loaded_hour_regeneration::PERMISSIONS.iter().find(|p| !rights.can(p, Some(code))) {
        return Ok(permission_refusal(missing, Some(code)));
    }
    let runtime = hosted(&ctx, &st)?;
    // La confirmation tire sous le verrou de generation : une generation suivie le tient, refus tout de suite plutot qu'apres 5 s.
    let running = ctx.generations.busy_text(&st).filter(|_| request.confirmed);
    let result = match running {
        Some(text) => Err(SchedulingError::GenerationBusy(text)),
        None => run_regeneration(&ctx, &runtime, hour, &request).await,
    };
    // L'apercu n'ecrit rien et ne se trace pas.
    if request.confirmed {
        let outcome = match &result {
            Ok(done) if done.applied => format!(
                "suite de {} à {} UTC, {} tirée(s), {} remplacée(s), {} gardée(s)",
                done.from_utc.map(clock).unwrap_or_default(),
                done.until_utc.map_or_else(|| "la fin de l'heure".to_owned(), clock),
                done.added.len(),
                done.replaced.len(),
                done.kept.len()
            ),
            Ok(done) => done.refusal.clone().unwrap_or_else(|| "refusée".into()),
            Err(failure) => failure.to_string(),
        };
        let details = format!("{} : {outcome}", stamp(hour));
        let applied = result.as_ref().is_ok_and(|r| r.applied);
        ctx.audit
            .write(
                user.user_name(),
                "log.regenerate-loaded",
                Some(st.id),
                Some(&details),
                ctx.remote(),
                applied,
            )
            .await;
    }
    match result {
        Ok(result) => Ok(ok(&result)),
        Err(SchedulingError::GenerationBusy(text)) => Ok(busy(text)),
        Err(failure) => Err(failure.into()),
    }
}

fn clock(at: DateTime) -> String {
    at.naive().format("%H:%M:%S").to_string()
}

async fn run_regeneration(
    ctx: &Ctx,
    runtime: &StationRuntime,
    hour: DateTime,
    request: &LoadedHourRegenerationRequest,
) -> Result<LoadedHourRegenerationDto, SchedulingError> {
    if let Some(studio) = studio_holding(&runtime.service).await? {
        return Ok(LoadedHourRegenerationDto::refused(hour, &studio_holds_the_air(&studio)));
    }
    let Some(log) = &runtime.log else {
        return Ok(LoadedHourRegenerationDto::refused(hour, NO_AUTOLOAD));
    };
    let request = RegenerateRequest {
        confirmed: request.confirmed,
        preview_token: request.preview_token.clone(),
        requested_by: ctx.principal.as_ref().map(|p| p.user_name().to_owned()),
        requested_from: ctx.remote().map(str::to_owned),
        ..Default::default()
    };
    log.regenerate_loaded_hour(hour, request).await
}

/// « Recharger l'heure » (contrat 1.35) : apercu sans ecriture, puis confirmation, toujours tracee ; l'audit nomme les spots retires et leur campagne.
async fn reload(mut ctx: Ctx) -> Reply {
    let hour = floor_hour(hour(&ctx)?);
    let request: Option<LoadedHourReloadRequest> = ctx.optional_json(DEFAULT_LIMIT).await?;
    let request = request.unwrap_or_default();
    let st = station(&ctx).await?;
    let runtime = hosted(&ctx, &st)?;
    let before = request.confirmed.then(|| live_playlist(&ctx)).flatten().unwrap_or_default();
    let result = run_reload(&ctx, &runtime, hour, &request).await;
    if request.confirmed {
        let outcome = match &result {
            Ok(done) if done.applied => reload_text(done, &before),
            Ok(done) => done.refusal.clone().unwrap_or_else(|| "refusé".into()),
            Err(failure) => failure.to_string(),
        };
        let details: String = format!("{} : {outcome}", stamp(hour)).chars().take(4000).collect();
        let applied = result.as_ref().is_ok_and(|r| r.applied);
        ctx.audit
            .write(
                ctx.user()?.user_name(),
                "log.reload",
                Some(st.id),
                Some(&details),
                ctx.remote(),
                applied,
            )
            .await;
    }
    Ok(ok(&result?))
}

async fn run_reload(
    ctx: &Ctx,
    runtime: &StationRuntime,
    hour: DateTime,
    request: &LoadedHourReloadRequest,
) -> Result<LoadedHourReloadDto, CoreError> {
    if let Some(studio) = studio_holding(&runtime.service).await? {
        let refusal = format!(
            "l'antenne est tenue par le studio « {studio} » : sa playlist d'antenne est sur son poste, le serveur ne peut pas la recharger. Rendez l'antenne au \
             serveur, puis rechargez."
        );
        return Ok(LoadedHourReloadDto::refused(hour, &refusal));
    }
    let Some(log) = &runtime.log else {
        return Ok(LoadedHourReloadDto::refused(hour, NO_AUTOLOAD));
    };
    let request = ReloadRequest {
        confirmed: request.confirmed,
        preview_token: request.preview_token.clone(),
        keep_manual: request.keep_manual,
        requested_by: ctx.principal.as_ref().map(|p| p.user_name().to_owned()),
        requested_from: ctx.remote().map(str::to_owned),
        ..Default::default()
    };
    log.reload_loaded_hour(hour, request).await
}

fn reload_text(done: &LoadedHourReloadDto, before: &[PlaylistEntry]) -> String {
    let mut text = format!(
        "{} entré(s), {} sorti(s), {} déplacé(s), {} heure(s) imposée(s) changée(s), {} trop tardif(s), {} gardé(s)",
        done.added.len(),
        done.removed.len(),
        done.moved.len(),
        done.retimed.len(),
        done.too_late.len(),
        done.kept.len()
    );
    let gone: Vec<String> = done
        .removed
        .iter()
        .map(|line| match before.iter().find(|e| Some(e.id) == line.playlist_entry_id) {
            Some(entry) => air_audit::line(entry),
            None => format!("« {} »", media_delete_rules::label(Some(&line.artist), Some(&line.title))),
        })
        .collect();
    if !gone.is_empty() {
        text += &format!(" ; sortis : {}", gone.join(", "));
    }
    if let Some(message) = done.message.as_deref().filter(|m| !m.is_empty()) {
        text += &format!(" ; {message}");
    }
    text
}

async fn export(ctx: Ctx) -> Reply {
    let hour = hour(&ctx)?;
    let list = list(&ctx)?;
    let st = station(&ctx).await?;
    let format = ctx.query.first("format").unwrap_or("xml");
    match ctx.scheduling.export_hour(st.id, hour, format, list).await {
        Ok(content) => Ok(with_type(
            StatusCode::OK,
            if format.eq_ignore_ascii_case("m3u") {
                "audio/x-mpegurl; charset=utf-8"
            } else {
                "application/xml; charset=utf-8"
            },
            content,
        )),
        Err(CoreError::Argument(text)) => Ok(error(StatusCode::NOT_FOUND, "heure introuvable", Some(&text))),
        Err(failure) => Err(failure.into()),
    }
}

async fn import(mut ctx: Ctx) -> Reply {
    let hour = hour(&ctx)?;
    let list = list(&ctx)?;
    let st = station(&ctx).await?;
    let content = body_text(&mut ctx).await?;
    let user = ctx.user()?.user_name();
    let result = ctx
        .scheduling
        .import_hour(
            st.id,
            hour,
            &content,
            list,
            Author {
                by: Some(user),
                from: None,
            },
        )
        .await;
    match result {
        Ok(dto) => {
            let details = format!("liste {list} {} : {} ligne(s)", stamp(hour), dto.entries.len());
            ctx.audit.log(user, "log.import", Some(st.id), Some(&details), ctx.remote()).await;
            Ok(ok(&dto))
        }
        Err(failure) => match CoreError::from(failure) {
            CoreError::Argument(text) => Ok(error(StatusCode::BAD_REQUEST, "import refusé", Some(&text))),
            CoreError::InvalidOperation(text) => Ok(error(StatusCode::CONFLICT, "heure verrouillée", Some(&text))),
            failure => Err(failure.into()),
        },
    }
}

async fn replace(mut ctx: Ctx) -> Reply {
    let id = id(&ctx, "id")?;
    let req: Option<ReplaceRequest> = ctx.optional_json(DEFAULT_LIMIT).await?;
    let st = station(&ctx).await?;
    let media = req.and_then(|r| r.media_item_id);
    let hour = ctx
        .scheduling
        .replace_entry(st.id, id, media, None, author(&ctx)?, Some(&loaded_edit(&ctx)))
        .await?;
    Ok(ok(&hour))
}

async fn insert(mut ctx: Ctx) -> Reply {
    let hour = hour(&ctx)?;
    let list = list(&ctx)?;
    let req: InsertRequest = ctx.json(DEFAULT_LIMIT).await?;
    let st = station(&ctx).await?;
    let edit = loaded_edit(&ctx);
    let hour = ctx
        .scheduling
        .insert_entry(st.id, hour, req.position, req.media_item_id, list, author(&ctx)?, Some(&edit))
        .await?;
    Ok(ok(&hour))
}

/// Trace d'une edition d'heure ou d'ecran, refus compris.
async fn trace(ctx: &Ctx, st: &Station, action: &str, details: String, done: bool) -> Result<(), Failure> {
    let user = ctx.user()?.user_name();
    ctx.audit.write(user, action, Some(st.id), Some(&details), ctx.remote(), done).await;
    Ok(())
}

/// Un refus ecrit de la programmation ; une panne ne se trace pas dans l'audit.
fn is_refusal(failure: &SchedulingError) -> bool {
    !matches!(failure, SchedulingError::Core(CoreError::Io(_) | CoreError::Db(_)))
        || matches!(failure, SchedulingError::Core(CoreError::Db(DbError::InvalidOperation(_))))
}

/// 400, 404 avec son titre, 409 ; le poste distingue un deplacement qui couperait un titre.
fn refusal(failure: SchedulingError, missing: &str) -> Failure {
    match failure {
        SchedulingError::ScreenMoveCut(text) => coded("choix demandé", text, api_error_codes::SCREEN_MOVE_CUT).into(),
        SchedulingError::Core(CoreError::NotFound(text)) => error(StatusCode::NOT_FOUND, missing, Some(&text)).into(),
        failure => ApiError::from(failure).into(),
    }
}

/// Heure libre (contrat 1.29) : une heure planifiee de la liste principale passe en entier, la suivante reprend calee sur l'heure a sa fin. Deja chargee (contrat 1.31), la
/// station qui tient la playlist applique la regle a ses lignes en attente, tant qu'elle n'a pas commence.
async fn set_free(mut ctx: Ctx) -> Reply {
    const ACTION: &str = "log.hour.free";
    let hour = floor_hour(hour(&ctx)?);
    let req: FreeHourRequest = ctx.json(DEFAULT_LIMIT).await?;
    let st = station(&ctx).await?;
    let what = if req.is_free { "heure libre" } else { "heure ordinaire" };
    let at = stamp(hour);
    let result = ctx
        .scheduling
        .set_hour_free(st.id, hour, req.is_free, DateTime::utc_now(), author(&ctx)?)
        .await;
    let failure = match result {
        Ok(dto) => {
            trace(&ctx, &st, ACTION, format!("{at} : {what}"), true).await?;
            return Ok(ok(&dto));
        }
        Err(failure) => failure,
    };
    let runtime = ctx.context.hosting.get(ctx.route_value("code"));
    if let (SchedulingError::LoadedHourFree(_), Some(log)) = (&failure, runtime.as_ref().and_then(|r| r.log.as_ref())) {
        let author = author(&ctx)?;
        let done = log.set_loaded_hour_free(hour, req.is_free, author.by, author.from).await?;
        if !done.ok {
            let why = done.refusal.unwrap_or_else(|| "refusé".into());
            trace(&ctx, &st, ACTION, format!("{at} (chargée) : {what} refusée : {why}"), false).await?;
            let mut rest = why.chars();
            let first: String = rest.next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
            let detail = first + rest.as_str();
            return Ok(error(StatusCode::CONFLICT, "opération refusée", Some(&detail)));
        }
        let details = format!(
            "{at} (chargée) : {what}, {} heure(s) imposée(s) retirée(s) dans la playlist",
            done.retimed
        );
        trace(&ctx, &st, ACTION, details, true).await?;
        return Ok(match ctx.scheduling.hour(st.id, hour, LogListDto::MAIN_ID).await? {
            Some(dto) => ok(&dto),
            None => empty(StatusCode::OK),
        });
    }
    if is_refusal(&failure) {
        trace(&ctx, &st, ACTION, format!("{at} : {what} refusée : {failure}"), false).await?;
    }
    Err(failure.into())
}

/// Retirer un ecran d'une heure planifiee (contrat 1.29) : son heure est videe dans sa liste, ses copies quittent l'heure principale, rendue a jour.
async fn remove_screen(ctx: Ctx) -> Reply {
    const ACTION: &str = "log.screen.remove";
    let hour = floor_hour(hour(&ctx)?);
    let list: i32 = id(&ctx, "id")?;
    let st = station(&ctx).await?;
    let at = stamp(hour);
    let result = ctx
        .scheduling
        .remove_screen_from_hour(st.id, hour, list, DateTime::utc_now(), author(&ctx)?)
        .await;
    match result {
        Ok(done) => {
            let lines = match done.removed.len() {
                0 => "déjà vide".to_owned(),
                n => {
                    let names: Vec<String> = done.removed.iter().map(|r| format!("« {r} »")).collect();
                    format!("{n} ligne(s) retirée(s) : {}", names.join(", "))
                }
            };
            let details = format!("{at} : écran « {} » (liste {list}), {lines}", done.screen_name);
            trace(&ctx, &st, ACTION, details, true).await?;
            Ok(ok(&done.hour))
        }
        Err(failure) => {
            if is_refusal(&failure) {
                trace(&ctx, &st, ACTION, format!("{at} : liste {list} refusé : {failure}"), false).await?;
            }
            Err(failure.into())
        }
    }
}

/// Retirer une ligne d'un ecran integre depuis l'heure principale (contrat 1.34) : ecran et heure ecrits d'un seul tenant.
async fn remove_screen_line(ctx: Ctx) -> Reply {
    const ACTION: &str = "log.screen.line.remove";
    let hour = floor_hour(hour(&ctx)?);
    let list: i32 = id(&ctx, "listId")?;
    let entry: i64 = id(&ctx, "entryId")?;
    let st = station(&ctx).await?;
    let at = stamp(hour);
    let result = ctx
        .scheduling
        .remove_screen_line_from_hour(st.id, hour, list, entry, DateTime::utc_now(), author(&ctx)?)
        .await;
    match result {
        Ok(done) => {
            let details = format!(
                "{at} : « {} »{} retiré de l'écran « {} » (liste {list}){}",
                done.removed,
                done.campaign.as_ref().map(|c| format!(" (campagne « {c} »)")).unwrap_or_default(),
                done.screen_name,
                if done.screen_emptied {
                    ", écran vide : retiré de l'heure"
                } else {
                    ""
                }
            );
            trace(&ctx, &st, ACTION, details, true).await?;
            Ok(ok(&done.hour))
        }
        Err(failure) => {
            if is_refusal(&failure) {
                let details = format!("{at} : liste {list}, ligne {entry} refusé : {failure}");
                trace(&ctx, &st, ACTION, details, false).await?;
            }
            Err(refusal(failure, "ligne introuvable"))
        }
    }
}

/// Deplacer un ecran integre entier dans son heure (contrat 1.34) : son heure fixe reste au meme instant.
async fn move_screen(mut ctx: Ctx) -> Reply {
    const ACTION: &str = "log.screen.move";
    let hour = floor_hour(hour(&ctx)?);
    let list: i32 = id(&ctx, "listId")?;
    let req: ScreenMoveRequest = ctx.json(DEFAULT_LIMIT).await?;
    let st = station(&ctx).await?;
    let at = stamp(hour);
    let now = DateTime::utc_now();
    let result = ctx
        .scheduling
        .move_screen_in_hour(
            st.id,
            hour,
            list,
            req.position,
            req.expected_version,
            now,
            author(&ctx)?,
            req.timing,
        )
        .await;
    match result {
        Ok(dto) => {
            let first = dto.entries.iter().find(|e| e.screen_list_id == Some(list));
            let details = format!(
                "{at} : écran « {} » (liste {list}) déplacé en position {}",
                first.and_then(|e| e.screen_name.as_deref()).unwrap_or_default(),
                first.map_or(0, |e| e.position + 1)
            );
            trace(&ctx, &st, ACTION, details, true).await?;
            Ok(ok(&dto))
        }
        Err(failure) => {
            if is_refusal(&failure) {
                trace(&ctx, &st, ACTION, format!("{at} : liste {list} refusé : {failure}"), false).await?;
            }
            Err(refusal(failure, "écran introuvable"))
        }
    }
}

async fn preview_screen_move(mut ctx: Ctx) -> Reply {
    let hour = floor_hour(hour(&ctx)?);
    let list: i32 = id(&ctx, "listId")?;
    let req: ScreenMoveRequest = ctx.json(DEFAULT_LIMIT).await?;
    let st = station(&ctx).await?;
    let preview = ctx
        .scheduling
        .preview_screen_move(st.id, hour, list, req.position, DateTime::utc_now())
        .await;
    Ok(ok(&preview.map_err(|e| refusal(e.into(), "écran introuvable"))?))
}

/// Retrait groupe (contrat 1.32) : une ecriture par heure touchee, chaque ligne jugee seule ; 200 avec les retirees et les gardees.
async fn remove_entries(mut ctx: Ctx) -> Reply {
    const ACTION: &str = "log.entries.remove";
    let req: Option<LogEntriesRemovalRequest> = ctx.optional_json(DEFAULT_LIMIT).await?;
    let ids = req.map(|r| r.entry_ids).unwrap_or_default();
    let st = station(&ctx).await?;
    match ctx.scheduling.remove_entries(st.id, &ids, DateTime::utc_now(), author(&ctx)?).await {
        Ok(done) => {
            trace(&ctx, &st, ACTION, bulk_removal_text(&done), !done.removed.is_empty()).await?;
            Ok(ok(&done))
        }
        Err(failure) => {
            // Le service classe les pannes heure par heure ; ici seulement une panne avant toute ecriture.
            let details = match &failure {
                CoreError::Argument(text) => format!("refusé : {text}"),
                failure => format!("échec avant toute écriture : {failure}"),
            };
            trace(&ctx, &st, ACTION, details, false).await?;
            Err(failure.into())
        }
    }
}

/// Les lignes retirees par heure, puis les gardees avec leur raison.
fn bulk_removal_text(done: &LogEntriesRemovalDto) -> String {
    let name = |line: &LogEntryRemovalLineDto| match line.title.is_empty() && line.artist.is_empty() {
        true => format!("« ligne n° {} »", line.entry_id),
        false => format!("« {} »", media_delete_rules::label(Some(&line.artist), Some(&line.title))),
    };
    let mut parts = vec![format!("{} retirée(s), {} gardée(s)", done.removed.len(), done.kept.len())];
    if !done.removed.is_empty() {
        let mut hours: indexmap::IndexMap<Option<DateTime>, Vec<String>> = indexmap::IndexMap::new();
        for line in &done.removed {
            hours.entry(line.hour_start_utc).or_default().push(name(line));
        }
        let hours: Vec<String> = hours
            .into_iter()
            .map(|(hour, names)| format!("{} {}", hour.map(stamp).unwrap_or_default(), names.join(", ")))
            .collect();
        parts.push(format!("retirées : {}", hours.join(" ; ")));
    }
    if !done.kept.is_empty() {
        let kept: Vec<String> = done
            .kept
            .iter()
            .map(|l| format!("{} ({})", name(l), l.reason.as_deref().unwrap_or_default()))
            .collect();
        parts.push(format!("gardées : {}", kept.join(", ")));
    }
    parts.join(" · ")
}
