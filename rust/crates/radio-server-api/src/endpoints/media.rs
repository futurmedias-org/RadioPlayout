//! Mediatheque d'une station : recherche, arbre, fiches, categories, dossiers, ajout et suppression.
//!
//! Un element n'est connu que par son numero (`/api/media/{id}`) : son droit se verifie sur sa station, une fois lu ([`item`]).

use std::path::Path;
use std::sync::Arc;

use axum::http::StatusCode;
use futures_util::TryStreamExt;
use radio_automation::PlaylistEntry;
use radio_contracts::{
    CategoryCreateRequest, CategoryDto, DateTime, HookDto, ItemKind, ManualCuesDto, MediaCategoryMembershipRequest, MediaDeleteRequest,
    MediaMoveRequest, MediaMoveUndoDto, MediaQueryDto, MediaSearchRequest, MediaUpdateRequest, MediaUploadRequest, SyncVersionsDto,
    VirtualFolderCreateRequest, VirtualFolderMoveRequest, perm,
};
use radio_server_core::{CoreError, DeletedItemsScheduler, DeletionAuthor, LivePlaylist, LivePlaylistEntry, MediaDeletionService};
use radio_server_data::{Category, MediaItem, Station, VirtualFolder, media_search, params, sync_versions};
use tokio_util::io::StreamReader;

use super::{bad_request, flag, id, known, number, station};
use crate::error::ApiError;
use crate::http::body::DEFAULT_LIMIT;
use crate::http::files::{FileReply, Source, serve};
use crate::http::{Ctx, Failure, Reply, Response, Routes, empty, error, error_response, ok};
use crate::security::{RouteDecision, permission_refusal};

/// Un FLAC ou un WAV d'emission.
const UPLOAD_LIMIT: u64 = 4 * 1024 * 1024 * 1024;

pub(super) fn map(routes: &mut Routes) {
    let see = RouteDecision::OnStation(&[perm::MEDIATHEQUE_VOIR]);
    let sort = RouteDecision::OnStation(&[perm::MEDIATHEQUE_CLASSER]);
    let remove = RouteDecision::OnStation(&[perm::MEDIATHEQUE_SUPPRIMER]);
    routes.get("/api/stations/{code}/media/search", see, search);
    routes.get("/api/stations/{code}/media/tree", see, async |ctx: Ctx| {
        let st = station(&ctx).await?;
        Ok(ok(&ctx.library.tree(st.id).await?))
    });
    routes.get("/api/stations/{code}/media/page", see, page);
    routes.get("/api/stations/{code}/categories", see, categories);
    routes.post("/api/stations/{code}/categories", sort, create_category).run_to_end();
    routes
        .delete("/api/stations/{code}/categories/{id:int}", sort, delete_category)
        .run_to_end();
    routes.get("/api/stations/{code}/sync", RouteDecision::OnStation(&[]), sync);
    routes
        .post(
            "/api/stations/{code}/media/upload",
            RouteDecision::OnStation(&[perm::MEDIATHEQUE_AJOUTER]),
            upload,
        )
        .run_to_end();
    routes
        .delete("/api/stations/{code}/media/{id:long}", remove, async |ctx: Ctx| {
            on_air(ctx, false).await
        })
        .run_to_end();
    routes
        .post("/api/stations/{code}/media/{id:long}/restore", remove, async |ctx: Ctx| {
            on_air(ctx, true).await
        })
        .run_to_end();
    routes.post("/api/stations/{code}/media/delete", remove, delete).run_to_end();
    routes.post("/api/stations/{code}/media/move", sort, move_items).run_to_end();
    routes.post("/api/stations/{code}/media/move/undo", sort, undo_move).run_to_end();
    routes.post("/api/stations/{code}/media/categories", sort, membership).run_to_end();
    routes.post("/api/stations/{code}/media/folders", sort, create_folder).run_to_end();
    routes
        .post("/api/stations/{code}/media/folders/{id:int}/move", sort, move_folder)
        .run_to_end();
    routes
        .delete("/api/stations/{code}/media/folders/{id:int}", sort, delete_folder)
        .run_to_end();

    let see = RouteDecision::OnAnyStation(&[perm::MEDIATHEQUE_VOIR]);
    routes.get("/api/media/{id:long}", see, async |ctx: Ctx| {
        let (item, _) = item(&ctx, perm::MEDIATHEQUE_VOIR).await?;
        let mut db = ctx.context.db.context();
        let found = media_search::with_secondary(&mut db, vec![media_search::to_dto(&item)]).await?;
        Ok(found.first().map_or_else(unknown, ok))
    });
    routes.get("/api/media/{id:long}/detail", see, async |ctx: Ctx| {
        let (item, _) = item(&ctx, perm::MEDIATHEQUE_VOIR).await?;
        Ok(ctx.library.detail(item.id).await?.as_ref().map_or_else(unknown, ok))
    });
    routes.get("/api/media/{id:long}/history", see, async |ctx: Ctx| {
        let take = number(&ctx, "take")?.unwrap_or(50);
        let (item, _) = item(&ctx, perm::MEDIATHEQUE_VOIR).await?;
        Ok(ctx.library.history(item.id, take).await?.as_ref().map_or_else(unknown, ok))
    });
    routes
        .put(
            "/api/media/{id:long}",
            RouteDecision::OnAnyStation(&[perm::MEDIATHEQUE_MODIFIER]),
            update,
        )
        .run_to_end();
    routes.get(
        "/api/media/{id:long}/file",
        RouteDecision::OnAnyStation(&[perm::MEDIATHEQUE_ECOUTER]),
        file,
    );
    routes.get("/api/media/{id:long}/cues", see, async |ctx: Ctx| {
        let (item, _) = item(&ctx, perm::MEDIATHEQUE_VOIR).await?;
        Ok(ctx.cues.get(item.id).await?.as_ref().map_or_else(unknown, ok))
    });
    routes.get("/api/media/{id:long}/hook", see, hook);
    routes
        .put(
            "/api/media/{id:long}/cues",
            RouteDecision::OnAnyStation(&[perm::MEDIATHEQUE_MARQUEURS]),
            save_cues,
        )
        .run_to_end();
}

