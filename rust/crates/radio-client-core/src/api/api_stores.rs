//! Marqueurs, cartwall, log et voice tracks par l'API. Porte de `ApiStores.cs`.

use std::fs::File;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::NaiveDate;
use radio_automation::cartwall::CartwallLayout;
use radio_automation::voice_tracking::VoiceTrackPlanResult;
use radio_contracts::json;
use radio_contracts::{
    AdCampaignDto, AdCampaignReportDto, CategoryDto, CategoryRuleDto, ClockDto, CuePointsDto, DateTime, DateTimeKind, FreeHourRequest,
    GenerationJobDto, GenerationJobState, GenerationPreviewDto, GenerationReportDto, GenerationRequestDto, GenerationStep,
    GridAssignmentDto, GridExceptionDto, LoadedHourRegenerationDto, LoadedHourRegenerationRequest, LoadedHourReloadDto,
    LoadedHourReloadRequest, LogEntriesRemovalDto, LogEntriesRemovalRequest, LogHourDto, LogListDto, ManualCuesDto, MediaCueDto,
    MusicTemplateDto, RegisterVoiceTrackRequest, RotationRulesDto, ScreenMovePreviewDto, ScreenMoveRequest, ScreenMoveTiming,
    VoiceOverlayDto, VoiceSlotFillRequest, VoiceTrackPlacementDto, VoiceTrackScheduleDto, api_error_codes, clock_conditions,
    cue_none_rules, free_hour_on_air_rules, free_hour_rules, loaded_hour_regeneration, loaded_hour_reload, log_bulk_removal,
    screen_in_hour_rules, sequence_deletion, tracked_generation,
};
use tokio::time::{Instant, sleep};
use uuid::Uuid;

use super::api_client::ApiClient;
use crate::cartwall_store::{CartwallStore, JsonFileCartwallStore};
use crate::client_json::{CopyDayBody, EmptyBody, InsertEntryBody, PositionBody};
use crate::cue_store::CueStore;
use crate::error::{ApiError, Error, Result};
use crate::files;
use crate::generation_tracking::{GenerationProgress, GenerationRunning, generation_outcome};
use crate::log_edit_outcome;
use crate::log_store::LogStore;
use crate::media_store::unsupported;
use crate::runtime::{Progress, blocking, report};
use crate::voice_track_store::VoiceTrackStore;

/// Date dans une adresse, au format « O » de .NET : sept décimales, toujours.
pub(super) fn round_trip(date: DateTime) -> String {
    let ticks = date.ticks().rem_euclid(10_000_000);
    let z = if date.kind() == DateTimeKind::Utc { "Z" } else { "" };
    format!("{}.{ticks:07}{z}", date.naive().format("%Y-%m-%dT%H:%M:%S"))
}

/// La même, pour une heure de log : toujours en UTC.
fn hour(date: DateTime) -> String {
    round_trip(date.with_kind(DateTimeKind::Utc))
}

/// Marqueurs de cue via l'API.
#[derive(Debug, Clone)]
pub struct ApiCueStore(Arc<ApiClient>);

impl ApiCueStore {
    pub fn new(api: Arc<ApiClient>) -> Self {
        ApiCueStore(api)
    }
}

#[async_trait]
impl CueStore for ApiCueStore {
    async fn get(&self, media_item_id: i64) -> Result<Option<MediaCueDto>> {
        found(self.0.get(&format!("/api/media/{media_item_id}/cues")).await)
    }

    async fn save(&self, media_item_id: i64, manual: &ManualCuesDto) -> Result<MediaCueDto> {
        self.0.put(&format!("/api/media/{media_item_id}/cues"), manual).await
    }

    /// « Aucun » demande un serveur 1.37 : un plus ancien ignorerait le drapeau.
    fn none_unavailable_reason(&self) -> Option<&'static str> {
        (self.0.server_contract_minor() < cue_none_rules::FIRST_CONTRACT_MINOR).then_some(cue_none_rules::TOO_OLD)
    }
}

/// `None` quand le serveur répond 404.
pub(super) fn found<T>(answer: Result<T>) -> Result<Option<T>> {
    match answer {
        Ok(value) => Ok(Some(value)),
        Err(Error::Api(e)) if e.status == 404 => Ok(None),
        Err(e) => Err(e),
    }
}

/// Disposition de cartwall via l'API, avec cache local JSON pour tenir hors ligne.
#[derive(Clone)]
pub struct ApiCartwallStore {
    api: Arc<ApiClient>,
    path: String,
    cache: JsonFileCartwallStore,
}

impl ApiCartwallStore {
    pub fn new(api: Arc<ApiClient>, station_code: &str, cache_directory: impl Into<PathBuf>) -> io::Result<Self> {
        Ok(ApiCartwallStore {
            api,
            path: format!("/api/stations/{station_code}/cartwall"),
            cache: JsonFileCartwallStore::new(cache_directory)?,
        })
    }

    /// Le cache n'est qu'un secours : disque plein ou fichier tenu, la réponse du serveur vaut toujours.
    async fn keep(&self, station_id: i32, layout: &CartwallLayout) {
        if let Err(e) = self.cache.save(station_id, layout).await {
            tracing::warn!("Cartwall : copie locale non écrite : {e}");
        }
    }
}

