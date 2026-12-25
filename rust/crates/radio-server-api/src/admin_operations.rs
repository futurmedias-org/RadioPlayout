//! Porte de `AdminOperations.cs` : ce que l'API et l'administration web font de la meme facon, avec le texte d'audit.

use std::sync::Arc;

use radio_contracts::{
    AircheckSettingsDto, BroadcastOutputUpsertDto, EncoderState, EncoderStatusDto, HostingDto, IncidentDto, OutputTestOutcome,
    OutputTestResultDto, StationHostingDto, StereoToolStsUploadResultDto, StreamServerKind, UserUpsertRequest, aircheck_conventions,
};
use radio_server_core::administration::StationInfo;
use radio_server_core::encoders::EncoderProfileService;
use radio_server_core::{CoreError, Result as CoreResult};
use radio_server_data::{IncidentRow, ServerSettingsStore, params};
use radio_server_encoders::processing::StereoToolLaunch;
use radio_server_encoders::{AircheckCatalog, FfmpegStreamEncoder, stream_connection_tester};

use crate::endpoints::stream_urls;
use crate::error::{ApiError, Result};
use crate::hosting::StationRuntime;
use crate::http::Services;

// ------------------------------------------------------------------ stations

/// Changements d'une station : « nom « A » → « B » · fuseau X → Y · activée » ; « inchangée » sinon.
pub fn station_changes_text(before: &StationInfo, after: &StationInfo) -> String {
    let mut changes = Vec::new();
    if after.name != before.name {
        changes.push(format!("nom « {} » → « {} »", before.name, after.name));
    }
    if after.time_zone != before.time_zone {
        changes.push(format!("fuseau {} → {}", before.time_zone, after.time_zone));
    }
    if after.is_enabled != before.is_enabled {
        changes.push(if after.is_enabled { "activée" } else { "désactivée" }.to_owned());
    }
    if changes.is_empty() {
        "inchangée".to_owned()
    } else {
        changes.join(" · ")
    }
}

/// Vue d'administration de l'hebergement (contrat 1.15) : etat, raison, flux, encodeurs d'une station a l'antenne ici, et 5 derniers incidents de chacune.
pub async fn hosting(services: &Services, stations: Vec<StationInfo>) -> Result<HostingDto> {
    let hosting = &services.context.hosting;
    let ids: Vec<i32> = stations.iter().map(|s| s.id).collect();
    let mut urls = stream_urls(services, &ids).await?;
    let mut db = services.context.db.context();
    let mut list = Vec::with_capacity(stations.len());
    for s in stations {
        let incidents = db
            .query::<IncidentRow>()
            .filter("`StationId` = ?", params![s.id])
            .order_by("`AtUtc` DESC")
            .take(5)
            .to_list()
            .await?;
        let status = hosting.describe(&s.code, s.is_enabled);
        let runtime = hosting.get(&s.code);
        list.push(StationHostingDto {
            hosted: status.hosted,
            state: status.state,
            state_reason: status.reason,
            state_since_utc: status.since_utc,
            stream_url: urls.remove(&s.id),
            encoders: runtime.and_then(|r| r.encoders.as_ref().map(|e| e.statuses())).unwrap_or_default(),
            incidents: incidents
                .into_iter()
                .map(|i| IncidentDto {
                    at_utc: i.at_utc,
                    kind: i.kind,
                    message: i.message,
                    entry_id: i.entry_id,
                    source: i.source,
                })
                .collect(),
            id: s.id,
            code: s.code,
            name: s.name,
            time_zone: s.time_zone,
            is_enabled: s.is_enabled,
            media_count: s.media_count,
        });
    }
    Ok(HostingDto {
        mode: hosting.mode().to_owned(),
        max_stations: hosting.max_stations(),
        hosted_count: i32::try_from(hosting.runtimes().len()).unwrap_or(i32::MAX),
        stations: list,
    })
}

// ------------------------------------------------------------------ piges

async fn stored(settings: &ServerSettingsStore, key: &str, default: i32) -> Result<i32> {
    Ok(settings.get_int(key).await?.unwrap_or(default))
}

/// Le logger fait foi quand il tourne ; sans lui, la valeur en base, sinon le defaut.
pub async fn aircheck_retention(r: &StationRuntime, settings: &ServerSettingsStore) -> Result<i32> {
    match &r.audio_logger {
        Some(logger) => Ok(logger.retention_days()),
        None => {
            stored(
                settings,
                &ServerSettingsStore::logger_retention_key(r.station_code()),
                radio_server_encoders::DEFAULT_RETENTION_DAYS,
            )
            .await
        }
    }
}

