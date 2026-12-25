//! Porte de `Backtiming.cs`.
//!
//! Projette l'heure de depart de chaque element a venir a partir de l'element en cours, applique les heures fixes (hard : coupe / soft : attend la fin) et remonte
//! les conflits, sans jamais les masquer. Pure : ne touche pas a l'audio, et depuis le complement ADR-0011 du 2026-09-27 ne reordonne plus rien (fin de l'auto
//! float) : l'ordre de la playlist fait foi. Ce qui ne demarre pas avant une heure fixe est annonce (Overflow) : saute a l'heure, ou joue apres elle s'il a ete insere
//! a la main. Appelee sous le verrou de la playlist.

use radio_audio::TimeSpan;
use radio_contracts::{DateTime, TimeZone};

use crate::air_time;
use crate::clock::{DateTimeSpans, hms, local_hms, mm_ss};
use crate::playlist_model::{BacktimingConflict, BacktimingResult, ConflictKind, EntryOrigin, EntryStatus, EntryTiming, PlaylistRow};

#[derive(Clone, Copy, Debug)]
pub struct BacktimingOptions {
    /// Un trou inferieur a cette valeur avant une heure fixe n'est pas signale.
    pub gap_tolerance: TimeSpan,
    /// Une coupure inferieure a cette valeur n'est pas signalee.
    pub truncation_tolerance: TimeSpan,
    /// Fuseau des heures ecrites dans les messages (heure locale de la station).
    pub time_zone: TimeZone,
}

impl Default for BacktimingOptions {
    fn default() -> Self {
        BacktimingOptions {
            gap_tolerance: TimeSpan::from_secs(1),
            truncation_tolerance: TimeSpan::from_millis(500),
            time_zone: TimeZone::UTC,
        }
    }
}

/// Ce que la projection lit d'une ligne, releve en un seul acces.
struct Row {
    id: i64,
    title: String,
    is_command: bool,
    origin: EntryOrigin,
    timing: EntryTiming,
    /// Depart d'une heure fixe, avance d'ancre comprise ; `None` si la ligne n'a pas d'heure fixe.
    hard: Option<DateTime>,
    soft: Option<DateTime>,
    imposed: Option<DateTime>,
    air: TimeSpan,
    /// Depart projete.
    start: DateTime,
}