fn unknown() -> Response {
    error(StatusCode::NOT_FOUND, "élément inconnu", None)
}

/// La fiche de l'adresse et le code de sa station ; 404 si elle est inconnue, 403 sans le droit sur sa station.
async fn item(ctx: &Ctx, permission: &str) -> Result<(MediaItem, String), Failure> {
    let id: i64 = id(ctx, "id")?;
    let mut db = ctx.context.db.context();
    let item = db.query::<MediaItem>().filter("`Id` = ?", params![id]).first().await?;
    let Some(item) = item else {
        return Err(error(StatusCode::NOT_FOUND, "élément inconnu", Some(&id.to_string())).into());
    };
    let owner = db.query::<Station>().filter("`Id` = ?", params![item.station_id]).first().await?;
    let code = owner.map(|s| s.code).unwrap_or_default();
    match ctx.access.is_allowed(ctx.user()?, permission, Some(&code)).await? {
        true => Ok((item, code)),
        false => Err(permission_refusal(permission, Some(&code)).into()),
    }
}

fn label(item: &MediaItem) -> String {
    format!("{} – {}", item.artist, item.title)
}

/// Nature demandee ; un nom inconnu ne filtre rien.
fn kind(ctx: &Ctx) -> Option<ItemKind> {
    known(ctx.query.first("kind"), ItemKind::parse)
}

async fn search(ctx: Ctx) -> Reply {
    let take: Option<i32> = number(&ctx, "take")?;
    let st = station(&ctx).await?;
    let request = MediaSearchRequest {
        station_id: st.id,
        text: ctx.query.first("q").map(str::to_owned),
        kind: kind(&ctx),
        take: take.unwrap_or(50).clamp(1, 500),
        ..Default::default()
    };
    let mut db = ctx.context.db.context();
    let found = media_search::run(&mut db, &request).await?;
    let items = found.iter().map(media_search::to_dto).collect();
    Ok(ok(&media_search::with_secondary(&mut db, items).await?))
}