#[async_trait]
impl CartwallStore for ApiCartwallStore {
    async fn load(&self, station_id: i32) -> Result<CartwallLayout> {
        match self.api.get_string(&self.path).await {
            Ok(json) => {
                let layout = CartwallLayout::from_json(&json).map_err(|e| Error::Json(e.to_string()))?;
                self.keep(station_id, &layout).await;
                Ok(layout)
            }
            // Hors ligne : la dernière disposition connue.
            Err(e) if e.is_http() || matches!(e, Error::Api(_) | Error::Timeout(_)) => self.cache.load(station_id).await,
            Err(e) => Err(e),
        }
    }

    /// Le serveur d'abord : une écriture refusée (compte en lecture seule, serveur injoignable) ne laisse rien dans le cache que le poste relirait hors ligne.
    async fn save(&self, station_id: i32, layout: &CartwallLayout) -> Result<()> {
        self.api.put_raw(&self.path, &layout.to_json(), "application/json").await?;
        self.keep(station_id, layout).await;
        Ok(())
    }
}

/// Serveur qui annonce le contrat 1.28 sans la route (404 du routage, sans corps d'erreur) : rien n'a été supprimé.
pub const TEMPLATE_DELETE_ROUTE_MISSING: &str = "Ce serveur ne sait pas supprimer une séquence : rien n'a été supprimé. Mettez-le à jour.";

/// Log généré via l'API (éditeur de log du client).
#[derive(Debug, Clone)]
pub struct ApiLogStore {
    api: Arc<ApiClient>,
    station: String,
    /// Relecture de l'état d'une génération suivie (1 s, comme une barre d'avancement ; les tests la ramènent à zéro).
    pub generation_poll_interval: Duration,
    /// Liaison perdue pendant le suivi : le poste réessaie ce temps-là avant de dire qu'il ne sait pas (la génération, elle, continue).
    pub generation_lost_limit: Duration,
    /// Réponse perdue au lancement : le poste renvoie la même demande (même jeton : la même génération) pendant ce temps-là.
    pub generation_start_retry_limit: Duration,
    /// Serveur de moins de 1.27 : la génération se fait dans la requête, sans avancement ; le délai ordinaire (15 s) couperait une génération qui aboutit (22 jours de trois listes : 64 s).
    /// Au-delà, le poste dit qu'il ne sait pas, jamais « refusée ».
    pub legacy_generation_limit: Duration,
}

impl ApiLogStore {
    pub fn new(api: Arc<ApiClient>, station_code: &str) -> Self {
        ApiLogStore {
            api,
            station: format!("/api/stations/{station_code}"),
            generation_poll_interval: Duration::from_secs(1),
            generation_lost_limit: Duration::from_secs(600),
            generation_start_retry_limit: Duration::from_secs(60),
            legacy_generation_limit: Duration::from_secs(1800),
        }
    }

    fn knows(&self, contract_minor: i32) -> bool {
        self.api.server_contract_minor() >= contract_minor
    }

    /// Refus sans rien demander quand le serveur est trop ancien : il ne connaît pas la route.
    fn require(&self, contract_minor: i32, too_old: &str) -> Result<()> {
        if self.knows(contract_minor) { Ok(()) } else { unsupported(too_old) }
    }

    async fn start_generation(
        &self,
        station_id: i32,
        request: &GenerationRequestDto,
        progress: Option<&Progress<GenerationProgress>>,
    ) -> Result<GenerationJobDto> {
        let mut lost_since = None;
        loop {
            let error = match self.api.post(&format!("{}/log/generate/jobs", self.station), request).await {
                Ok(job) => return Ok(job),
                Err(e) => e,
            };
            if let Some(refusal) = error
                .api()
                .filter(|e| e.code() == Some(api_error_codes::GENERATION_BUSY) || e.status == 409)
            {
                return Err(self.busy(station_id, refusal).await);
            }
            if !may_have_arrived(&error) {
                return Err(error);
            }
            // Réponse perdue : la génération a peut-être démarré. La même demande, avec le même jeton, la retrouve (ou la lance si rien n'était arrivé).
            if lost_since.get_or_insert_with(Instant::now).elapsed() > self.generation_start_retry_limit {
                return Err(unknown(tracked_generation::UNKNOWN));
            }
            // Rien n'est encore connu du serveur : un état d'attente.
            let waiting = GenerationJobDto {
                station_id,
                state: GenerationJobState::Running,
                requested_by: self.api.user().map(|u| u.username).unwrap_or_default(),
                started_utc: DateTime::utc_now(),
                request: request.clone(),
                step: GenerationStep::Preparing,
                ..GenerationJobDto::default()
            };
            let progressed = GenerationProgress {
                job: waiting,
                reconnecting: true,
            };
            report(progress, progressed);
            sleep(self.generation_poll_interval * 2).await;
        }
    }

    async fn busy(&self, station_id: i32, refusal: &ApiError) -> Error {
        let running = self.current_generation(station_id).await.ok().flatten();
        Error::GenerationInProgress(Box::new(GenerationRunning {
            message: detail_of(refusal),
            running: running.filter(|job| job.state == GenerationJobState::Running),
        }))
    }

