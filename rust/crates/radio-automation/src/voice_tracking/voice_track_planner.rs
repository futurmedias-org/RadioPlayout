//! Porte de `VoiceTrackPlanner.cs`.
//!
//! Construit le plan d'insertion d'un voice track a partir de l'enregistrement et de la chronologie mesuree pendant la session : element VT pret pour la playlist (rognage
//! des silences, segue = depart du suivant) et marqueurs revises du precedent (segue avance a l'instant ou la voix devient audible). La prise peut se poser entre deux
//! elements, apres un precedent seul (pas de suivant : la voix s'arrete au STOP, le VT enchaine a sa fin) ou avant un suivant seul (pas de precedent : rien n'est retouche,
//! `previous_cues` est `None`). [`revise`] recale un plan existant (poignees de la fenetre : depart de B dans la prise, position de A au debut de la voix) sans refaire le
//! rognage. Logique pure, sans E/S ; aucune erreur pour des donnees incoherentes : tout est borne et signale par un avertissement.

use radio_contracts::text::{fixed, truncate};
use radio_contracts::{ArgumentError, CuePointsDto, ItemKind, VoiceDuckDto, voice_overlay_rules, voice_track_conventions};

use crate::playlist_model::{EntryOrigin, PlaylistEntry};
use crate::voice_tracking::voice_track_contracts::{RecordingResult, VoiceTrackOptions, VoiceTrackPlanResult, VoiceTrackTimeline};

/// Fondu de sortie du VT lui-meme : aucun. Au segue, le moteur lance le suivant ET entame le fondu de l'element courant sur `fade_out_ms` ; un fondu non nul couperait la
/// voix quelques centaines de ms apres le depart de B (fin du talk-over). Avec 0 la voix continue jusqu'a son cue-out ; le rognage garde 250 ms de silence en queue, il n'y
/// a pas de clic a eviter.
pub const VOICE_TRACK_FADE_OUT_MS: i32 = 0;
/// Longueur maximale du titre genere.
pub const MAX_TITLE_LENGTH: usize = 120;
/// En dessous, le suivant est considere lance "en meme temps" que la voix.
pub const MIN_NEXT_DELAY_MS: i32 = 300;
/// Au-dela, la coupe du precedent est signalee.
pub const PREVIOUS_CUT_WARNING_MS: i32 = 20_000;
/// En dessous, l'enregistrement rogne est considere vide.
pub const MIN_VOICE_MS: i32 = 500;
/// Au-dela, le silence de tete est signale (il est rogne quand meme).
pub const LONG_LEADING_SILENCE_MS: i32 = 5000;
/// Marge sous le cue-out du precedent en deca de laquelle on considere que la voix coupe vraiment le titre.
pub const PREVIOUS_CUT_TOLERANCE_MS: i32 = 500;

pub(crate) fn check_neighbors(previous: Option<&PlaylistEntry>, next: Option<&PlaylistEntry>) -> Result<(), ArgumentError> {
    if previous.is_none() && next.is_none() {
        return Err(ArgumentError(
            "Un voice track se pose sur au moins un élément (précédent ou suivant).".to_owned(),
        ));
    }
    Ok(())
}

/// Erreur seulement sans precedent ni suivant.
pub fn build(
    previous: Option<&PlaylistEntry>,
    next: Option<&PlaylistEntry>,
    recording: &RecordingResult,
    timeline: VoiceTrackTimeline,
    options: &VoiceTrackOptions,
) -> Result<VoiceTrackPlanResult, ArgumentError> {
    check_neighbors(previous, next)?;

    // Rognage des silences (tout est borne dans [0, duree] ; silences qui se recouvrent : tout le fichier est garde).
    let Trimmed { cue_in, cue_out, warnings } = trim(recording, options);

    let voice_track = PlaylistEntry {
        kind: ItemKind::Voicetrack,
        title: truncate(&title_for(previous, next), MAX_TITLE_LENGTH).to_owned(),
        artist: voice_track_conventions::ARTIST.to_owned(),
        file_path: recording.file_path.clone(),
        duration_ms: recording.duration_ms.max(0),
        cues: CuePointsDto {
            cue_in_ms: cue_in,
            cue_out_ms: Some(cue_out),
            segue_ms: Some(cue_out),
            fade_out_ms: Some(VOICE_TRACK_FADE_OUT_MS),
            ..CuePointsDto::default()
        },
        fade_out_ms: VOICE_TRACK_FADE_OUT_MS,
        origin: EntryOrigin::Manual, // pose par l'animateur
        ..PlaylistEntry::default()
    };
    Ok(place(&voice_track, previous, next, timeline, options, warnings))
}

