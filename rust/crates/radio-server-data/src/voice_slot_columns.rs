//! Emplacements voice track et voix enregistrees d'une ligne de log (complement ADR-0014 du 2026-11-02) : une seule definition pour la generation, le
//! chargement, la regeneration, la lecture des voix a preparer et l'administration web.

use radio_contracts::ItemKind;

use crate::scheduling_entities::LogEntryRow;

/// Meme regle que [`LogEntryRow::has_recorded_voice`], en SQL sur `LogEntries` (regeneration : une requete pour toute la periode).
pub const RECORDED_VOICE_SQL: &str = "(`Kind` = 6 AND `MediaItemId` IS NOT NULL AND (`VoiceSlotMs` IS NOT NULL OR `ClockSlotId` IS NULL)) \
     OR (`OverlayFilePath` IS NOT NULL AND `OverlayFilePath` <> '')";

impl LogEntryRow {
    /// Emplacement prevu par l'horloge, vide ou rempli.
    pub fn is_voice_slot(&self) -> bool {
        self.voice_slot_ms.is_some()
    }

    /// Emplacement encore « à enregistrer » : jamais diffuse.
    pub fn is_empty_voice_slot(&self) -> bool {
        self.voice_slot_ms.is_some() && self.media_item_id.is_none()
    }

    /// Voix libre : ligne voice track posee a la main (avant / apres une ligne, insertion, import), hors emplacement et hors tirage d'un creneau (un voice
    /// track tire d'une categorie « VT » par un creneau n'en est pas une).
    pub fn is_free_voice(&self) -> bool {
        self.kind == ItemKind::Voicetrack && self.voice_slot_ms.is_none() && self.media_item_id.is_some() && self.clock_slot_id.is_none()
    }

    /// La ligne porte une voix enregistree : emplacement rempli, voix libre, ou voix posee pendant elle.
    pub fn has_recorded_voice(&self) -> bool {
        (self.kind == ItemKind::Voicetrack
            && self.media_item_id.is_some()
            && (self.voice_slot_ms.is_some() || self.clock_slot_id.is_none()))
            || self.overlay_file_path.as_ref().is_some_and(|p| !p.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sql_rule_names_the_voice_track_kind() {
        assert!(RECORDED_VOICE_SQL.contains(&format!("`Kind` = {} ", ItemKind::Voicetrack.value())));
    }
}
