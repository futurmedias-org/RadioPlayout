//! Voix enregistrees : envoi d'un voice track, voix posee pendant une ligne, emplacements prepares a l'avance.

use std::path::PathBuf;

use axum::http::StatusCode;
use chrono::{Days, NaiveDate, TimeDelta};
use radio_contracts::{
    DateTime, LogHourDto, RegisterVoiceTrackRequest, VoiceOverlayDto, VoiceSlotFillRequest, json, perm, text, voice_slot_rules,
};
use radio_server_core::CoreError;
use radio_server_core::grid_time::find_time_zone;
use tokio::io::AsyncWriteExt;

use super::{air_commands, id, number, station};
use crate::http::body::DEFAULT_LIMIT;
use crate::http::{Ctx, Failure, Reply, Response, Routes, empty, error, ok};
use crate::security::RouteDecision;

/// Un WAV de voix de plusieurs minutes.
const UPLOAD_LIMIT: u64 = 1024 * 1024 * 1024;
/// Le champ `meta` : quelques centaines d'octets en vrai.
const META_LIMIT: usize = 4 * 1024 * 1024;

pub(super) fn map(routes: &mut Routes) {
    let see = RouteDecision::OnStation(&[perm::VOIX_VOIR]);
    let record = RouteDecision::OnStation(&[perm::VOIX_ENREGISTRER]);
    routes.post("/api/stations/{code}/voicetracks", record, register).run_to_end();
    routes.get("/api/stations/{code}/voicetracks", see, async |ctx: Ctx| {
        let days: i32 = number(&ctx, "days")?.unwrap_or(7);
        let st = station(&ctx).await?;
        let now = DateTime::utc_now();
        let (from, to) = (now - TimeDelta::days(days.into()), now + TimeDelta::days(1));
        Ok(ok(&ctx.voice_tracks.list(st.id, from, to).await?))
    });
    routes
        .put(
            "/api/stations/{code}/log/entries/{id:long}/overlay",
            record,
            async |mut ctx: Ctx| {
                let id: i64 = id(&ctx, "id")?;
                let overlay: VoiceOverlayDto = ctx.json(DEFAULT_LIMIT).await?;
                let st = station(&ctx).await?;
                let details = format!(
                    "ligne {id} : voice track #{} à +{} ms, {} dB",
                    overlay.media_item_id.map(|i| i.to_string()).unwrap_or_default(),
                    overlay.offset_ms,
                    text::fixed(overlay.duck_db, 0)
                );
                let user = ctx.user()?.user_name();
                let hour = ctx
                    .voice_tracks
                    .set_overlay(st.id, id, Some(&overlay), Some(user), ctx.remote())
                    .await;
                edited(&ctx, st.id, "log.overlay", &details, hour).await
            },
        )
        .run_to_end();
    routes
        .delete("/api/stations/{code}/log/entries/{id:long}/overlay", record, async |ctx: Ctx| {
            let id: i64 = id(&ctx, "id")?;
            let st = station(&ctx).await?;
            let user = ctx.user()?.user_name();
            let hour = ctx.voice_tracks.set_overlay(st.id, id, None, Some(user), ctx.remote()).await;
            edited(&ctx, st.id, "log.overlay.remove", &format!("ligne {id}"), hour).await
        })
        .run_to_end();
    routes.get("/api/stations/{code}/log/voicetracks", see, schedule);
    routes
        .put(
            "/api/stations/{code}/log/entries/{id:long}/voicetrack",
            record,
            async |mut ctx: Ctx| {
                let id: i64 = id(&ctx, "id")?;
                let req: VoiceSlotFillRequest = ctx.json(DEFAULT_LIMIT).await?;
                let st = station(&ctx).await?;
                let user = ctx.user()?.user_name();
                let hour = ctx
                    .voice_tracks
                    .fill_slot(
                        st.id,
                        id,
                        req.media_item_id,
                        req.previous_cues.as_ref(),
                        req.duck.as_ref(),
                        Some(user),
                        ctx.remote(),
                    )
                    .await;
                let details = format!("emplacement {id} : voice track #{}", req.media_item_id);
                edited(&ctx, st.id, "vt.slot.fill", &details, hour).await
            },
        )
        .run_to_end();
    routes
        .delete("/api/stations/{code}/log/entries/{id:long}/voicetrack", record, async |ctx: Ctx| {
            let id: i64 = id(&ctx, "id")?;
            let st = station(&ctx).await?;
            let user = ctx.user()?.user_name();
            let hour = ctx.voice_tracks.clear_slot(st.id, id, Some(user), ctx.remote()).await;
            edited(&ctx, st.id, "vt.slot.clear", &format!("emplacement {id}"), hour).await
        })
        .run_to_end();
}