async fn page(ctx: Ctx) -> Reply {
    let text = |name| ctx.query.first(name).map(str::to_owned);
    let query = MediaQueryDto {
        text: text("q"),
        kind: kind(&ctx),
        category_id: number(&ctx, "category")?,
        folder_id: number(&ctx, "folder")?,
        filter: text("filter"),
        order_by: text("orderBy"),
        descending: flag(&ctx, "desc")?.unwrap_or(false),
        skip: number(&ctx, "skip")?.unwrap_or(0),
        take: number(&ctx, "take")?.unwrap_or(200),
        include_secondary: flag(&ctx, "secondary")?.unwrap_or(false),
    };
    let st = station(&ctx).await?;
    Ok(ok(&ctx.library.page(st.id, &query).await?))
}

async fn categories(ctx: Ctx) -> Reply {
    let st = station(&ctx).await?;
    let mut db = ctx.context.db.context();
    let list = db
        .query::<Category>()
        .filter("`StationId` = ?", params![st.id])
        .order_by("`SortOrder`, `Name`")
        .to_list()
        .await?;
    // Contrat 1.25 : ce qui empeche de supprimer chaque categorie (vide : elle peut partir), pour que le poste grise son bouton.
    let mut blockers = ctx.media_admin.category_delete_blockers(st.id).await?;
    let list: Vec<CategoryDto> = list
        .into_iter()
        .map(|c| CategoryDto {
            id: c.id,
            station_id: c.station_id,
            delete_blockers: Some(blockers.remove(&c.id).unwrap_or_default()),
            code: c.code,
            name: c.name,
            kind: c.kind,
            color: c.color,
            parent_id: c.parent_id,
        })
        .collect();
    Ok(ok(&list))
}

fn category(station_id: i32, c: radio_server_core::administration::CategoryInfo) -> CategoryDto {
    CategoryDto {
        id: c.id,
        station_id,
        code: c.code,
        name: c.name,
        kind: c.kind,
        color: c.color,
        parent_id: c.parent_id,
        delete_blockers: None,
    }
}

async fn create_category(mut ctx: Ctx) -> Reply {
    let req: CategoryCreateRequest = ctx.json(DEFAULT_LIMIT).await?;
    let st = station(&ctx).await?;
    let made = ctx
        .media_admin
        .create_category(st.id, &req.code, req.name.as_deref(), req.kind, req.color.as_deref())
        .await;
    let details = format!(
        "{} « {} » ({}) par l'API",
        req.code,
        req.name.as_deref().unwrap_or(&req.code),
        req.kind
    );
    finish(&ctx, "category.create", st.id, &details, made.map(|c| category(st.id, c))).await
}

/// Trace le geste, refus compris, puis rend son resultat. Une panne ne se trace pas : elle va au journal.
async fn finish<T: serde::Serialize>(ctx: &Ctx, action: &str, station_id: i32, details: &str, result: Result<T, CoreError>) -> Reply {
    if !matches!(result, Err(CoreError::Io(_) | CoreError::Db(_))) || refused(&result) {
        ctx.audit
            .write(
                ctx.user()?.user_name(),
                action,
                Some(station_id),
                Some(details),
                ctx.remote(),
                result.is_ok(),
            )
            .await;
    }
    Ok(ok(&result?))
}

/// Un refus ecrit (400, 409), et non une panne.
pub(super) fn refused<T>(result: &Result<T, CoreError>) -> bool {
    use radio_server_data::DbError;
    matches!(
        result,
        Err(CoreError::Argument(_) | CoreError::Format(_) | CoreError::InvalidOperation(_) | CoreError::NotFound(_))
            | Err(CoreError::Db(DbError::InvalidOperation(_) | DbError::ReadOnly(_)))
    )
}

