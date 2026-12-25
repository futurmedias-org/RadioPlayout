//! Lecture et ecriture des colonnes de voix posee et de baisse vers les DTO du contrat.

use radio_contracts::{VoiceDuckDto, VoiceOverlayDto, text, voice_overlay_rules};

use crate::playout_entities::PlaylistEntryRow;
use crate::scheduling_entities::LogEntryRow;

pub const MAX_PATH_LENGTH: usize = 1024;
pub const MAX_TITLE_LENGTH: usize = 256;

/// Colonnes d'une voix posee pendant une ligne et de la baisse sous la voix d'une ligne voice track (complement ADR-0014 du 2026-10-01), communes aux
/// lignes de log ([`LogEntryRow`]) et de playlist ([`PlaylistEntryRow`]). Une voix posee existe quand `overlay_file_path` est renseigne ; la baisse quand
/// `duck_db` l'est. Copie figee du voice track, comme le reste de la ligne : la ligne reste jouable si le media disparait.
pub trait VoiceOverlayColumns {
    fn read_overlay(&self) -> Option<VoiceOverlayDto>;
    fn read_duck(&self) -> Option<VoiceDuckDto>;
    fn write_overlay(&mut self, overlay: Option<&VoiceOverlayDto>);
    fn write_duck(&mut self, duck: Option<&VoiceDuckDto>);
}

macro_rules! voice_overlay_columns {
    ($($row:ty)*) => {$(
        impl VoiceOverlayColumns for $row {
            fn read_overlay(&self) -> Option<VoiceOverlayDto> {
                let file_path = self.overlay_file_path.clone().filter(|p| !p.is_empty())?;
                Some(VoiceOverlayDto {
                    media_item_id: self.overlay_media_item_id,
                    file_path,
                    title: self.overlay_title.clone().unwrap_or_default(),
                    duration_ms: self.overlay_duration_ms,
                    cue_in_ms: self.overlay_cue_in_ms,
                    cue_out_ms: self.overlay_cue_out_ms,
                    offset_ms: self.overlay_offset_ms,
                    duck_db: self.overlay_duck_db.into(),
                    duck_down_ms: self.overlay_duck_down_ms,
                    duck_up_ms: self.overlay_duck_up_ms,
                    gain_db: self.overlay_gain_db.into(),
                })
            }

            fn read_duck(&self) -> Option<VoiceDuckDto> {
                Some(VoiceDuckDto {
                    duck_db: self.duck_db?.into(),
                    down_ms: self.duck_down_ms.unwrap_or(voice_overlay_rules::DEFAULT_DOWN_MS),
                    up_ms: self.duck_up_ms.unwrap_or(voice_overlay_rules::DEFAULT_UP_MS),
                })
            }

            fn write_overlay(&mut self, overlay: Option<&VoiceOverlayDto>) {
                let present = overlay.is_some();
                // Sans voix, les colonnes reviennent a zero.
                let o = overlay.map(voice_overlay_rules::normalize).unwrap_or_else(|| VoiceOverlayDto {
                    duck_db: 0.0,
                    duck_down_ms: 0,
                    duck_up_ms: 0,
                    ..Default::default()
                });
                self.overlay_media_item_id = o.media_item_id;
                self.overlay_file_path = present.then(|| text::truncate(&o.file_path, MAX_PATH_LENGTH).to_owned());
                self.overlay_title = present.then(|| text::truncate(&o.title, MAX_TITLE_LENGTH).to_owned());
                self.overlay_duration_ms = o.duration_ms;
                self.overlay_cue_in_ms = o.cue_in_ms;
                self.overlay_cue_out_ms = o.cue_out_ms;
                self.overlay_offset_ms = o.offset_ms;
                self.overlay_duck_db = o.duck_db as f32;
                self.overlay_duck_down_ms = o.duck_down_ms;
                self.overlay_duck_up_ms = o.duck_up_ms;
                self.overlay_gain_db = o.gain_db as f32;
            }

            fn write_duck(&mut self, duck: Option<&VoiceDuckDto>) {
                let d = duck.map(voice_overlay_rules::normalize_duck);
                self.duck_db = d.as_ref().map(|d| d.duck_db as f32);
                self.duck_down_ms = d.as_ref().map(|d| d.down_ms);
                self.duck_up_ms = d.as_ref().map(|d| d.up_ms);
            }
        }
    )*};
}

voice_overlay_columns!(LogEntryRow PlaylistEntryRow);