/// L'heure modifiee, tracee ; heure chargee ou commencee : 409, la voix se pose alors dans la playlist.
async fn edited(ctx: &Ctx, station_id: i32, action: &str, details: &str, hour: Result<LogHourDto, CoreError>) -> Reply {
    match hour {
        Ok(hour) => {
            let user = ctx.user()?.user_name();
            ctx.audit.log(user, action, Some(station_id), Some(details), ctx.remote()).await;
            Ok(ok(&hour))
        }
        Err(CoreError::Argument(text)) => Ok(error(StatusCode::BAD_REQUEST, "voix refusée", Some(&text))),
        Err(CoreError::InvalidOperation(text)) => Ok(locked(&text)),
        Err(failure) => Err(failure.into()),
    }
}

fn locked(detail: &str) -> Response {
    error(StatusCode::CONFLICT, "heure verrouillée", Some(detail))
}

/// Voix preparees a l'avance (contrat 1.13) : les emplacements et les voix d'une periode.
async fn schedule(ctx: Ctx) -> Reply {
    let days: Option<u32> = match number::<i32>(&ctx, "days")? {
        None => Some(1),
        Some(days) => u32::try_from(days)
            .ok()
            .filter(|d| *d >= 1 && *d <= voice_slot_rules::MAX_DAYS as u32),
    };
    let st = station(&ctx).await?;
    let refused = |detail: &str| Ok(error(StatusCode::BAD_REQUEST, "période invalide", Some(detail)));
    let read = |name: &str| match ctx.query.first(name) {
        None => Ok(None),
        Some(value) => match NaiveDate::parse_from_str(value, "%Y-%m-%d") {
            Ok(day) if value.len() == 10 => Ok(Some(day)),
            _ => Err(format!("Date « {value} » : format AAAA-MM-JJ attendu.")),
        },
    };
    let today = DateTime::utc_now().in_zone(find_time_zone(Some(&st.time_zone))).naive().date();
    let first = match read("from") {
        Ok(None) => read("date"),
        from => from,
    };
    let first = match first {
        Ok(first) => first.unwrap_or(today),
        Err(text) => return refused(&text),
    };
    if days.is_none() && ctx.query.first("to").is_none() {
        return refused(&format!("days : 1 à {}.", voice_slot_rules::MAX_DAYS));
    }
    let last = match read("to") {
        Err(text) => return refused(&text),
        Ok(Some(last)) => last,
        Ok(None) => first.checked_add_days(Days::new(u64::from(days.unwrap_or(1)) - 1)).unwrap_or(first),
    };
    match ctx.voice_schedule.get(st.id, first, last, None).await {
        Ok(schedule) => Ok(ok(&schedule)),
        Err(CoreError::Argument(text)) => refused(&text),
        Err(failure) => Err(failure.into()),
    }
}

/// Fichier recu, efface quoi qu'il arrive : le service en garde sa copie.
struct Received(PathBuf);