    /// Serveur de moins de 1.27 : l'ancienne route, avec un délai long. Pas de réponse (délai, coupure d'un mandataire, réseau) : le serveur continue peut-être. 409 : une génération tourne
    /// déjà.
    async fn generate_in_one_call(&self, request: &GenerationRequestDto) -> Result<GenerationReportDto> {
        let request = GenerationRequestDto {
            job_token: None,
            ..request.clone()
        };
        let path = format!("{}/log/generate", self.station);
        match self.api.post_long(&path, &request, self.legacy_generation_limit).await {
            Err(Error::Api(e)) if e.status == 409 => Err(Error::GenerationInProgress(Box::new(GenerationRunning {
                message: detail_of(&e),
                running: None,
            }))),
            answer => answer.map_err(|e| {
                if may_have_arrived(&e) {
                    unknown(tracked_generation::UNKNOWN)
                } else {
                    e
                }
            }),
        }
    }
}

fn detail_of(e: &ApiError) -> String {
    e.error.as_ref().and_then(|e| e.detail.clone()).unwrap_or_else(|| e.to_string())
}

fn unknown(message: &str) -> Error {
    Error::GenerationOutcomeUnknown(message.to_owned())
}

/// Réponse d'un mandataire (Traefik, ingress) qui a coupé ou n'a pas joint le serveur : le serveur, lui, a pu recevoir et traiter la demande.
fn is_gateway(e: &ApiError) -> bool {
    matches!(e.status, 502 | 504) || (e.status == 503 && e.error.is_none())
}

/// Sans réponse du serveur (coupure, délai, mandataire) : l'écriture a peut-être abouti, jamais « refusé ».
fn may_have_arrived(e: &Error) -> bool {
    e.is_transport() || e.api().is_some_and(is_gateway)
}

/// Comme [`may_have_arrived`], ou une erreur interne du serveur : une partie a pu être écrite avant.
fn may_be_written(e: &Error) -> bool {
    may_have_arrived(e) || e.api().is_some_and(|e| e.status >= 500)
}

/// Un 404 sans corps (route absente : serveur qui annonce le contrat sans l'avoir) se lit « serveur trop ancien » ; un 404 écrit par le serveur reste son message.
fn or_missing_route<T>(answer: Result<T>, too_old: &str) -> Result<T> {
    match answer {
        Err(Error::Api(e)) if e.is_missing_route() => unsupported(too_old),
        answer => answer,
    }
}

fn or_unknown_edit(answer: Result<LogHourDto>, message: &str) -> Result<LogHourDto> {
    answer.map_err(|e| {
        if may_have_arrived(&e) {
            Error::LogEditOutcomeUnknown(message.to_owned())
        } else {
            e
        }
    })
}

#[async_trait]
impl LogStore for ApiLogStore {
    async fn get_hours(&self, station_id: i32, from_utc: DateTime, to_utc: DateTime) -> Result<Vec<LogHourDto>> {
        self.get_hours_of(station_id, from_utc, to_utc, LogListDto::MAIN_ID).await
    }

    async fn get_hours_of(&self, _station_id: i32, from_utc: DateTime, to_utc: DateTime, log_list_id: i32) -> Result<Vec<LogHourDto>> {
        let (from, to) = (round_trip(from_utc), round_trip(to_utc));
        let path = format!("{}/log/hours?from={from}&to={to}&entries=true&list={log_list_id}", self.station);
        self.api.get(&path).await
    }

    async fn replace_entry(&self, _station_id: i32, entry_id: i64) -> Result<LogHourDto> {
        self.api
            .post(&format!("{}/log/entries/{entry_id}/replace", self.station), &EmptyBody::new())
            .await
    }

    async fn remove_entry(&self, _station_id: i32, entry_id: i64) -> Result<LogHourDto> {
        self.api.delete(&format!("{}/log/entries/{entry_id}", self.station)).await
    }

    async fn move_entry(&self, _station_id: i32, entry_id: i64, new_position: i32) -> Result<LogHourDto> {
        let body = PositionBody { position: new_position };
        self.api.post(&format!("{}/log/entries/{entry_id}/move", self.station), &body).await
    }

    async fn generate(&self, station_id: i32, from_utc: DateTime, to_utc: DateTime, overwrite: bool) -> Result<GenerationReportDto> {
        let request = GenerationRequestDto {
            from_utc,
            to_utc,
            overwrite,
            ..GenerationRequestDto::default()
        };
        self.generate_with(station_id, &request).await
    }

    async fn regenerate_hour(&self, station_id: i32, hour_start_utc: DateTime) -> Result<GenerationReportDto> {
        self.regenerate_hour_of(station_id, hour_start_utc, LogListDto::MAIN_ID).await
    }

    /// Une heure : la réponse vient vite (le serveur refuse tout de suite quand une génération tourne). Sans réponse dans le délai, l'heure a pu être régénérée : jamais un refus.
    async fn regenerate_hour_of(&self, _station_id: i32, hour_start_utc: DateTime, log_list_id: i32) -> Result<GenerationReportDto> {
        let path = format!(
            "{}/log/hours/{}/regenerate?list={log_list_id}",
            self.station,
            round_trip(hour_start_utc)
        );
        let answer = self.api.post(&path, &EmptyBody::new()).await;
        answer.map_err(|e| {
            if may_have_arrived(&e) {
                unknown(generation_outcome::HOUR_UNKNOWN)
            } else {
                e
            }
        })
    }

    async fn insert_entry(&self, station_id: i32, hour_start_utc: DateTime, position: i32, media_item_id: i64) -> Result<LogHourDto> {
        self.insert_entry_in(station_id, hour_start_utc, position, media_item_id, LogListDto::MAIN_ID)
            .await
    }