async fn delete_category(ctx: Ctx) -> Reply {
    let id: i32 = id(&ctx, "id")?;
    let st = station(&ctx).await?;
    let code = ctx.route_value("code");
    let unknown = || {
        error(
            StatusCode::NOT_FOUND,
            "catégorie inconnue",
            Some(&format!("n° {id} n'est pas une catégorie de {code}")),
        )
    };
    let all = ctx.media_admin.categories(st.id).await?;
    let Some(found) = all.into_iter().find(|c| c.id == id) else {
        return Ok(unknown());
    };
    let details = format!("{} « {} » par l'API", found.code, found.name);
    let result = ctx.media_admin.delete_category(st.id, id).await;
    let (reply, done) = match result {
        Ok(true) => {
            let dto = CategoryDto {
                delete_blockers: Some(Vec::new()),
                ..category(st.id, found)
            };
            (ok(&dto), true)
        }
        Ok(false) => (unknown(), false),
        Err(failure @ (CoreError::Io(_) | CoreError::Db(_))) => return Err(failure.into()),
        Err(failure) => (error_response(&ApiError::from(failure)), false),
    };
    ctx.audit
        .write(
            ctx.user()?.user_name(),
            "category.delete",
            Some(st.id),
            Some(&details),
            ctx.remote(),
            done,
        )
        .await;
    Ok(reply)
}

/// Contrat 1.14 (ADR-0048) : versions de synchronisation de la station, tous les domaines ; secours du poste quand le WebSocket est coupe.
async fn sync(ctx: Ctx) -> Reply {
    let st = station(&ctx).await?;
    let mut db = ctx.context.db.context();
    match sync_versions::read(&mut db, st.id).await {
        Ok(versions) => Ok(ok(&SyncVersionsDto {
            station_id: st.id,
            station_code: st.code,
            versions,
            full: true,
            at_utc: DateTime::utc_now(),
        })),
        Err(failure) => Ok(error(
            StatusCode::SERVICE_UNAVAILABLE,
            "versions de synchronisation indisponibles",
            Some(&format!("lancez « radio-server migrate » (table SyncVersions) : {failure}")),
        )),
    }
}

/// Le corps est le fichier brut. Le poste qui raccroche fait echouer la lecture : le fichier partiel est efface par le service.
async fn upload(mut ctx: Ctx) -> Reply {
    let request = MediaUploadRequest {
        category_id: number(&ctx, "categoryId")?.ok_or_else(bad_request)?,
        file_name: ctx.query.first("fileName").ok_or_else(bad_request)?.to_owned(),
        length: number(&ctx, "length")?.unwrap_or(0),
        keep_file_tags: flag(&ctx, "keepFileTags")?.unwrap_or(true),
        title: ctx.query.first("title").map(str::to_owned),
        artist: ctx.query.first("artist").map(str::to_owned),
    };
    let st = station(&ctx).await?;
    let announced = ctx.header("content-length").and_then(|v| v.parse::<u64>().ok());
    if announced.is_some_and(|n| n > UPLOAD_LIMIT) {
        return Ok(empty(StatusCode::PAYLOAD_TOO_LARGE));
    }
    let body = StreamReader::new(ctx.take_body().into_data_stream().map_err(std::io::Error::other));
    // Un octet de trop fait echouer la verification de la taille annoncee, jamais un disque plein.
    let body = tokio::io::AsyncReadExt::take(body, UPLOAD_LIMIT + 1);
    let user = ctx.user()?.user_name();
    let done = ctx.uploads.upload(st.id, &request, body, user).await;
    match &done {
        Ok(dto) => {
            let details = format!(
                "#{} {} – {} ({}) {}{}",
                dto.item.id,
                dto.item.artist,
                dto.item.title,
                if dto.created { "créé" } else { "existant" },
                dto.stored_path,
                dto.warning.as_ref().map(|w| format!(" : {w}")).unwrap_or_default()
            );
            ctx.audit.log(user, "media.upload", Some(st.id), Some(&details), ctx.remote()).await;
        }
        Err(_) if refused(&done) => {
            let details = format!("{} ({} octets) refusé", request.file_name, request.length);
            ctx.audit
                .refused(user, "media.upload", Some(st.id), Some(&details), ctx.remote())
                .await;
        }
        Err(_) => {}
    }
    Ok(ok(&done?))
}