/// `current_remaining` : temps avant le depart du suivant de la ligne a l'antenne ; `None` = son temps d'antenne entier. Ecrit l'heure prevue
/// (`scheduled_at_utc`) des lignes en attente.
pub fn compute<E: PlaylistRow>(
    entries: &mut [E],
    now_utc: DateTime,
    current_remaining: Option<TimeSpan>,
    options: &BacktimingOptions,
) -> BacktimingResult {
    let tz = options.time_zone;
    let mut conflicts = Vec::new();

    // Point de depart : fin (au sens "depart du suivant") de l'element en cours, sinon maintenant.
    let mut t = now_utc;
    let mut offset = TimeSpan::ZERO;
    // Debut du segment courant : l'element a l'antenne (fin = t) ou la derniere heure fixe (fin = son depart + sa duree).
    let mut anchor: Option<(i64, String)> = None;
    if let Some(playing) = entries.iter().find(|e| e.read(|e| e.status == EntryStatus::Playing)) {
        playing.read(|e| {
            t = now_utc.plus(current_remaining.unwrap_or(e.air_length()));
            if let (Some(scheduled), Some(started)) = (e.scheduled_at_utc, e.started_at_utc) {
                offset = started.since(scheduled);
            }
            anchor = Some((e.id, e.title.clone()));
        });
    }
    let mut anchor_end = t;

    // Depart de chaque ligne : la regle unique du temps d'antenne (air_time::next_start_at), a partir de l'enchainement de la precedente.
    let mut line_start = t;
    let mut line_air = TimeSpan::ZERO; // la ligne a l'antenne enchaine a t
    let mut segment: Vec<Row> = Vec::new(); // lignes en attente depuis le debut du segment
    let mut any_pending = false;
    for entry in entries {
        if !entry.read(|e| e.is_pending()) {
            continue;
        }
        any_pending = true;
        let mut row = entry.read(|e| {
            let hard = e.hard_start_utc().filter(|_| e.timing == EntryTiming::Hard);
            Row {
                id: e.id,
                title: e.title.clone(),
                is_command: e.is_command(),
                origin: e.origin,
                timing: e.timing,
                hard,
                soft: e.fixed_time_utc.filter(|_| e.timing == EntryTiming::Soft),
                imposed: e.imposed_start_utc(),
                air: e.air_length(),
                start: t,
            }
        });
        if let Some(at) = row.hard.filter(|_| row.is_command) {
            // Commande a heure fixe : executee a son heure sans prendre l'antenne, ce n'est pas une barriere pour la projection.
            entry.write(|e| e.scheduled_at_utc = Some(at));
            continue;
        }
        let cursor = line_start.plus(line_air); // enchainement de la ligne precedente
        if let Some(hard) = row.hard {
            if cursor > hard {
                // Ce qui ne demarre pas avant l'heure fixe n'aura pas lieu avant elle ; le dernier element parti avant elle est coupe.
                for x in segment
                    .iter()
                    .filter(|x| !x.is_command && x.origin != EntryOrigin::Filler && x.start >= hard)
                {
                    let fate = if x.origin == EntryOrigin::Manual {
                        "inséré à la main, il passera juste après"
                    } else {
                        "il sera sauté à l'heure"
                    };
                    conflicts.push(BacktimingConflict {
                        kind: ConflictKind::Overflow,
                        entry_id: x.id,
                        message: format!(
                            "« {} » ne démarrera pas avant l'heure fixe {} : {fate}",
                            x.title,
                            local_hms(hard, tz)
                        ),
                        amount: x.start.since(hard),
                    });
                }
                let cut_one = segment.iter().rev().find(|x| !x.is_command && x.start < hard);
                let cut_end = cut_one.map_or(anchor_end, |x| x.start.plus(x.air));
                let cut = cut_end.since(hard);
                let cut_one = cut_one
                    .map(|x| (x.id, x.title.as_str()))
                    .or(anchor.as_ref().map(|(id, title)| (*id, title.as_str())));
                if let Some((id, title)) = cut_one.filter(|_| cut > options.truncation_tolerance) {
                    conflicts.push(BacktimingConflict {
                        kind: ConflictKind::Truncation,
                        entry_id: id,
                        message: format!("« {title} » sera coupé de {} par l'heure fixe {}", length(cut), local_hms(hard, tz)),
                        amount: cut,
                    });
                }
            } else {
                gap(&mut conflicts, row.id, hard.since(cursor), "fixe", hard, options);
            }
            segment.clear();
            anchor = Some((row.id, row.title.clone()));
            anchor_end = hard.plus(row.air);
        } else if let Some(soft) = row.soft.filter(|soft| cursor < *soft) {
            gap(&mut conflicts, row.id, soft.since(cursor), "souple", soft, options);
        }
        row.start = air_time::next_start_at(line_start, line_air, row.timing, row.imposed);
        entry.write(|e| e.scheduled_at_utc = Some(row.start));
        line_start = row.start;
        line_air = row.air;
        if row.hard.is_none() {
            segment.push(row);
        }
    }

    BacktimingResult {
        conflicts,
        offset_from_schedule: offset,
        end_of_playlist_utc: any_pending.then(|| line_start.plus(line_air)),
    }
}

fn gap(conflicts: &mut Vec<BacktimingConflict>, id: i64, gap: TimeSpan, kind: &str, at: DateTime, options: &BacktimingOptions) {
    if gap > options.gap_tolerance {
        conflicts.push(BacktimingConflict {
            kind: ConflictKind::Gap,
            entry_id: id,
            message: format!("Trou de {} avant l'heure {kind} {}", length(gap), local_hms(at, options.time_zone)),
            amount: gap,
        });
    }
}

fn length(t: TimeSpan) -> String {
    if t >= TimeSpan::from_secs(3600) { hms(t) } else { mm_ss(t) }
}
