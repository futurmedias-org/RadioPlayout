//! Porte de `VoiceOverlayPlanner.cs`.
//!
//! Construit la voix posee PENDANT un element (complement ADR-0014 du 2026-10-01) : rognage des silences de la prise (memes marges que le voice track entre deux elements),
//! decalage dans l'hote = position de l'hote au debut de la prise + rognage de tete, borne a la duree d'antenne de l'hote ; ou a partir d'un fichier importe (pas de rognage).
//! [`revise`] recale le decalage (poignee et ±0,1 s de la fenetre) ; [`with_sound`] change les reglages de son. Logique pure, sans E/S ; tout est borne.
//!
//! Regle du debordement : une voix plus longue que ce qui reste de l'hote continue seule apres son depart du suivant ; le suivant n'est pas baisse (il n'a rien demande), un
//! avertissement le dit.

use radio_contracts::text::{fixed, truncate};
use radio_contracts::{ArgumentError, VoiceOverlayDto, voice_overlay_rules};

use crate::playlist_model::PlaylistEntry;
use crate::voice_tracking::voice_track_contracts::{RecordingResult, VoiceTrackOptions};
use crate::voice_tracking::voice_track_planner::{self, trim, without};

/// Voix posee pendant un element, prete a etre rattachee a sa ligne hote, et ce que l'operateur doit savoir (jamais bloquant).
#[derive(Clone, Debug, PartialEq)]
pub struct VoiceOverlayPlanResult {
    pub overlay: VoiceOverlayDto,
    pub warnings: Vec<String>,
}

/// Reglages de son d'une voix posee pendant un element : baisse de l'hote, temps de descente / remontee, gain de la voix.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VoiceOverlaySound {
    pub duck_db: f64,
    pub duck_down_ms: i32,
    pub duck_up_ms: i32,
    pub gain_db: f64,
}

impl Default for VoiceOverlaySound {
    fn default() -> Self {
        VoiceOverlaySound {
            duck_db: voice_overlay_rules::DEFAULT_DUCK_DB,
            duck_down_ms: voice_overlay_rules::DEFAULT_DOWN_MS,
            duck_up_ms: voice_overlay_rules::DEFAULT_UP_MS,
            gain_db: 0.0,
        }
    }
}

pub const MAX_TITLE_LENGTH: usize = voice_track_planner::MAX_TITLE_LENGTH;

/// Sans ecoute de l'hote pendant la prise (`host_position_at_record_start_ms` absent), la voix part a `fallback_offset_ms`.
pub fn build(
    host: &PlaylistEntry,
    recording: &RecordingResult,
    host_position_at_record_start_ms: Option<i32>,
    fallback_offset_ms: i32,
    sound: &VoiceOverlaySound,
    options: &VoiceTrackOptions,
) -> VoiceOverlayPlanResult {
    let trimmed = trim(recording, options);
    // La voix devient audible cue_in ms apres le debut de la prise : a position + cue_in dans le fichier de l'hote.
    let offset_ms = host_position_at_record_start_ms.map_or(fallback_offset_ms, |position| {
        let offset = i64::from(position) + i64::from(trimmed.cue_in) - i64::from(host.cue_in_ms());
        offset.clamp(i32::MIN.into(), i32::MAX.into()) as i32
    });
    let overlay = VoiceOverlayDto {
        file_path: recording.file_path.clone(),
        title: title_for(host),
        duration_ms: recording.duration_ms.max(0),
        cue_in_ms: trimmed.cue_in,
        cue_out_ms: trimmed.cue_out,
        offset_ms,
        ..VoiceOverlayDto::default()
    };
    place(with_sound(&overlay, sound), host, trimmed.warnings)
}

