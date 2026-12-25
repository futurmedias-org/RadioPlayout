//! Porte de `AirTime.cs`.
//!
//! Duree d'antenne effective (complement ADR-0011 du 2026-09-29) : une seule verite pour le generateur de log, la projection des heures, le backtiming, le
//! bouche-trou, l'affichage du poste et le moteur. Le temps d'antenne d'une ligne est l'ecart entre son depart et celui de la ligne suivante, tel que le moteur
//! l'enchaine :
//!
//! - le suivant part au segue de la ligne, sinon a son cue-out ; jamais de point de mix par defaut (sans segue, rien ne chevauche, le suivant part a la fin) ; le
//!   fondu de sortie commence au segue et ne decale rien ;
//! - une ligne « Commande » ne prend pas l'antenne (0 ms) : ce qui la suit part au segue de la ligne jouable precedente ;
//! - un suivant a heure fixe part a son heure (depart d'ancre compris) : la ligne est coupee, ou un trou reste avant lui ;
//! - un suivant a heure souple part au segue de la ligne, mais jamais avant son heure (le moteur le lance a son heure meme si la ligne joue encore sa fin apres le
//!   segue).
//!
//! Le moteur pose ce point de depart dans le player (enchainement a l'echantillon) ; si le suivant n'etait pas pret au segue, il part des qu'il l'est, sans attendre
//! la fin de la ligne.

use radio_audio::TimeSpan;
use radio_contracts::{CuePointsDto, DateTime, ItemKind};

use crate::clock::DateTimeSpans;
use crate::playlist_model::{EntryTiming, PlaylistEntry};

/// Point de depart du suivant, en ms de fichier : segue, sinon cue-out (sinon fin du fichier), borne au [cue-in, cue-out].
pub fn next_start_ms(cues: &CuePointsDto, duration_ms: i32) -> i32 {
    let cue_out = cues.cue_out_ms.unwrap_or(duration_ms);
    cues.segue_ms.unwrap_or(cue_out).clamp(cues.cue_in_ms, cues.cue_in_ms.max(cue_out))
}

/// Temps d'antenne d'une ligne enchainee (ms) : du cue-in au depart du suivant ; 0 pour une ligne « Commande ».
pub fn line_ms(kind: ItemKind, file_path: Option<&str>, cues: &CuePointsDto, duration_ms: i32) -> i32 {
    if is_command(kind, file_path) {
        0
    } else {
        next_start_ms(cues, duration_ms).wrapping_sub(cues.cue_in_ms).max(0)
    }
}

/// Ligne « Commande » (ADR-0030) : jamais a l'antenne, 0 ms.
pub fn is_command(kind: ItemKind, file_path: Option<&str>) -> bool {
    kind == ItemKind::Command || file_path.is_some_and(|p| p.starts_with(PlaylistEntry::COMMAND_SCHEME))
}

/// Depart du suivant (ms depuis une origine commune, le debut de l'heure pour le generateur) : ligne partie a `line_start_ms`, de temps d'antenne `line_ms` ;
/// suivant enchaine, a heure fixe ou a heure souple (`next_at_ms` : son heure, depart d'ancre compris pour une heure fixe).
pub fn next_start_at_ms(line_start_ms: i64, line_ms: i64, next_timing: EntryTiming, next_at_ms: Option<i64>) -> i64 {
    match (next_timing, next_at_ms) {
        (EntryTiming::Hard, Some(hard)) => hard,
        (EntryTiming::Soft, Some(soft)) => (line_start_ms + line_ms).max(soft),
        _ => line_start_ms + line_ms,
    }
}

/// Meme regle en temps UTC (backtiming, poste).
pub fn next_start_at(line_start_utc: DateTime, line: TimeSpan, next_timing: EntryTiming, next_at_utc: Option<DateTime>) -> DateTime {
    let chained = line_start_utc.plus(line);
    match (next_timing, next_at_utc) {
        (EntryTiming::Hard, Some(hard)) => hard,
        (EntryTiming::Soft, Some(soft)) => {
            if chained > soft {
                chained
            } else {
                soft
            }
        }
        _ => chained,
    }
}

/// Temps d'antenne effectif d'une ligne suivie de `next` : instant de depart du suivant moins depart de la ligne. Sans suivant (fin de liste) : son temps
/// d'antenne enchaine. Une ligne « Commande » suivante ne compte pas : c'est la ligne jouable d'apres qui part, a la meme regle (l'appelant la passe en `next`).
pub fn effective(line: &PlaylistEntry, line_start_utc: DateTime, next: Option<&PlaylistEntry>) -> TimeSpan {
    let own = line.air_length();
    match next {
        None => own,
        Some(next) => next_start_at(line_start_utc, own, next.timing, next.imposed_start_utc()).since(line_start_utc),
    }
}