    async fn insert_entry_in(
        &self,
        _station_id: i32,
        hour_start_utc: DateTime,
        position: i32,
        media_item_id: i64,
        log_list_id: i32,
    ) -> Result<LogHourDto> {
        let body = InsertEntryBody {
            position: if position == i32::MAX { 100_000 } else { position },
            media_item_id,
        };
        let path = format!(
            "{}/log/hours/{}/entries?list={log_list_id}",
            self.station,
            round_trip(hour_start_utc)
        );
        self.api.post(&path, &body).await
    }

    // ------------------------------------------------------------------ heure chargée : régénérer la suite (1.26), recharger (1.35)

    fn regenerates_loaded_hours(&self) -> bool {
        self.knows(loaded_hour_regeneration::FIRST_CONTRACT_MINOR)
    }

    async fn regenerate_loaded_hour(
        &self,
        _station_id: i32,
        hour_start_utc: DateTime,
        confirmed: bool,
        preview_token: Option<&str>,
    ) -> Result<LoadedHourRegenerationDto> {
        self.require(loaded_hour_regeneration::FIRST_CONTRACT_MINOR, loaded_hour_regeneration::TOO_OLD)?;
        let body = LoadedHourRegenerationRequest {
            confirmed,
            preview_token: preview_token.map(str::to_owned),
        };
        let answer = self
            .api
            .post(
                &format!("{}/log/hours/{}/regenerate-loaded", self.station, hour(hour_start_utc)),
                &body,
            )
            .await;
        // L'aperçu n'écrit rien : son échec reste un échec. Une confirmation sans réponse a pu remplacer la suite (le serveur ne revient jamais en arrière).
        answer.map_err(|e| {
            if confirmed && may_have_arrived(&e) {
                unknown(generation_outcome::TAIL_UNKNOWN)
            } else {
                e
            }
        })
    }

    fn edits_loaded_hours(&self) -> bool {
        self.knows(loaded_hour_reload::FIRST_CONTRACT_MINOR)
    }

    async fn reload_loaded_hour(
        &self,
        _station_id: i32,
        hour_start_utc: DateTime,
        confirmed: bool,
        preview_token: Option<&str>,
    ) -> Result<LoadedHourReloadDto> {
        self.require(loaded_hour_reload::FIRST_CONTRACT_MINOR, loaded_hour_reload::TOO_OLD)?;
        let body = LoadedHourReloadRequest {
            confirmed,
            preview_token: preview_token.map(str::to_owned),
            ..LoadedHourReloadRequest::default()
        };
        let answer = self
            .api
            .post(&format!("{}/log/hours/{}/reload", self.station, hour(hour_start_utc)), &body)
            .await;
        let answer = or_missing_route(answer, loaded_hour_reload::TOO_OLD);
        // L'aperçu n'écrit rien : son échec reste un échec. Une confirmation sans réponse a pu recharger la playlist (le serveur ne revient jamais en arrière).
        answer.map_err(|e| {
            if confirmed && may_have_arrived(&e) {
                unknown(generation_outcome::RELOAD_UNKNOWN)
            } else {
                e
            }
        })
    }

    // ------------------------------------------------------------------ heure libre et retrait d'un écran (contrat 1.29)

    fn supports_free_hours(&self) -> bool {
        self.knows(free_hour_rules::FIRST_CONTRACT_MINOR)
    }

    fn supports_loaded_free_hours(&self) -> bool {
        self.knows(free_hour_on_air_rules::FIRST_CONTRACT_MINOR)
    }

    async fn set_hour_free(&self, _station_id: i32, hour_start_utc: DateTime, is_free: bool) -> Result<LogHourDto> {
        self.require(free_hour_rules::FIRST_CONTRACT_MINOR, free_hour_rules::TOO_OLD)?;
        let path = format!("{}/log/hours/{}/free", self.station, hour(hour_start_utc));
        or_missing_route(self.api.put(&path, &FreeHourRequest { is_free }).await, free_hour_rules::TOO_OLD)
    }

    async fn remove_screen_from_hour(&self, _station_id: i32, hour_start_utc: DateTime, list_id: i32) -> Result<LogHourDto> {
        self.require(free_hour_rules::FIRST_CONTRACT_MINOR, free_hour_rules::TOO_OLD)?;
        let path = format!("{}/log/hours/{}/screens/{list_id}", self.station, hour(hour_start_utc));
        let answer = or_missing_route(self.api.delete(&path).await, free_hour_rules::TOO_OLD);
        or_unknown_edit(answer, log_edit_outcome::SCREEN_REMOVAL)
    }

    // ------------------------------------------------------------------ écrans dans une heure du LOG (contrat 1.34)

    fn supports_screen_edits_in_hour(&self) -> bool {
        self.knows(screen_in_hour_rules::FIRST_CONTRACT_MINOR)
    }

    async fn remove_screen_line_from_hour(
        &self,
        _station_id: i32,
        hour_start_utc: DateTime,
        list_id: i32,
        entry_id: i64,
    ) -> Result<LogHourDto> {
        self.require(screen_in_hour_rules::FIRST_CONTRACT_MINOR, screen_in_hour_rules::TOO_OLD)?;
        let path = format!(
            "{}/log/hours/{}/screens/{list_id}/entries/{entry_id}",
            self.station,
            hour(hour_start_utc)
        );
        let answer = or_missing_route(self.api.delete(&path).await, screen_in_hour_rules::TOO_OLD);
        or_unknown_edit(answer, log_edit_outcome::LINE_REMOVAL)
    }