/// Recale un plan existant apres coup, sans toucher au rognage : nouveau depart du suivant dans la prise et/ou nouvelle position du precedent au debut de la voix (poignees et
/// boutons ±0,1 s de la fenetre). Les avertissements de placement sont recalcules, les autres (rognage, session) sont conserves. Les valeurs hors bornes sont ramenees dans
/// les bornes, comme dans [`build`].
pub fn revise(
    plan: &VoiceTrackPlanResult,
    previous: Option<&PlaylistEntry>,
    next: Option<&PlaylistEntry>,
    timeline: VoiceTrackTimeline,
    options: &VoiceTrackOptions,
) -> Result<VoiceTrackPlanResult, ArgumentError> {
    check_neighbors(previous, next)?;
    let stale = placement(&plan.voice_track, previous, next, plan.timeline, options).warnings;
    let kept = without(&plan.warnings, stale);
    Ok(place(&plan.voice_track, previous, next, timeline, options, kept))
}

/// Avertissements gardes : ceux de `stale` partent, un pour un.
pub(crate) fn without(warnings: &[String], mut stale: Vec<String>) -> Vec<String> {
    let mut is_stale = |w: &String| match stale.iter().position(|s| s == w) {
        Some(i) => {
            stale.remove(i);
            true
        }
        None => false,
    };
    warnings.iter().filter(|w| !is_stale(w)).cloned().collect()
}

/// Bornes (ms dans le fichier de la prise) du depart du suivant : du debut de la voix rognee a sa fin.
pub fn next_start_range(plan: &VoiceTrackPlanResult) -> (i32, i32) {
    let vt = &plan.voice_track;
    (vt.cue_in_ms(), vt.cue_out_ms().max(vt.cue_in_ms()))
}

/// Bornes de la position du precedent au debut de la prise pour que la voix reste posee sur lui : de son debut a son enchainement d'origine (moins le rognage de tete, la voix
/// devenant audible `cue_in` ms apres le debut de la prise). `None` sans precedent.
pub fn previous_position_range(plan: &VoiceTrackPlanResult, previous: Option<&PlaylistEntry>) -> Option<(i32, i32)> {
    let previous = previous?;
    let cue_in = plan.voice_track.cue_in_ms();
    let max = previous.next_start_ms() - cue_in;
    Some((max.min(previous.cue_in_ms() - cue_in), max))
}

fn place(
    voice_track: &PlaylistEntry,
    previous: Option<&PlaylistEntry>,
    next: Option<&PlaylistEntry>,
    timeline: VoiceTrackTimeline,
    options: &VoiceTrackOptions,
    mut warnings: Vec<String>,
) -> VoiceTrackPlanResult {
    let placement = placement(voice_track, previous, next, timeline, options);
    warnings.extend(placement.warnings);
    let cues = CuePointsDto {
        segue_ms: Some(placement.segue_ms),
        ..voice_track.cues.clone()
    };
    VoiceTrackPlanResult {
        voice_track: copy(voice_track, cues),
        previous_cues: placement.previous_cues,
        timeline,
        warnings,
    }
}

struct Placement {
    segue_ms: i32,
    previous_cues: Option<CuePointsDto>,
    warnings: Vec<String>,
}

/// Segue du VT, marqueurs revises du precedent et avertissements de placement pour une chronologie donnee.
fn placement(
    voice_track: &PlaylistEntry,
    previous: Option<&PlaylistEntry>,
    next: Option<&PlaylistEntry>,
    timeline: VoiceTrackTimeline,
    options: &VoiceTrackOptions,
) -> Placement {
    let mut warnings = Vec::new();
    let cue_in = voice_track.cue_in_ms();
    let cue_out = voice_track.cue_out_ms().max(cue_in);

    // Segue du VT = instant ou le suivant demarre (a la fin de la voix s'il n'a pas ete lance ou s'il n'y en a pas).
    let mut segue = cue_out;
    if let (Some(next), Some(offset)) = (next, timeline.next_start_offset_in_recording_ms) {
        segue = offset.clamp(cue_in, cue_out);
        if offset < cue_in + MIN_NEXT_DELAY_MS {
            warnings.push(format!(
                "« {} » a été lancé moins de {MIN_NEXT_DELAY_MS} ms après le début de la voix : vous parlez dès l'intro.",
                next.title
            ));
        }
        if let Some(over) = next.intro_ms().map(|intro| cue_out - segue - intro).filter(|over| *over > 0) {
            warnings.push(format!(
                "La voix dépasse la fin d'intro de « {} » de {} : le début du chant sera couvert.",
                next.title,
                seconds(over)
            ));
        }
    }

    // Marqueurs revises du precedent (aucun sans precedent).
    let mut previous_cues = previous.map(|p| p.cues.clone());
    if let (Some(previous), Some(start)) = (previous, timeline.previous_position_at_record_start_ms)
        && start < previous.next_start_ms()
    {
        let current_segue = previous.next_start_ms();
        // La voix devient audible a start + cue_in dans le precedent (le VT est rogne de cue_in).
        let new_segue = start.saturating_add(cue_in).clamp(previous.cue_in_ms(), current_segue);
        previous_cues = Some(CuePointsDto {
            segue_ms: Some(new_segue),
            fade_out_ms: if new_segue < previous.cue_out_ms() - PREVIOUS_CUT_TOLERANCE_MS {
                Some(options.previous_fade_out_ms.max(0))
            } else {
                previous.cues.fade_out_ms
            },
            // La voix a pu commencer pendant l'intro du precedent (element court) : la fin d'intro est ramenee au nouveau segue pour que les marqueurs revises restent
            // coherents (cue_rules : la fin d'intro precede le segue).
            intro_end_ms: previous.cues.intro_end_ms.map(|i| i.min(new_segue)),
            ..previous.cues.clone()
        });

        let cut = current_segue - new_segue;
        if cut > PREVIOUS_CUT_WARNING_MS {
            warnings.push(format!(
                "« {} » est coupé de {} par la voix : son enchaînement est avancé.",
                previous.title,
                seconds(cut)
            ));
        }
    }

    Placement {
        segue_ms: segue,
        previous_cues,
        warnings,
    }
}