impl Drop for Received {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

struct Form {
    meta: Option<String>,
    file: Option<Received>,
}

/// Lit `meta` (JSON) et `file` (WAV), dans l'ordre ou ils arrivent ; le fichier passe par un fichier temporaire, jamais par la memoire.
async fn read_form(ctx: &mut Ctx) -> Result<Form, Failure> {
    let expected = || {
        error(
            StatusCode::BAD_REQUEST,
            "multipart attendu",
            Some("champs meta (JSON) et file (WAV)"),
        )
    };
    let kind = ctx.header("content-type").unwrap_or_default().to_owned();
    let mut form = Form { meta: None, file: None };
    let Ok(boundary) = multer::parse_boundary(&kind) else {
        let name = kind.split(';').next().unwrap_or_default().trim();
        return match name.eq_ignore_ascii_case("application/x-www-form-urlencoded") {
            true => Ok(form),
            false => Err(expected().into()),
        };
    };
    let failed = |failure: multer::Error| -> Failure {
        match failure {
            multer::Error::StreamSizeExceeded { .. } | multer::Error::FieldSizeExceeded { .. } => {
                empty(StatusCode::PAYLOAD_TOO_LARGE).into()
            }
            _ => empty(StatusCode::BAD_REQUEST).into(),
        }
    };
    let limits = multer::SizeLimit::new()
        .whole_stream(UPLOAD_LIMIT)
        .for_field("meta", META_LIMIT as u64);
    let body = ctx.take_body().into_data_stream();
    let mut parts = multer::Multipart::with_constraints(body, boundary, multer::Constraints::new().size_limit(limits));
    while let Some(mut part) = parts.next_field().await.map_err(failed)? {
        let name = part.name().unwrap_or_default().to_ascii_lowercase();
        if name == "meta" && part.file_name().is_none() && form.meta.is_none() {
            form.meta = Some(part.text().await.map_err(failed)?);
        } else if name == "file" && part.file_name().is_some() && form.file.is_none() {
            let path = std::env::temp_dir().join(format!("radio-voix-{}.tmp", uuid::Uuid::new_v4()));
            let mut file = tokio::fs::File::create_new(&path).await.map_err(CoreError::Io)?;
            let received = Received(path);
            while let Some(chunk) = part.chunk().await.map_err(failed)? {
                file.write_all(&chunk).await.map_err(CoreError::Io)?;
            }
            file.flush().await.map_err(CoreError::Io)?;
            form.file = Some(received);
        }
    }
    Ok(form)
}

/// Une voix liee a une ligne de la playlist d'antenne n'est pas recalee, elle est refusee (409) devant une ligne qui part, au milieu d'un ecran ou juste devant une
/// heure fixe imminente : jugee avant l'enregistrement, et rejugee sous le verrou de la playlist a la pose.
async fn register(mut ctx: Ctx) -> Reply {
    let st = station(&ctx).await?;
    let form = read_form(&mut ctx).await?;
    let (Some(meta), Some(received)) = (form.meta, form.file) else {
        return Ok(error(StatusCode::BAD_REQUEST, "champs manquants", Some("meta et file")));
    };
    let mut req: RegisterVoiceTrackRequest = match json::WEB.from_str::<Option<RegisterVoiceTrackRequest>>(&meta) {
        Ok(Some(req)) => req,
        Ok(None) => return Ok(error(StatusCode::BAD_REQUEST, "meta invalide", None)),
        Err(failure) => return Ok(error(StatusCode::BAD_REQUEST, "meta invalide", Some(&failure.to_string()))),
    };
    let user = ctx.user()?.user_name().to_owned();
    req.station_id = st.id;
    if text::is_blank(Some(&req.recorded_by)) {
        req.recorded_by = ctx.user()?.display_name().to_owned();
    }
    let linked = req.playlist_entry_id_before.is_some() || req.playlist_entry_id_after.is_some();
    let air = ctx.context.hosting.get(ctx.route_value("code")).filter(|_| linked);
    let remote = ctx.remote();
    const ACTION: &str = "vt.register";
    if let Some(early) = air
        .as_ref()
        .and_then(|air| air_commands::voice_track_refusal(air, req.playlist_entry_id_before, req.playlist_entry_id_after))
    {
        let details = format!("{} — refusé : {early}", req.title);
        ctx.audit.refused(&user, ACTION, Some(st.id), Some(&details), remote).await;
        return Ok(error(StatusCode::CONFLICT, "voice track non posé", Some(&early)));
    }
    let wav = tokio::fs::File::open(&received.0).await.map_err(CoreError::Io)?;
    let placed = ctx.voice_tracks.register_and_insert(&req, wav, true, Some(&user), remote).await;
    let placed = match placed {
        Ok(placed) => placed,
        // Emplacement (contrat 1.13) : heure chargee ou commencee.
        Err(CoreError::InvalidOperation(text)) if req.log_entry_id_slot.is_some() => return Ok(locked(&text)),
        Err(CoreError::Argument(text) | CoreError::InvalidOperation(text)) => {
            return Ok(error(StatusCode::BAD_REQUEST, "voice track refusé", Some(&text)));
        }
        Err(failure) => return Err(failure.into()),
    };
    let late = air
        .as_ref()
        .and_then(|air| match (req.playlist_entry_id_before, req.playlist_entry_id_after) {
            (Some(before), _) => air_commands::insert_after(air, before, &placed.track, req.previous_cues.as_ref(), req.duck.as_ref()),
            (None, Some(after)) => air_commands::insert_before(air, after, &placed.track, req.duck.as_ref()),
            (None, None) => None,
        });
    let mut what = format!(
        "#{} {} ({} ms)",
        placed.track.media_item_id, placed.track.title, placed.track.duration_ms
    );
    if let Some(slot) = req.log_entry_id_slot {
        what += &format!(" · emplacement {slot}");
    }
    if let Some(late) = late {
        // L'antenne a avance pendant l'envoi : la voix reste en mediatheque, rien n'est insere.
        let details = format!("{what} — enregistré, pas posé : {late}");
        ctx.audit.refused(&user, ACTION, Some(st.id), Some(&details), remote).await;
        let detail = format!("{late} Il est enregistré dans la médiathèque.");
        return Ok(error(StatusCode::CONFLICT, "voice track non posé", Some(&detail)));
    }
    ctx.audit.log(&user, ACTION, Some(st.id), Some(&what), remote).await;
    Ok(ok(&placed))
}