/// Ancienne corbeille (ADR-0035), gardee pour les postes de moins de 1.24 : la fiche passe hors diffusion ou y revient, le fichier reste.
async fn on_air(ctx: Ctx, restore: bool) -> Reply {
    let id: i64 = id(&ctx, "id")?;
    let st = station(&ctx).await?;
    let (item, _) = item(&ctx, perm::MEDIATHEQUE_SUPPRIMER).await?;
    if item.station_id != st.id {
        let detail = format!("#{id} n'appartient pas à {}", ctx.route_value("code"));
        return Ok(error(StatusCode::NOT_FOUND, "élément inconnu", Some(&detail)));
    }
    let (action, done, what) = if restore {
        ("media.restore", ctx.library.restore(id).await?, "remis en diffusion".to_owned())
    } else {
        let contract = ctx.header("x-radio-contract").unwrap_or("?");
        (
            "media.trash",
            ctx.library.trash(id).await?,
            format!("mis hors diffusion, fichier gardé (poste de contrat {contract})"),
        )
    };
    ctx.audit
        .write(
            ctx.user()?.user_name(),
            action,
            Some(st.id),
            Some(&format!("#{id} {} : {what}", label(&item))),
            ctx.remote(),
            done,
        )
        .await;
    Ok(ok(&done))
}

/// La playlist d'antenne de ce processus ; `None` si la station n'y est pas, ou n'a pas encore charge la sienne : la base fait foi.
pub(super) fn live_playlist(ctx: &Ctx) -> Option<Vec<PlaylistEntry>> {
    let runtime = ctx.context.hosting.get(ctx.route_value("code"))?;
    Some(runtime.service.store().playlist().snapshot())
}

/// Suppression definitive (contrat 1.24) : apercu sans ecriture, puis la demande confirmee supprime fiches et fichiers. L'audit, une ligne par element, est ecrit par le
/// service dans la meme transaction.
async fn delete(mut ctx: Ctx) -> Reply {
    let req: MediaDeleteRequest = ctx.json(DEFAULT_LIMIT).await?;
    let st = station(&ctx).await?;
    let scheduler: Arc<dyn DeletedItemsScheduler> = ctx.scheduling.clone();
    let hosting = ctx.context.hosting.clone();
    let code = ctx.route_value("code").to_owned();
    let live: LivePlaylist = Arc::new(move || {
        let runtime = hosting.get(&code)?;
        let entries = runtime.service.store().playlist().snapshot();
        Some(entries.iter().map(live_entry).collect())
    });
    let author = DeletionAuthor {
        user: ctx.user()?.user_name().to_owned(),
        remote: ctx.remote().map(str::to_owned),
        from: ctx.remote().map(str::to_owned),
    };
    let roots = [ctx.context.voice_track_root.clone()];
    let service = MediaDeletionService::new(&ctx.context.db, scheduler, roots, Some(live));
    Ok(ok(&service.delete(st.id, &req, &author).await?))
}

fn live_entry(entry: &PlaylistEntry) -> LivePlaylistEntry {
    LivePlaylistEntry {
        media_item_id: entry.media_item_id,
        overlay_media_item_id: entry.overlay.as_ref().and_then(|o| o.media_item_id),
        status: entry.status.value(),
    }
}

/// « #1,2,3 » des vingt premiers elements d'une demande groupee.
fn numbers(ids: &[i64]) -> String {
    let shown: Vec<String> = ids.iter().take(20).map(i64::to_string).collect();
    format!("#{}{}", shown.join(","), if ids.len() > 20 { ",…" } else { "" })
}

async fn move_items(mut ctx: Ctx) -> Reply {
    let req: MediaMoveRequest = ctx.json(DEFAULT_LIMIT).await?;
    let st = station(&ctx).await?;
    let result = ctx.library.move_items(st.id, &req).await;
    let outcome = match &result {
        // Question a poser : rien d'ecrit.
        Ok(done) if !done.applied => return Ok(ok(done)),
        Ok(done) => format!(
            "{} déplacés, {} déjà en place, {} inconnus",
            done.moved, done.unchanged, done.ignored
        ),
        Err(_) => "refusé".to_owned(),
    };
    let target: Vec<String> = [
        req.category_id.map(|c| format!("catégorie n° {c}")),
        req.folder_id.map(|f| format!("dossier n° {f}")),
        req.from_folder_id.map(|o| format!("hors du dossier n° {o}")),
    ]
    .into_iter()
    .flatten()
    .collect();
    let details = format!(
        "{} éléments vers {} : {outcome} ({})",
        req.ids.len(),
        target.join(", "),
        numbers(&req.ids)
    );
    finish(&ctx, "media.move", st.id, &details, result).await
}

