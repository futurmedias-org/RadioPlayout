//! Ligne planifiee d'une heure, avant ou apres sa persistance.

use std::fmt;
use std::sync::Arc;

use radio_automation::{EntryTiming, air_time};
use radio_contracts::{CuePointsDto, DateTime, ItemKind, VoiceDuckDto, VoiceOverlayDto};
use radio_server_data::{LogEntryRow, VoiceOverlayColumns};

use crate::scheduling::catalog::{Candidate, display_name};

/// Ligne planifiee d'une heure, avant ou apres persistance. Copie figee des champs de l'element.
#[derive(Debug, Clone)]
pub struct PlannedEntry {
    pub row_id: Option<i64>,
    pub media_item_id: Option<i64>,
    pub kind: ItemKind,
    pub title: String,
    pub artist: String,
    pub file_path: String,
    pub duration_ms: i32,
    pub cues: CuePointsDto,
    pub fade_out_ms: i32,
    pub air_length_ms: i32,
    pub category_id: Option<i32>,
    pub timing: EntryTiming,
    pub fixed_time_utc: Option<DateTime>,
    pub scheduled_at_utc: DateTime,
    pub clock_slot_id: Option<i32>,
    pub source_label: Option<String>,
    pub note: Option<String>,
    pub candidate: Option<Arc<Candidate>>,
    /// Ligne d'un ecran integre par un creneau Ecran (complement ADR-0011 du 2026-09-30) : liste d'origine et nom du groupe ; `None` sinon.
    pub screen_list_id: Option<i32>,
    pub screen_name: Option<String>,
    /// Voix posee pendant la ligne (complement ADR-0014 du 2026-10-01) : aucun temps d'antenne, `air_length_ms` l'ignore.
    pub overlay: Option<VoiceOverlayDto>,
    /// Ligne voice track : baisse de ce qui joue sous la voix.
    pub duck: Option<VoiceDuckDto>,
    /// Emplacement voice track (complement ADR-0014 du 2026-11-02) : duree nominale ; `None` = ligne ordinaire.
    pub voice_slot_ms: Option<i32>,
    /// Emplacement rempli : ligne precedente revisee et ses marqueurs d'avant (restaures au vidage ou au reenregistrement).
    pub voice_slot_revision: Option<VoiceSlotRevision>,
    /// « Régénérer la suite » : rang de la ligne parmi les spots et infos du meme element dans l'heure ; `None` ailleurs.
    pub occurrence: Option<i32>,
}

impl Default for PlannedEntry {
    fn default() -> Self {
        PlannedEntry {
            row_id: None,
            media_item_id: None,
            kind: ItemKind::default(),
            title: String::new(),
            artist: String::new(),
            file_path: String::new(),
            duration_ms: 0,
            cues: CuePointsDto::default(),
            fade_out_ms: 3000,
            air_length_ms: 0,
            category_id: None,
            timing: EntryTiming::Normal,
            fixed_time_utc: None,
            scheduled_at_utc: DateTime::MIN,
            clock_slot_id: None,
            source_label: None,
            note: None,
            candidate: None,
            screen_list_id: None,
            screen_name: None,
            overlay: None,
            duck: None,
            voice_slot_ms: None,
            voice_slot_revision: None,
            occurrence: None,
        }
    }
}

impl PlannedEntry {
    /// Ligne d'ecran recopiee dans l'heure principale : memes champs figes, sans timing (la premiere recoit celui du creneau).
    pub fn copy_for_screen(&self, list_id: i32, name: &str, clock_slot_id: Option<i32>) -> Self {
        PlannedEntry {
            row_id: None,
            timing: EntryTiming::Normal,
            fixed_time_utc: None,
            clock_slot_id,
            screen_list_id: Some(list_id),
            screen_name: Some(name.to_owned()),
            ..self.clone()
        }
    }

    pub fn from_candidate(c: &Arc<Candidate>) -> Self {
        PlannedEntry {
            media_item_id: Some(c.id),
            kind: c.kind,
            title: c.title.clone(),
            artist: c.artist.clone(),
            file_path: c.file_path.clone(),
            duration_ms: c.duration_ms,
            cues: c.cues.clone(),
            fade_out_ms: c.fade_out_ms,
            air_length_ms: c.air_length_ms,
            category_id: c.category_id,
            candidate: Some(c.clone()),
            ..Self::default()
        }
    }