    async fn move_screen_in_hour(
        &self,
        _station_id: i32,
        hour_start_utc: DateTime,
        list_id: i32,
        position: i32,
        expected_version: Option<i32>,
        timing: ScreenMoveTiming,
    ) -> Result<LogHourDto> {
        self.require(screen_in_hour_rules::FIRST_CONTRACT_MINOR, screen_in_hour_rules::TOO_OLD)?;
        let body = ScreenMoveRequest {
            position,
            expected_version,
            timing,
        };
        let path = format!("{}/log/hours/{}/screens/{list_id}/move", self.station, hour(hour_start_utc));
        let answer = or_missing_route(self.api.post(&path, &body).await, screen_in_hour_rules::TOO_OLD);
        or_unknown_edit(answer, log_edit_outcome::SCREEN_MOVE)
    }

    /// L'aperçu n'écrit rien : un échec reste un échec (pas de « peut-être »).
    async fn preview_screen_move(
        &self,
        _station_id: i32,
        hour_start_utc: DateTime,
        list_id: i32,
        position: i32,
    ) -> Result<ScreenMovePreviewDto> {
        self.require(screen_in_hour_rules::FIRST_CONTRACT_MINOR, screen_in_hour_rules::TOO_OLD)?;
        let body = ScreenMoveRequest {
            position,
            ..ScreenMoveRequest::default()
        };
        let path = format!("{}/log/hours/{}/screens/{list_id}/move/preview", self.station, hour(hour_start_utc));
        or_missing_route(self.api.post(&path, &body).await, screen_in_hour_rules::TOO_OLD)
    }

    // ------------------------------------------------------------------ retrait groupé (contrat 1.32)

    fn supports_bulk_removal(&self) -> bool {
        self.knows(log_bulk_removal::FIRST_CONTRACT_MINOR)
    }

    /// 400, 403, 409 écrits par le serveur remontent tels quels (rien n'est parti). 404 sans corps (route absente) : « serveur trop ancien », rien n'est parti. Sans réponse (délai, coupure,
    /// mandataire) ou sur une erreur interne (des heures ont pu être écrites avant) : jamais un refus.
    async fn remove_entries(&self, _station_id: i32, entry_ids: &[i64]) -> Result<LogEntriesRemovalDto> {
        self.require(log_bulk_removal::FIRST_CONTRACT_MINOR, log_bulk_removal::TOO_OLD)?;
        let body = LogEntriesRemovalRequest {
            entry_ids: entry_ids.to_vec(),
        };
        let answer = self.api.post(&format!("{}/log/entries/remove", self.station), &body).await;
        or_missing_route(answer, log_bulk_removal::TOO_OLD).map_err(|e| if may_be_written(&e) { Error::LogRemovalUnknown } else { e })
    }

    async fn get_lists(&self, _station_id: i32) -> Result<Vec<LogListDto>> {
        self.api.get(&format!("{}/log/lists", self.station)).await
    }

    async fn save_list(&self, list: &LogListDto) -> Result<LogListDto> {
        self.api.put(&format!("{}/log/lists", self.station), list).await
    }

    async fn delete_list(&self, _station_id: i32, list_id: i32) -> Result<bool> {
        self.api.delete(&format!("{}/log/lists/{list_id}", self.station)).await
    }

    // ------------------------------------------------------------------ génération, suivie depuis le contrat 1.27

    /// Toute génération du poste passe par le suivi (contrat 1.27) ou, face à un serveur plus ancien, par l'ancienne route avec un délai long.
    async fn generate_with(&self, station_id: i32, request: &GenerationRequestDto) -> Result<GenerationReportDto> {
        self.run_generation(station_id, request, None).await
    }

    async fn preview_generation(
        &self,
        _station_id: i32,
        from_utc: DateTime,
        to_utc: DateTime,
        log_list_id: i32,
    ) -> Result<GenerationPreviewDto> {
        let (from, to) = (round_trip(from_utc), round_trip(to_utc));
        self.api
            .get(&format!(
                "{}/log/generate/preview?from={from}&to={to}&list={log_list_id}",
                self.station
            ))
            .await
    }

    fn tracks_generations(&self) -> bool {
        self.knows(tracked_generation::FIRST_CONTRACT_MINOR)
    }

    async fn run_generation(
        &self,
        station_id: i32,
        request: &GenerationRequestDto,
        progress: Option<&Progress<GenerationProgress>>,
    ) -> Result<GenerationReportDto> {
        if !self.tracks_generations() {
            return self.generate_in_one_call(request).await;
        }
        // Un jeton par demande : renvoyée (réponse perdue, rejeu après renouvellement du jeton de session), elle retrouve la même génération.
        let mine = GenerationRequestDto {
            job_token: Some(request.job_token.clone().unwrap_or_else(|| Uuid::new_v4().simple().to_string())),
            ..request.clone()
        };
        let job = match self.start_generation(station_id, &mine, progress).await {
            Ok(job) => job,
            // Serveur qui annonce 1.27 sans la route (404 du routage, sans corps d'erreur) : rien n'a démarré, l'ancienne route fait la génération. Pas avec une plage d'heures : l'ancienne
            // route l'ignore et écrirait les journées entières.
            Err(Error::Api(e)) if e.is_missing_route() && request.hour_from.is_none() && request.hour_to.is_none() => {
                return self.generate_in_one_call(request).await;
            }
            Err(e) => return Err(e),
        };
        let mut last = self.follow_generation(station_id, job, progress).await?;
        match last.report.take() {
            Some(report) if last.state == GenerationJobState::Succeeded => Ok(report),
            report => Err(Error::GenerationInterrupted(Box::new(GenerationJobDto { report, ..last }))),
        }
    }