async fn undo_move(mut ctx: Ctx) -> Reply {
    let undo: MediaMoveUndoDto = ctx.json(DEFAULT_LIMIT).await?;
    let st = station(&ctx).await?;
    let result = ctx.library.undo_move(st.id, &undo).await;
    let count = undo.categories.iter().map(|g| g.ids.len()).sum::<usize>() + undo.folder_added.len() + undo.folder_removed.len();
    finish(&ctx, "media.move.undo", st.id, &format!("{count} classements remis"), result).await
}

/// Categories secondaires (contrat 1.33) : ajouter aussi a une categorie ou en retirer, sans deplacer.
async fn membership(mut ctx: Ctx) -> Reply {
    let req: MediaCategoryMembershipRequest = ctx.json(DEFAULT_LIMIT).await?;
    let st = station(&ctx).await?;
    let result = ctx.library.set_secondary_category(st.id, &req).await;
    let (what, gesture) = if req.remove {
        ("retirés de", "retirés")
    } else {
        ("ajoutés aussi à", "ajoutés")
    };
    let outcome = match &result {
        Ok(done) => format!(
            "{} {gesture}, {} inchangés, {} refusés, {} inconnus",
            done.changed,
            done.unchanged,
            done.refused.len(),
            done.ignored
        ),
        Err(_) => "refusé".to_owned(),
    };
    let details = format!(
        "{} éléments {what} la catégorie n° {} : {outcome} ({})",
        req.ids.len(),
        req.category_id,
        numbers(&req.ids)
    );
    finish(&ctx, "media.categories", st.id, &details, result).await
}

async fn create_folder(mut ctx: Ctx) -> Reply {
    let req: VirtualFolderCreateRequest = ctx.json(DEFAULT_LIMIT).await?;
    let st = station(&ctx).await?;
    let result = ctx.media_admin.create_folder(st.id, Some(&req.name), req.parent_id).await;
    finish(&ctx, "folder.create", st.id, &format!("« {} »", req.name), result).await
}

/// Contrat 1.36 : changer le parent d'un dossier ; un dossier inconnu repond 404 ecrit (une route absente, elle, n'a pas de corps).
async fn move_folder(mut ctx: Ctx) -> Reply {
    let id: i32 = id(&ctx, "id")?;
    let req: VirtualFolderMoveRequest = ctx.json(DEFAULT_LIMIT).await?;
    let st = station(&ctx).await?;
    let mut db = ctx.context.db.context();
    let before = db
        .query::<VirtualFolder>()
        .filter("`Id` = ? AND `StationId` = ?", params![id, st.id])
        .first()
        .await?
        .map(|f| f.path);
    drop(db);
    let result = ctx.media_admin.move_folder(st.id, id, req.parent_id, req.confirmed).await;
    if let Ok(Some(done)) = &result
        && !done.applied
    {
        // Une question posee n'ecrit rien : pas d'audit.
        return Ok(ok(done));
    }
    let place = match req.parent_id {
        Some(parent) => format!("dans le dossier n° {parent}"),
        None => "à la racine".to_owned(),
    };
    let moved = result.as_ref().ok().and_then(|r| r.as_ref()?.folder.as_ref());
    let details = format!(
        "dossier n° {id} {}{place}{}",
        before.map(|b| format!("« {b} » ")).unwrap_or_default(),
        moved.map(|f| format!(" : « {} »", f.path)).unwrap_or_default()
    );
    match result {
        Ok(None) => {
            ctx.audit
                .refused(ctx.user()?.user_name(), "folder.move", Some(st.id), Some(&details), ctx.remote())
                .await;
            let detail = format!("Dossier n° {id} inconnu pour cette station.");
            Ok(error(StatusCode::NOT_FOUND, "dossier inconnu", Some(&detail)))
        }
        result => finish(&ctx, "folder.move", st.id, &details, result).await,
    }
}