/// Voix importee depuis un fichier (deja montee) : tout le fichier joue, decalage donne par l'operateur. Erreur si le chemin est vide.
pub fn from_file(
    host: &PlaylistEntry,
    file_path: &str,
    duration_ms: i32,
    offset_ms: i32,
    sound: &VoiceOverlaySound,
    title: Option<&str>,
) -> Result<VoiceOverlayPlanResult, ArgumentError> {
    if file_path.trim().is_empty() {
        return Err(ArgumentError("Chemin du fichier importé requis.".to_owned()));
    }
    let duration = duration_ms.max(0);
    let title = title.map(str::trim).filter(|t| !t.is_empty());
    let overlay = VoiceOverlayDto {
        file_path: file_path.to_owned(),
        title: title.map_or_else(|| title_for(host), |t| truncate(t, MAX_TITLE_LENGTH).to_owned()),
        duration_ms: duration,
        cue_in_ms: 0,
        cue_out_ms: duration,
        offset_ms,
        ..VoiceOverlayDto::default()
    };
    let mut warnings = Vec::new();
    if duration == 0 {
        warnings.push("Le fichier importé est vide ou illisible : vérifiez-le.".to_owned());
    }
    Ok(place(with_sound(&overlay, sound), host, warnings))
}

/// Recale le decalage de la voix dans l'hote (ms depuis son cue-in), borne ; avertissements de placement recalcules, les autres gardes.
pub fn revise(plan: &VoiceOverlayPlanResult, host: &PlaylistEntry, offset_ms: i32) -> VoiceOverlayPlanResult {
    let stale = placement_warning(&plan.overlay, host).into_iter().collect();
    let overlay = VoiceOverlayDto {
        offset_ms,
        ..plan.overlay.clone()
    };
    place(overlay, host, without(&plan.warnings, stale))
}

/// Change les reglages de son (bornes appliquees) ; le placement ne bouge pas.
pub fn with_sound(overlay: &VoiceOverlayDto, sound: &VoiceOverlaySound) -> VoiceOverlayDto {
    voice_overlay_rules::normalize(&VoiceOverlayDto {
        duck_db: sound.duck_db,
        duck_down_ms: sound.duck_down_ms,
        duck_up_ms: sound.duck_up_ms,
        gain_db: sound.gain_db,
        ..overlay.clone()
    })
}

/// Bornes du decalage (ms depuis le cue-in de l'hote) : du debut de l'hote au depart du suivant.
pub fn offset_range(host: &PlaylistEntry) -> (i32, i32) {
    (0, (host.next_start_ms() - host.cue_in_ms()).max(0))
}

/// De combien la voix deborde apres le depart du suivant (ms, 0 si elle tient dans l'hote).
pub fn overflow_ms(overlay: &VoiceOverlayDto, host: &PlaylistEntry) -> i32 {
    overlay
        .offset_ms
        .wrapping_add(overlay.voice_ms())
        .wrapping_sub(offset_range(host).1)
        .max(0)
}

fn place(overlay: VoiceOverlayDto, host: &PlaylistEntry, mut warnings: Vec<String>) -> VoiceOverlayPlanResult {
    let (min, max) = offset_range(host);
    let overlay = voice_overlay_rules::normalize(&VoiceOverlayDto {
        offset_ms: overlay.offset_ms.clamp(min, max),
        ..overlay
    });
    warnings.extend(placement_warning(&overlay, host));
    VoiceOverlayPlanResult { overlay, warnings }
}

fn placement_warning(overlay: &VoiceOverlayDto, host: &PlaylistEntry) -> Option<String> {
    let overflow = overflow_ms(overlay, host);
    (overflow > 0).then(|| {
        format!(
            "La voix dépasse la fin de « {} » de {} s : elle continue seule sur le suivant, qui n'est pas baissé.",
            host.title,
            fixed(f64::from(overflow) / 1000.0, 1).replace('.', ",")
        )
    })
}

fn title_for(host: &PlaylistEntry) -> String {
    truncate(&format!("VT : pendant {}", host.title), MAX_TITLE_LENGTH).to_owned()
}