    async fn current_generation(&self, _station_id: i32) -> Result<Option<GenerationJobDto>> {
        if !self.tracks_generations() {
            return Ok(None);
        }
        match self.api.get(&format!("{}/log/generate/jobs/current", self.station)).await {
            Err(Error::Api(e)) if e.is_missing_route() => Ok(None),
            answer => answer,
        }
    }

    async fn follow_generation(
        &self,
        _station_id: i32,
        mut job: GenerationJobDto,
        progress: Option<&Progress<GenerationProgress>>,
    ) -> Result<GenerationJobDto> {
        let mut lost_since: Option<Instant> = None;
        while job.state == GenerationJobState::Running {
            let reconnecting = lost_since.is_some();
            report(
                progress,
                GenerationProgress {
                    job: job.clone(),
                    reconnecting,
                },
            );
            sleep(self.generation_poll_interval * if reconnecting { 2 } else { 1 }).await;
            let error = match self
                .api
                .get(&format!("{}/log/generate/jobs/{}", self.station, files::escape_data(&job.id)))
                .await
            {
                Ok(state) => {
                    job = state;
                    lost_since = None;
                    continue;
                }
                Err(e) => e,
            };
            match error.api() {
                // 404 écrit par le serveur : il ne connaît plus cette génération (redémarré entre-temps) ; une partie a pu être écrite.
                Some(e) if e.status == 404 && e.error.is_some() => return Err(unknown(tracked_generation::LOST)),
                Some(e) if e.is_unauthorized() => return Err(unknown(tracked_generation::SESSION_LOST)),
                // Tout autre refus pendant le suivi (403 code du téléphone redemandé, droit retiré…) ne refuse pas la génération : elle tourne peut-être encore.
                Some(e) if e.status < 500 => return Err(unknown(&generation_outcome::follow_refused(&e.to_string()))),
                // Réseau, mandataire, serveur qui redémarre : la génération continue peut-être ; le poste réessaie, puis dit qu'il ne sait pas.
                Some(_) => {}
                None if error.is_transport() => {}
                None => return Err(error),
            }
            if lost_since.get_or_insert_with(Instant::now).elapsed() > self.generation_lost_limit {
                return Err(unknown(tracked_generation::UNKNOWN));
            }
        }
        report(
            progress,
            GenerationProgress {
                job: job.clone(),
                reconnecting: false,
            },
        );
        Ok(job)
    }

    // ------------------------------------------------------------------ horloges, grille

    async fn get_clocks(&self, _station_id: i32) -> Result<Vec<ClockDto>> {
        self.api.get(&format!("{}/clocks", self.station)).await
    }

    /// Jamais de créneau « Condition » vers un serveur de moins de 1.30 : il l'accepterait, perdrait ses cas et l'ignorerait en silence à l'antenne.
    async fn save_clock(&self, clock: &ClockDto) -> Result<ClockDto> {
        if !self.supports_condition_slots() && clock_conditions::has_condition(&clock.slots) {
            return unsupported(clock_conditions::TOO_OLD_SERVER);
        }
        self.api.put(&format!("{}/clocks", self.station), clock).await
    }

    fn supports_condition_slots(&self) -> bool {
        self.knows(clock_conditions::FIRST_CONTRACT_MINOR)
    }

    async fn delete_clock(&self, _station_id: i32, clock_id: i32) -> Result<bool> {
        self.api.delete(&format!("{}/clocks/{clock_id}", self.station)).await
    }

    async fn get_grid(&self, _station_id: i32, log_list_id: i32) -> Result<Vec<GridAssignmentDto>> {
        self.api.get(&format!("{}/grid?list={log_list_id}", self.station)).await
    }

    async fn set_grid(&self, _station_id: i32, cells: &[GridAssignmentDto]) -> Result<()> {
        self.api.put_only(&format!("{}/grid", self.station), cells).await
    }

    async fn copy_day(&self, _station_id: i32, from_day: i32, to_day: i32, log_list_id: i32) -> Result<()> {
        let body = CopyDayBody {
            from_day,
            to_day,
            log_list_id,
        };
        self.api.post_only(&format!("{}/grid/copy-day", self.station), &body).await
    }

    async fn get_exceptions(&self, _station_id: i32, log_list_id: i32) -> Result<Vec<GridExceptionDto>> {
        self.api.get(&format!("{}/grid/exceptions?list={log_list_id}", self.station)).await
    }

    async fn add_exception(&self, _station_id: i32, exception: &GridExceptionDto) -> Result<GridExceptionDto> {
        self.api.post(&format!("{}/grid/exceptions", self.station), exception).await
    }

