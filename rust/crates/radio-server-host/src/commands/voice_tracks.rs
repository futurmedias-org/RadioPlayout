//! `vt` : liste, purge, et enregistrement d'un WAV a la main, sans poste.

use std::path::Path;

use chrono::TimeDelta;
use radio_audio::CancellationToken;
use radio_contracts::{CuePointsDto, DateTime, LogHourDto, RegisterVoiceTrackRequest, VoiceOverlayDto};
use radio_server_core::voice_tracking::VoiceTrackService;
use radio_server_data::Station;

use super::format::{machine, number, read_file, user_name};
use super::{Cli, unknown};
use crate::error::Result;

const FROM: Option<&str> = Some("cli");

pub async fn run(cli: &Cli<'_>, command: &str, station: &str, args: &[&str]) -> Result<u8> {
    let service = VoiceTrackService::new(cli.db()?.clone(), &cli.settings.voice_track_root);
    let station = cli.station(station).await?;
    match (command, args) {
        ("list", _) => {
            let days = cli.options.int("days", 7);
            let now = DateTime::utc_now();
            let tracks = service
                .list(station.id, now - TimeDelta::days(days.into()), now + TimeDelta::days(1))
                .await?;
            if tracks.is_empty() {
                say!("Aucun voice track sur {days} jour(s).");
            }
            for t in tracks {
                let seconds = t.duration_ms.unsigned_abs() / 1000;
                let (at, length) = (
                    machine(t.recorded_at_utc, "%d/%m %H:%M"),
                    format!("{}:{:02}", seconds / 60 % 60, seconds % 60),
                );
                say!(
                    "{:>6} {at} {length} {:<16} {}  {}",
                    t.media_item_id,
                    t.recorded_by,
                    t.title,
                    t.file_path
                );
            }
        }
        ("purge", _) => {
            let days = cli.options.int("days", 30);
            let purged = service.purge(station.id, TimeDelta::days(days.into())).await?;
            tracing::info!("{purged} voice track(s) de plus de {days} jours supprime(s) (non references par le log ni la playlist)");
        }
        ("register", [file, ..]) => register(cli, &service, &station, file).await?,
        // L'emplacement redevient « a enregistrer », le precedent retrouve ses marqueurs.
        ("clear", [line, ..]) => {
            let hour = service.clear_slot(station.id, number(line)?, Some(&user_name()), FROM).await?;
            tracing::info!("Emplacement {line} vide (heure {} UTC)", hour_of(&hour));
        }
        _ => return Ok(unknown()),
    }
    Ok(0)
}

/// `--after-log`, `--before-log <ligne>` : apres ou avant elle ; `--over-log <ligne> --at <s>` : posee pendant elle ; `--slot <ligne>` : remplit son emplacement.
async fn register(cli: &Cli<'_>, service: &VoiceTrackService, station: &Station, file: &str) -> Result<()> {
    let options = cli.options;
    let duration_ms = match cli.settings.analyzer() {
        Some(analyzer) => analyzer.analyze_file(file, &CancellationToken::new())?.duration_ms,
        None => 0,
    };
    let line = |key: &str| options.get(key).and_then(|line| line.trim().parse::<i64>().ok());
    let path = Path::new(file);
    let name = |part: Option<&std::ffi::OsStr>| part.map(|part| part.to_string_lossy().into_owned()).unwrap_or_default();
    let editor = user_name();
    let request = RegisterVoiceTrackRequest {
        station_id: station.id,
        file_name: name(path.file_name()),
        duration_ms,
        cues: CuePointsDto {
            cue_out_ms: Some(duration_ms).filter(|ms| *ms > 0),
            fade_out_ms: Some(300),
            ..Default::default()
        },
        log_entry_id_before: line("after-log"),
        log_entry_id_after: line("before-log"),
        log_entry_id_slot: line("slot"),
        recorded_by: options.get("by").unwrap_or(&editor).to_owned(),
        recorded_at_utc: DateTime::utc_now(),
        title: options.owned("title").unwrap_or_else(|| format!("VT {}", name(path.file_stem()))),
        ..Default::default()
    };
    let wav = read_file(file)?;
    let placed = service.register_and_insert(&request, &wav[..], false, Some(&editor), FROM).await?;
    let (track, hour) = (placed.track, placed.hour);
    let inserted = |hour: &LogHourDto| format!(" ; insere dans l'heure {} UTC ({} elements)", hour_of(hour), hour.entries.len());
    let inserted = hour.as_ref().map(inserted).unwrap_or_default();
    tracing::info!("Voice track #{} enregistre : {}{inserted}", track.media_item_id, track.file_path);
    if let Some(over) = line("over-log") {
        let at = options.opt_double("at").unwrap_or(0.0);
        let overlay = VoiceOverlayDto {
            media_item_id: Some(track.media_item_id),
            file_path: track.file_path,
            title: track.title,
            duration_ms: track.duration_ms,
            cue_out_ms: track.duration_ms,
            offset_ms: (at * 1000.0) as i32,
            ..Default::default()
        };
        let hour = service.set_overlay(station.id, over, Some(&overlay), Some(&editor), FROM).await?;
        tracing::info!("Voix posee pendant la ligne {over} a {at:.1} s (heure {} UTC)", hour_of(&hour));
    }
    Ok(())
}

fn hour_of(hour: &LogHourDto) -> String {
    hour.hour_start_utc.naive().format("%H:%M").to_string()
}