pub async fn aircheck_bitrate(r: &StationRuntime, settings: &ServerSettingsStore) -> Result<i32> {
    match &r.audio_logger {
        Some(logger) => Ok(logger.bitrate_kbps()),
        None => {
            stored(
                settings,
                &ServerSettingsStore::logger_bitrate_key(r.station_code()),
                aircheck_conventions::DEFAULT_BITRATE_KBPS,
            )
            .await
        }
    }
}

pub async fn aircheck_settings(
    r: &StationRuntime,
    catalog: &Arc<AircheckCatalog>,
    settings: &ServerSettingsStore,
) -> Result<AircheckSettingsDto> {
    let disk = Arc::clone(catalog);
    let (usage, free) = blocking(move || (disk.usage(), disk.free_bytes())).await?;
    let (used, files) = usage.map_err(CoreError::Io)?;
    Ok(AircheckSettingsDto {
        retention_days: aircheck_retention(r, settings).await?,
        root_directory: catalog.station_directory().to_string_lossy().into_owned(),
        used_bytes: used,
        free_bytes: free,
        files_kept: files,
        bitrate_kbps: aircheck_bitrate(r, settings).await?,
    })
}

/// Retention et qualite des piges : persistees d'abord, puis appliquees au logger, effectives a la prochaine rotation. `bitrate_kbps` absent : qualite laissee telle
/// quelle. Rend les reglages et le texte d'audit.
pub async fn update_aircheck_settings(
    r: &StationRuntime,
    catalog: &Arc<AircheckCatalog>,
    settings: &ServerSettingsStore,
    retention_days: i32,
    bitrate_kbps: Option<i32>,
) -> Result<(AircheckSettingsDto, String)> {
    use aircheck_conventions as rules;
    if !rules::is_valid_retention(retention_days) {
        return Err(ApiError::refused(
            "rétention invalide",
            format!("entre {} et {} jours", rules::MIN_RETENTION_DAYS, rules::MAX_RETENTION_DAYS),
        ));
    }
    if let Some(asked) = bitrate_kbps.filter(|asked| !rules::is_valid_bitrate(*asked)) {
        let choices: Vec<_> = rules::BITRATE_CHOICES.iter().map(i32::to_string).collect();
        return Err(ApiError::refused(
            "qualité invalide",
            format!("{asked} kb/s n'est pas proposé : {} kb/s", choices.join(", ")),
        ));
    }
    let retention_before = aircheck_retention(r, settings).await?;
    let bitrate_before = aircheck_bitrate(r, settings).await?;
    let refused = |error: radio_contracts::ArgumentError| ApiError::argument(error.to_string());
    settings
        .set_int(&ServerSettingsStore::logger_retention_key(r.station_code()), retention_days)
        .await?;
    if let Some(logger) = &r.audio_logger {
        logger.set_retention_days(retention_days).map_err(refused)?;
    }
    let mut changes = Vec::new();
    if retention_days != retention_before {
        changes.push(format!("rétention {retention_before} → {retention_days} jour(s)"));
    }
    if let Some(kbps) = bitrate_kbps {
        settings
            .set_int(&ServerSettingsStore::logger_bitrate_key(r.station_code()), kbps)
            .await?;
        if let Some(logger) = &r.audio_logger {
            logger.set_bitrate_kbps(kbps).map_err(refused)?;
        }
        if kbps != bitrate_before {
            changes.push(format!("qualité {bitrate_before} → {kbps} kb/s"));
        }
    }
    // Un envoi a l'identique garde la trace de la retention.
    if changes.is_empty() {
        changes.push(format!("rétention {retention_before} → {retention_days} jour(s)"));
    }
    Ok((aircheck_settings(r, catalog, settings).await?, changes.join(" · ")))
}

/// Un travail sur le disque, hors des fils de l'API.
pub(crate) async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|failure| ApiError::Core(CoreError::Io(std::io::Error::other(failure))))
}

// ------------------------------------------------------------------ sorties de diffusion

