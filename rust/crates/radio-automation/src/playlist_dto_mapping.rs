//! Porte de `PlaylistDtoMapping.cs` : conversions entree de playlist <-> DTO du contrat. Partage serveur / client.

use radio_contracts::{PlaylistEntryDto, voice_overlay_rules};

use crate::playlist_model::{EntryOrigin, EntryStatus, EntryTiming, PlaylistEntry};

pub fn to_dto(e: &PlaylistEntry) -> PlaylistEntryDto {
    PlaylistEntryDto {
        id: e.id,
        media_item_id: e.media_item_id,
        kind: e.kind,
        title: e.title.clone(),
        artist: e.artist.clone(),
        file_path: e.file_path.clone(),
        duration_ms: e.duration_ms,
        cues: e.cues.clone(),
        timing: e.timing.value(),
        fixed_time_utc: e.fixed_time_utc,
        fade_out_ms: e.fade_out_ms,
        status: e.status.value(),
        scheduled_at_utc: e.scheduled_at_utc,
        started_at_utc: e.started_at_utc,
        ended_at_utc: e.ended_at_utc,
        note: e.note.clone(),
        origin: e.origin.value(),
        log_hour_utc: e.log_hour_utc,
        screen: e.screen.clone(),
        overlay: e.overlay.clone(),
        duck: e.duck.clone(),
    }
}

/// L'ancre et l'instant d'arret de la reprise ne voyagent pas : ils restent a `None`.
pub fn from_dto(d: &PlaylistEntryDto) -> PlaylistEntry {
    PlaylistEntry {
        id: d.id,
        media_item_id: d.media_item_id,
        kind: d.kind,
        title: d.title.clone(),
        artist: d.artist.clone(),
        file_path: d.file_path.clone(),
        duration_ms: d.duration_ms,
        cues: d.cues.clone(),
        timing: EntryTiming::from_value(d.timing),
        fixed_time_utc: d.fixed_time_utc,
        fade_out_ms: d.fade_out_ms,
        status: EntryStatus::from_value(d.status),
        scheduled_at_utc: d.scheduled_at_utc,
        started_at_utc: d.started_at_utc,
        ended_at_utc: d.ended_at_utc,
        note: d.note.clone(),
        origin: match EntryOrigin::from_value(d.origin) {
            EntryOrigin::Unknown(_) => EntryOrigin::Other,
            known => known,
        },
        log_hour_utc: d.log_hour_utc,
        screen: d.screen.clone(),
        overlay: d.overlay.as_ref().map(voice_overlay_rules::normalize),
        duck: d.duck.as_ref().map(voice_overlay_rules::normalize_duck),
        air_anchor_utc: None,
        air_stopped_at_utc: None,
    }
}