fn title_for(previous: Option<&PlaylistEntry>, next: Option<&PlaylistEntry>) -> String {
    match (previous, next) {
        (Some(p), Some(n)) => format!("VT : {} -> {}", p.title, n.title),
        (Some(p), None) => format!("VT : après {}", p.title),
        (None, n) => format!("VT : avant {}", n.map_or("", |n| &n.title)),
    }
}

/// L'heure de log, l'ecran, la voix posee et les horodatages ne suivent pas : un VT de plan n'en a pas.
fn copy(e: &PlaylistEntry, cues: CuePointsDto) -> PlaylistEntry {
    PlaylistEntry {
        cues,
        log_hour_utc: None,
        screen: None,
        overlay: None,
        scheduled_at_utc: None,
        started_at_utc: None,
        ended_at_utc: None,
        air_anchor_utc: None,
        air_stopped_at_utc: None,
        ..e.clone()
    }
}

/// Reglages de son d'un plan (complement ADR-0014 du 2026-10-01) : gain de la voix (marqueur `gain_db` du VT) et baisse de ce qui joue sous elle (`None` ou 0 dB =
/// comportement d'avant). Les valeurs sont ramenees dans leurs bornes ; le placement et le rognage ne changent pas.
pub fn with_sound(plan: &VoiceTrackPlanResult, voice_gain_db: f64, duck: Option<&VoiceDuckDto>) -> VoiceTrackPlanResult {
    let cues = CuePointsDto {
        gain_db: voice_overlay_rules::clamp_gain(voice_gain_db) as f32,
        ..plan.voice_track.cues.clone()
    };
    VoiceTrackPlanResult {
        voice_track: PlaylistEntry {
            duck: duck.map(voice_overlay_rules::normalize_duck),
            ..copy(&plan.voice_track, cues)
        },
        ..plan.clone()
    }
}

pub(crate) struct Trimmed {
    pub cue_in: i32,
    pub cue_out: i32,
    pub warnings: Vec<String>,
}

/// Rognage des silences d'une prise (marges de tete et de queue), commun au VT pose entre deux elements et a la voix posee pendant un element : cue-in / cue-out bornes dans le
/// fichier, avertissements (silence de tete, prise vide, prise longue) en francais.
pub(crate) fn trim(recording: &RecordingResult, options: &VoiceTrackOptions) -> Trimmed {
    let mut warnings = Vec::new();
    let duration = recording.duration_ms.max(0);
    let leading = recording.leading_silence_ms.clamp(0, duration);
    let trailing = recording.trailing_silence_ms.clamp(0, duration);
    let mut cue_in = (leading - options.headroom_ms.max(0)).clamp(0, duration);
    let mut cue_out = (duration - trailing + options.tail_ms.max(0)).clamp(0, duration);
    let silent = cue_out <= cue_in;
    if silent {
        (cue_in, cue_out) = (0, duration);
    }
    if leading > LONG_LEADING_SILENCE_MS {
        warnings.push(format!(
            "Silence de tête de {} avant la voix : il a été rogné, vérifiez le début de la prise.",
            seconds(leading)
        ));
    }
    let voice_ms = cue_out - cue_in;
    if silent {
        warnings.push("Prise presque vide : aucune voix détectée, le fichier est gardé sans rognage.".to_owned());
    } else if voice_ms < MIN_VOICE_MS {
        warnings.push(format!("Prise presque vide : {voice_ms} ms de voix après rognage."));
    }
    if voice_ms > options.long_track_warning_ms {
        warnings.push(format!(
            "Voice track long : {} de voix (seuil {}).",
            seconds(voice_ms),
            seconds(options.long_track_warning_ms)
        ));
    }
    Trimmed { cue_in, cue_out, warnings }
}

/// « 12,3 s », « 45 s » : une decimale au plus, a la francaise (le C# suit la langue du poste, toujours le francais).
fn seconds(ms: i32) -> String {
    let text = fixed(f64::from(ms) / 1000.0, 1).replace('.', ",");
    format!("{} s", text.strip_suffix(",0").unwrap_or(&text))
}