    async fn remove_exception(&self, _station_id: i32, exception_id: i32) -> Result<bool> {
        self.api.delete(&format!("{}/grid/exceptions/{exception_id}", self.station)).await
    }

    // ------------------------------------------------------------------ séquences, catégories, règles, campagnes

    async fn get_templates(&self, _station_id: i32) -> Result<Vec<MusicTemplateDto>> {
        self.api.get(&format!("{}/templates", self.station)).await
    }

    async fn save_template(&self, template: &MusicTemplateDto) -> Result<MusicTemplateDto> {
        self.api.put(&format!("{}/templates", self.station), template).await
    }

    fn deletes_templates(&self) -> bool {
        self.knows(sequence_deletion::FIRST_CONTRACT_MINOR)
    }

    async fn delete_template(&self, _station_id: i32, template_id: i32) -> Result<MusicTemplateDto> {
        self.require(sequence_deletion::FIRST_CONTRACT_MINOR, sequence_deletion::TOO_OLD)?;
        let answer = self.api.delete(&format!("{}/templates/{template_id}", self.station)).await;
        let answer = or_missing_route(answer, TEMPLATE_DELETE_ROUTE_MISSING);
        answer.map_err(|e| if may_be_written(&e) { Error::SequenceDeleteUnknown } else { e })
    }

    /// Les éditeurs de programmation choisissent une catégorie dans une liste relue à chaque synchronisation : sans `delete_blockers` (contrat 1.25), une même catégorie relue reste égale à
    /// elle-même et le choix d'une liste déroulante tient.
    async fn get_categories(&self, _station_id: i32) -> Result<Vec<CategoryDto>> {
        let mut list: Vec<CategoryDto> = self.api.get(&format!("{}/categories", self.station)).await?;
        for category in &mut list {
            category.delete_blockers = None;
        }
        Ok(list)
    }

    async fn get_rules(&self, _station_id: i32) -> Result<RotationRulesDto> {
        self.api.get(&format!("{}/rules", self.station)).await
    }

    async fn save_rules(&self, _station_id: i32, rules: &RotationRulesDto) -> Result<()> {
        self.api.put_only(&format!("{}/rules", self.station), rules).await
    }

    async fn get_category_rules(&self, _station_id: i32) -> Result<Vec<CategoryRuleDto>> {
        self.api.get(&format!("{}/rules/categories", self.station)).await
    }

    async fn save_category_rule(&self, rule: &CategoryRuleDto) -> Result<()> {
        self.api.put_only(&format!("{}/rules/categories", self.station), rule).await
    }

    async fn get_campaigns(&self, _station_id: i32, include_ended: bool) -> Result<Vec<AdCampaignDto>> {
        self.api.get(&format!("{}/campaigns?all={include_ended}", self.station)).await
    }

    async fn save_campaign(&self, campaign: &AdCampaignDto) -> Result<AdCampaignDto> {
        self.api.put(&format!("{}/campaigns", self.station), campaign).await
    }

    async fn delete_campaign(&self, _station_id: i32, campaign_id: i32) -> Result<bool> {
        self.api.delete(&format!("{}/campaigns/{campaign_id}", self.station)).await
    }

    async fn campaign_report(
        &self,
        _station_id: i32,
        campaign_id: i32,
        from_utc: DateTime,
        to_utc: DateTime,
    ) -> Result<AdCampaignReportDto> {
        let (from, to) = (round_trip(from_utc), round_trip(to_utc));
        self.api
            .get(&format!("{}/campaigns/{campaign_id}/report?from={from}&to={to}", self.station))
            .await
    }

    // ------------------------------------------------------------------ import / export, voix

    async fn export_hour(&self, _station_id: i32, hour_start_utc: DateTime, format: &str, log_list_id: i32) -> Result<String> {
        let hour = round_trip(hour_start_utc);
        self.api
            .get_string(&format!(
                "{}/log/hours/{hour}/export?format={format}&list={log_list_id}",
                self.station
            ))
            .await
    }

    async fn import_hour(&self, _station_id: i32, hour_start_utc: DateTime, content: &str, log_list_id: i32) -> Result<LogHourDto> {
        let media_type = if content.trim_start().starts_with('<') {
            "application/xml"
        } else {
            "audio/x-mpegurl"
        };
        let path = format!(
            "{}/log/hours/{}/import?list={log_list_id}",
            self.station,
            round_trip(hour_start_utc)
        );
        self.api.post_raw(&path, content, media_type).await
    }

    async fn set_overlay(&self, _station_id: i32, entry_id: i64, overlay: Option<&VoiceOverlayDto>) -> Result<LogHourDto> {
        let path = format!("{}/log/entries/{entry_id}/overlay", self.station);
        match overlay {
            Some(overlay) => self.api.put(&path, overlay).await,
            None => self.api.delete(&path).await,
        }
    }

    async fn get_voice_track_schedule(&self, _station_id: i32, from: NaiveDate, days: i32) -> Result<VoiceTrackScheduleDto> {
        self.api
            .get(&format!("{}/log/voicetracks?date={from}&days={days}", self.station))
            .await
    }

    async fn fill_voice_slot(&self, _station_id: i32, slot_entry_id: i64, request: &VoiceSlotFillRequest) -> Result<LogHourDto> {
        self.api
            .put(&format!("{}/log/entries/{slot_entry_id}/voicetrack", self.station), request)
            .await
    }