async fn delete_folder(ctx: Ctx) -> Reply {
    let id: i32 = id(&ctx, "id")?;
    let st = station(&ctx).await?;
    let result = ctx.media_admin.delete_folder(st.id, id).await;
    finish(&ctx, "folder.delete", st.id, &format!("dossier n° {id}"), result).await
}

async fn update(mut ctx: Ctx) -> Reply {
    let req: MediaUpdateRequest = ctx.json(DEFAULT_LIMIT).await?;
    let (item, _) = item(&ctx, perm::MEDIATHEQUE_MODIFIER).await?;
    let result = ctx.library.update(item.id, &req).await;
    if result.is_ok() || refused(&result) {
        let details = format!("#{} {} – {}", item.id, req.artist, req.title);
        ctx.audit
            .log(
                ctx.user()?.user_name(),
                "media.update",
                Some(item.station_id),
                Some(&details),
                ctx.remote(),
            )
            .await;
    }
    Ok(ok(&result?))
}

/// Validateurs (taille et date) : le poste qui garde le fichier en cache revalide d'un 304, une reprise ne melange jamais deux versions d'un fichier remplace.
async fn file(ctx: Ctx) -> Reply {
    let (item, _) = item(&ctx, perm::MEDIATHEQUE_ECOUTER).await?;
    let path = Path::new(&item.file_path);
    let Some(found) = tokio::fs::metadata(path).await.ok().filter(|m| m.is_file()) else {
        return Ok(error(StatusCode::NOT_FOUND, "fichier absent sur le serveur", Some(&item.file_path)));
    };
    let extension = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_lowercase();
    let content_type = match extension.as_str() {
        "mp3" => "audio/mpeg",
        "flac" => "audio/flac",
        "wav" => "audio/wav",
        "ogg" | "opus" => "audio/ogg",
        "m4a" | "aac" => "audio/mp4",
        _ => "application/octet-stream",
    };
    let written: DateTime = chrono::DateTime::<chrono::Utc>::from(found.modified().map_err(CoreError::Io)?).into();
    let name = path.file_name().map(|n| n.to_string_lossy());
    let reply = FileReply {
        source: Source::Disk(path.to_path_buf()),
        length: found.len(),
        content_type,
        download_name: name.as_deref(),
        last_modified: Some(written),
        etag: Some(format!("\"{:x}-{:x}\"", found.len(), written.ticks())),
    };
    serve(&ctx, reply, false).await
}

async fn hook(ctx: Ctx) -> Reply {
    let (item, _) = item(&ctx, perm::MEDIATHEQUE_VOIR).await?;
    let Some(dto) = ctx.cues.get(item.id).await? else {
        return Ok(unknown());
    };
    let (Some(from), Some(to)) = (dto.effective.hook_in_ms, dto.effective.hook_out_ms) else {
        return Ok(error(
            StatusCode::NOT_FOUND,
            "aucun hook",
            Some("ni manuel ni détecté pour cet élément"),
        ));
    };
    Ok(ok(&HookDto {
        media_item_id: dto.media_item_id,
        hook_in_ms: from,
        hook_out_ms: to,
        hook_fade_ms: dto.effective.hook_fade_ms.unwrap_or(1500),
        is_manual: dto.manual.hook_in_ms.is_some(),
    }))
}

async fn save_cues(mut ctx: Ctx) -> Reply {
    let manual: ManualCuesDto = ctx.json(DEFAULT_LIMIT).await?;
    let (item, _) = item(&ctx, perm::MEDIATHEQUE_MARQUEURS).await?;
    let dto = match ctx.cues.save(item.id, &manual).await {
        Ok(dto) => dto,
        Err(CoreError::Argument(text)) => return Ok(error(StatusCode::BAD_REQUEST, "marqueurs invalides", Some(&text))),
        Err(failure) => return Err(failure.into()),
    };
    let details = format!("#{} {} - {}", item.id, item.artist, item.title);
    ctx.audit
        .log(
            ctx.user()?.user_name(),
            "cues.save",
            Some(item.station_id),
            Some(&details),
            ctx.remote(),
        )
        .await;
    Ok(ok(&dto))
}