    /// Ligne relue de la base : le temps d'antenne est recalcule depuis ses marqueurs ([`air_time`]), jamais repris tel quel.
    pub fn from_row(r: &LogEntryRow, candidate: Option<&Arc<Candidate>>) -> Self {
        let cues = row_cues(r);
        PlannedEntry {
            row_id: Some(r.id),
            media_item_id: r.media_item_id,
            kind: r.kind,
            title: r.title.clone(),
            artist: r.artist.clone(),
            file_path: r.file_path.clone(),
            duration_ms: r.duration_ms,
            air_length_ms: air_time::line_ms(r.kind, Some(&r.file_path), &cues, r.duration_ms),
            cues,
            fade_out_ms: r.fade_out_ms,
            category_id: candidate.and_then(|c| c.category_id),
            timing: EntryTiming::from_value(r.timing),
            fixed_time_utc: r.fixed_time_utc,
            scheduled_at_utc: r.scheduled_at_utc,
            clock_slot_id: r.clock_slot_id,
            source_label: r.source_label.clone(),
            note: r.note.clone(),
            candidate: candidate.cloned(),
            screen_list_id: r.screen_list_id,
            screen_name: r.screen_name.clone(),
            overlay: r.read_overlay(),
            duck: r.read_duck(),
            voice_slot_ms: r.voice_slot_ms,
            voice_slot_revision: VoiceSlotRevision::read(r),
            occurrence: None,
        }
    }

    /// Autres marqueurs : le temps d'antenne est recalcule, tout le reste est garde.
    pub fn set_cues(&mut self, cues: CuePointsDto) {
        self.fade_out_ms = cues.fade_out_ms.unwrap_or(self.fade_out_ms);
        self.air_length_ms = air_time::line_ms(ItemKind::Music, None, &cues, self.duration_ms);
        self.cues = cues;
    }

    /// Emplacement voice track rempli qui quitte l'heure (retire ou remplace par le programmateur, complement ADR-0014 du 2026-11-02) : la ligne qu'il
    /// avait revisee, si elle est encore dans `list`, retrouve ses marqueurs d'avant la prise.
    pub fn restore_revised(list: &mut [PlannedEntry], revision: Option<&VoiceSlotRevision>) {
        let Some(rev) = revision else { return };
        if let Some(p) = list.iter_mut().find(|p| p.row_id == Some(rev.entry_id)) {
            p.set_cues(CuePointsDto {
                segue_ms: rev.segue_ms,
                fade_out_ms: rev.fade_out_ms.or(p.cues.fade_out_ms),
                intro_end_ms: rev.intro_end_ms,
                ..p.cues.clone()
            });
        }
    }

    /// « Artiste - Titre », ou le titre seul pour l'habillage sans artiste.
    pub fn name(&self) -> String {
        display_name(&self.artist, &self.title)
    }
}

impl fmt::Display for PlannedEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} - {}", self.artist, self.title)
    }
}

/// Les marqueurs qu'une ligne de log garde.
pub fn row_cues(r: &LogEntryRow) -> CuePointsDto {
    CuePointsDto {
        cue_in_ms: r.cue_in_ms,
        cue_out_ms: r.cue_out_ms,
        intro_end_ms: r.intro_end_ms,
        outro_start_ms: r.outro_start_ms,
        segue_ms: r.segue_ms,
        fade_out_ms: Some(r.fade_out_ms),
        gain_db: r.gain_db,
        ..CuePointsDto::default()
    }
}

/// Revision d'une ligne par le remplissage d'un emplacement voice track (complement ADR-0014 du 2026-11-02) : la ligne revisee et ses marqueurs d'avant
/// (segue, fondu, fin d'intro), pour les restaurer quand l'emplacement est vide ou reenregistre.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceSlotRevision {
    pub entry_id: i64,
    pub segue_ms: Option<i32>,
    pub fade_out_ms: Option<i32>,
    pub intro_end_ms: Option<i32>,
}

impl VoiceSlotRevision {
    pub fn read(r: &LogEntryRow) -> Option<Self> {
        Some(VoiceSlotRevision {
            entry_id: r.voice_slot_prev_entry_id?,
            segue_ms: r.voice_slot_prev_segue_ms,
            fade_out_ms: r.voice_slot_prev_fade_out_ms,
            intro_end_ms: r.voice_slot_prev_intro_end_ms,
        })
    }

    pub fn write(r: &mut LogEntryRow, v: Option<&Self>) {
        r.voice_slot_prev_entry_id = v.map(|v| v.entry_id);
        r.voice_slot_prev_segue_ms = v.and_then(|v| v.segue_ms);
        r.voice_slot_prev_fade_out_ms = v.and_then(|v| v.fade_out_ms);
        r.voice_slot_prev_intro_end_ms = v.and_then(|v| v.intro_end_ms);
    }
}