    async fn clear_voice_slot(&self, _station_id: i32, slot_entry_id: i64) -> Result<LogHourDto> {
        self.api
            .delete(&format!("{}/log/entries/{slot_entry_id}/voicetrack", self.station))
            .await
    }
}

/// Voice tracks : envoi du WAV et du plan au serveur (multipart), qui l'enregistre en médiathèque et l'insère dans sa playlist.
#[derive(Debug, Clone)]
pub struct ApiVoiceTrackStore {
    api: Arc<ApiClient>,
    path: String,
    recorded_by: String,
}

impl ApiVoiceTrackStore {
    pub fn new(api: Arc<ApiClient>, station_code: &str, recorded_by: impl Into<String>) -> Self {
        ApiVoiceTrackStore {
            api,
            path: format!("/api/stations/{station_code}/voicetracks"),
            recorded_by: recorded_by.into(),
        }
    }

    /// Fiche d'une prise, sans sa place.
    fn sheet(&self, station_id: i32, plan: &VoiceTrackPlanResult) -> RegisterVoiceTrackRequest {
        let voice = &plan.voice_track;
        RegisterVoiceTrackRequest {
            station_id,
            file_name: files::file_name(&voice.file_path).to_owned(),
            duration_ms: voice.duration_ms,
            cues: voice.cues.clone(),
            previous_cues: plan.previous_cues.clone(),
            recorded_by: self.recorded_by.clone(),
            recorded_at_utc: DateTime::utc_now(),
            title: voice.title.clone(),
            duck: voice.duck.clone(),
            ..RegisterVoiceTrackRequest::default()
        }
    }

    async fn post(&self, sheet: &RegisterVoiceTrackRequest, local_path: &str) -> Result<VoiceTrackPlacementDto> {
        let path = local_path.to_owned();
        let file = blocking(move || File::open(path)).await?;
        self.api
            .post_multipart(&self.path, &json::to_string(sheet)?, files::file_name(local_path), file)
            .await
    }
}

#[async_trait]
impl VoiceTrackStore for ApiVoiceTrackStore {
    async fn commit(&self, station_id: i32, previous_entry_id: i64, plan: &mut VoiceTrackPlanResult) -> Result<i64> {
        let sheet = RegisterVoiceTrackRequest {
            playlist_entry_id_before: Some(previous_entry_id),
            ..self.sheet(station_id, plan)
        };
        let placed = self.post(&sheet, &plan.voice_track.file_path).await?;
        // La playlist recevra le chemin serveur.
        plan.voice_track.file_path = placed.track.file_path;
        Ok(placed.track.media_item_id)
    }

    /// Le serveur enregistre le WAV et insère le VT après `after_log_entry_id` (marqueurs révisés du précédent) ou avant `before_log_entry_id`, avec la baisse (contrat 1.6).
    async fn commit_to_log(
        &self,
        station_id: i32,
        plan: &mut VoiceTrackPlanResult,
        after_log_entry_id: Option<i64>,
        before_log_entry_id: Option<i64>,
    ) -> Result<VoiceTrackPlacementDto> {
        let mut sheet = self.sheet(station_id, plan);
        sheet.log_entry_id_before = after_log_entry_id;
        if after_log_entry_id.is_none() {
            sheet.previous_cues = None;
            sheet.log_entry_id_after = before_log_entry_id;
        }
        self.post(&sheet, &plan.voice_track.file_path).await
    }

    /// Le WAV est enregistré seul (aucune insertion) ; la voix rendue porte le voice track et le chemin du serveur.
    async fn commit_overlay(&self, station_id: i32, overlay: &VoiceOverlayDto) -> Result<VoiceOverlayDto> {
        if overlay.media_item_id.is_some() {
            // Déjà déposée (voix déplacée ou réglée sans nouvelle prise).
            return Ok(overlay.clone());
        }
        let sheet = RegisterVoiceTrackRequest {
            station_id,
            file_name: files::file_name(&overlay.file_path).to_owned(),
            duration_ms: overlay.duration_ms,
            cues: CuePointsDto {
                cue_in_ms: overlay.cue_in_ms,
                cue_out_ms: Some(overlay.cue_out_ms),
                fade_out_ms: Some(0),
                ..CuePointsDto::default()
            },
            recorded_by: self.recorded_by.clone(),
            recorded_at_utc: DateTime::utc_now(),
            title: overlay.title.clone(),
            ..RegisterVoiceTrackRequest::default()
        };
        let track = self.post(&sheet, &overlay.file_path).await?.track;
        Ok(VoiceOverlayDto {
            media_item_id: Some(track.media_item_id),
            file_path: track.file_path,
            title: track.title,
            duration_ms: track.duration_ms,
            ..overlay.clone()
        })
    }

    /// Le serveur enregistre le WAV et remplit l'emplacement, à sa place ; l'heure revient à jour (contrat 1.13).
    async fn commit_to_slot(
        &self,
        station_id: i32,
        plan: &mut VoiceTrackPlanResult,
        slot_log_entry_id: i64,
    ) -> Result<VoiceTrackPlacementDto> {
        let sheet = RegisterVoiceTrackRequest {
            log_entry_id_slot: Some(slot_log_entry_id),
            ..self.sheet(station_id, plan)
        };
        self.post(&sheet, &plan.voice_track.file_path).await
    }
}