/// Sortie enregistree, sans jamais son mot de passe : seulement le fait qu'il change.
pub fn output_audit_text(dto: &BroadcastOutputUpsertDto, created: bool) -> String {
    format!(
        "{} : {} {}:{}{} {}, {}, {}{}{}",
        dto.name,
        dto.server_kind.name().unwrap_or_default(),
        dto.host,
        dto.port,
        if dto.server_kind == StreamServerKind::Icecast2 {
            &dto.mount
        } else {
            ""
        },
        FfmpegStreamEncoder::describe(dto.codec, dto.bitrate_kbps),
        radio_server_core::encoders::signal_label(dto.signal_source),
        if dto.is_enabled { "active" } else { "désactivée" },
        if dto.password.is_none() { "" } else { " · mot de passe modifié" },
        if created { " (création)" } else { "" }
    )
}

/// Test de connexion d'une sortie, enregistree ou non : refus explique si elle diffuse deja sur ce point de montage (le serveur refuserait une seconde source),
/// sinon essai reel de 8 s au plus. Une saisie invalide donne un resultat « Invalid ». Rend aussi le texte d'audit.
pub async fn test_output(
    encoders: &EncoderProfileService,
    station_id: i32,
    dto: &BroadcastOutputUpsertDto,
    statuses: &[EncoderStatusDto],
) -> CoreResult<(OutputTestResultDto, String)> {
    let result = |success, outcome, message, detail| OutputTestResultDto {
        success,
        outcome,
        message,
        detail,
        elapsed_ms: 0,
    };
    let profile = match encoders.resolve_output(station_id, dto).await {
        Ok(profile) => profile,
        Err(CoreError::Argument(text)) => {
            let audit = format!("{} : {text}", dto.name);
            return Ok((result(false, OutputTestOutcome::Invalid, text, None), audit));
        }
        Err(error) => return Err(error),
    };
    let stored = match dto.id > 0 {
        true => encoders.get_by_id(station_id, dto.id).await?,
        false => None,
    };
    let running = stored
        .filter(|s| s.host == profile.host && s.port == profile.port && s.mount == profile.mount)
        .and_then(|s| statuses.iter().find(|x| x.name == s.name && x.state == EncoderState::Streaming));
    let result = match running {
        Some(running) => {
            let since = running
                .connected_since_utc
                .map(|at| at.to_utc().with_timezone(&chrono::Local).format("%H:%M:%S").to_string());
            let message = format!(
                "Cette sortie diffuse déjà (connectée depuis {}) : le serveur n'accepterait pas une seconde source sur {}.",
                since.unwrap_or_default(),
                profile.mount
            );
            result(true, OutputTestOutcome::AlreadyStreaming, message, Some(running.target.clone()))
        }
        None => stream_connection_tester::test(&profile, Some(radio_audio::TimeSpan::from_secs(8))).await,
    };
    let audit = format!(
        "{} {}:{}{} : {}",
        profile.name,
        profile.host,
        profile.port,
        profile.mount,
        result.outcome.name().unwrap_or_default()
    );
    Ok((result, audit))
}

// ------------------------------------------------------------------ comptes

/// Compte cree ou modifie ; le mot de passe n'apparait jamais.
pub fn user_audit_text(request: &UserUpsertRequest) -> String {
    let rules = request.rules.as_ref().map(|r| format!(" · {} règle(s)", r.len()));
    format!(
        "{} {}{}{}{}",
        request.username,
        if request.is_enabled { "actif" } else { "désactivé" },
        if request.is_super_admin == Some(true) {
            " · super administrateur"
        } else {
            ""
        },
        rules.unwrap_or_default(),
        if request.password.as_deref().unwrap_or_default().is_empty() {
            ""
        } else {
            " · mot de passe modifié"
        }
    )
}

// ------------------------------------------------------------------ Stereo Tool

/// Seulement la fin de la licence, jamais la cle.
pub fn licence_audit_text(key: &str) -> String {
    format!("licence enregistrée (se termine par …{})", StereoToolLaunch::key_suffix(key))
}

pub fn sts_audit_text(result: &StereoToolStsUploadResultDto) -> String {
    let warnings = match result.warnings.is_empty() {
        true => String::new(),
        false => format!(" · {}", result.warnings.join(" ; ")),
    };
    format!(
        "{} ({} octets, sha256 {}…){warnings}",
        result.sts.name,
        result.sts.size_bytes,
        result.sts.sha256.get(..12).unwrap_or(&result.sts.sha256)
    )
}

pub fn bypass_audit_text(bypass: bool) -> &'static str {
    if bypass {
        "bypass activé : son brut à l'antenne"
    } else {
        "bypass retiré : retour au traité"
    }
}
