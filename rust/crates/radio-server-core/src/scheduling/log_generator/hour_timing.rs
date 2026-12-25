//! Calcul de duree d'une heure, partage par la generation et l'editeur.

use radio_audio::TimeSpan;
use radio_automation::{EntryTiming, air_time};
use radio_contracts::{ConflictSeverity, DateTime, ScheduleConflictDto, ScheduleConflictKind, TimeZone};

use super::planned_entry::PlannedEntry;
use crate::scheduling::dotnet::{fmt_ms, hms};
use crate::scheduling::screen_reservation::{ScreenBreak, ScreenPlacement, screen_timeline};

pub const HOUR_MS: i32 = 3_600_000;

/// Calcul de duree d'une heure : heures projetees, reperes (coupure / trou), duree totale. Les conflits sont ecrits en heure locale de la station (`tz`) et en
/// mots d'operateur ; jamais d'UTC.
#[derive(Debug, Clone, Copy)]
pub struct HourTiming<'a> {
    pub hour_start_utc: DateTime,
    pub tolerance: TimeSpan,
    pub target_ms: i32,
    pub tz: TimeZone,
    /// Liste principale (complement ADR-0011 du 2026-09-30) : ecrans inseres dans l'heure par leurs evenements ; ils prennent leur place entre les lignes
    /// comme a l'antenne ([`ScreenPlacement`]) et comptent dans la duree de l'heure : la fenetre du top (−5 s / +10 s) s'applique au total, ecrans compris.
    pub screens: &'a [ScreenBreak],
    /// Depart de la premiere ligne (suite d'une heure deja a l'antenne, complement ADR-0011 du 2026-11-08) ; 0 = le debut de l'heure. La duree planifiee
    /// reste mesuree depuis le debut de l'heure.
    pub start_ms: i64,
    /// Faux : les lignes s'arretent avant une ligne gardee a l'antenne (suite bornee) : la fin de l'heure ne se juge pas ici, aucun conflit de duree d'heure.
    pub measure_end: bool,
}

/// Une ligne ou un ecran en cours de projection : depart et temps d'antenne ; le suivant part selon [`air_time::next_start_at_ms`].
#[derive(Default)]
struct Projected {
    start: i64,
    ms: i64,
    /// Depart et fin de la derniere ligne de l'heure, hors ecrans.
    main_start: i64,
    main_end: i64,
}

impl<'a> HourTiming<'a> {
    pub fn new(hour_start_utc: DateTime, tolerance: TimeSpan) -> Self {
        HourTiming {
            hour_start_utc,
            tolerance,
            target_ms: HOUR_MS,
            tz: TimeZone::UTC,
            screens: &[],
            start_ms: 0,
            measure_end: true,
        }
    }

    pub fn tz(self, tz: TimeZone) -> Self {
        HourTiming { tz, ..self }
    }

    pub fn target_ms(self, target_ms: i32) -> Self {
        HourTiming { target_ms, ..self }
    }

    pub fn screens(self, screens: &'a [ScreenBreak]) -> Self {
        HourTiming { screens, ..self }
    }

    /// Recalcule `scheduled_at_utc` de chaque ligne et ajoute les conflits de duree. Retourne (duree planifiee, ecart a la cible).
    pub fn apply(&self, entries: &mut [PlannedEntry], conflicts: &mut Vec<ScheduleConflictDto>) -> (i32, i32) {
        let tol = self.tolerance.ticks() / TimeSpan::TICKS_PER_MILLISECOND;
        let tol_text = format!("tolérance {} s", crate::scheduling::dotnet::whole(self.tolerance.total_seconds()));
        let mut pending = screen_timeline::normalize(self.screens);
        let screens_ms = screen_timeline::total(&pending);
        let mut p = Projected {
            start: self.start_ms.max(0),
            ..Projected::default()
        };
        for i in 0..entries.len() {
            if i > 0 {
                place_screens(&mut pending, &mut p, false);
            }
            let t = p.start + p.ms;
            let e = &entries[i];
            let fixed = e.fixed_time_utc.filter(|_| e.timing != EntryTiming::Normal);
            let offset = fixed.map(|f| (f - self.hour_start_utc).num_milliseconds());
            if let (Some(fixed), Some(offset)) = (fixed, offset) {
                self.check_marker(entries, i, fixed, offset, t, tol, &tol_text, conflicts);
            }
            let e = &mut entries[i];
            p.start = air_time::next_start_at_ms(p.start, p.ms, e.timing, offset);
            p.ms = e.air_length_ms.into();
            e.scheduled_at_utc = self.hour_start_utc.add_ms(p.start);
            p.main_start = p.start;
            p.main_end = p.start + p.ms;
        }
        // Ecrans qui n'ont pas encore trouve leur place : ils passent apres la derniere ligne, avant le top (ils comptent dans l'heure).
        place_screens(&mut pending, &mut p, true);
        let t = p.start + p.ms;
        let delta = t - i64::from(self.target_ms);
        if self.measure_end {
            conflicts.extend(self.check_length(entries.len(), t, delta, tol, &tol_text, screens_ms));
        }
        (t.min(i32::MAX.into()) as i32, delta.clamp(i32::MIN.into(), i32::MAX.into()) as i32)
    }

    /// Ligne `i` a heure fixe ou souple : la precedente deborde sur elle, ou laisse un trou devant.
    #[allow(clippy::too_many_arguments)]
    fn check_marker(
        &self,
        entries: &[PlannedEntry],
        i: usize,
        fixed: DateTime,
        offset: i64,
        t: i64,
        tol: i64,
        tol_text: &str,
        conflicts: &mut Vec<ScheduleConflictDto>,
    ) {
        let hard = entries[i].timing == EntryTiming::Hard;
        let kind = if hard { "fixe" } else { "souple" };
        let at = hms(fixed.in_zone(self.tz));
        let position = i + 1;
        let conflict = |kind, severity, message: String, advice: &str, detail: String| ScheduleConflictDto {
            kind,
            severity,
            hour_start_utc: self.hour_start_utc,
            position: Some(i as i32),
            message,
            advice: Some(advice.to_owned()),
            detail: Some(detail),
        };
        let found = if t > offset + tol {
            let previous = if i > 0 {
                entries[i - 1].name()
            } else {
                "Le titre avant le repère".to_owned()
            };
            let over = fmt_ms(t - offset);
            let detail = format!(
                "repère {kind} à +{} ({at}) · fin du précédent à +{} · débordement {over} · {tol_text} · position {position}",
                fmt_ms(offset),
                fmt_ms(t)
            );
            if hard {
                conflict(
                    ScheduleConflictKind::MarkerOverrun,
                    ConflictSeverity::Warning,
                    format!("{previous} déborde de {over} sur le repère fixe de {at} : il sera coupé en fondu."),
                    "Réduisez le remplissage avant ce repère, ou déplacez le repère dans l'onglet HORLOGES.",
                    detail,
                )
            } else {
                conflict(
                    ScheduleConflictKind::MarkerOverrun,
                    ConflictSeverity::Info,
                    format!("{previous} déborde de {over} sur le repère souple de {at} : le repère sera décalé de {over}."),
                    "Rien d'obligatoire : un repère souple attend la fin du titre. Réduisez le remplissage si l'heure doit être tenue.",
                    detail,
                )
            }
        } else if t < offset - tol {
            let gap = fmt_ms(offset - t);
            conflict(
                ScheduleConflictKind::MarkerGap,
                ConflictSeverity::Error,
                format!(
                    "Rien n'est prévu pendant {gap} avant le repère {kind} de {at} : silence à l'antenne {}.",
                    if hard {
                        "jusqu'au repère"
                    } else {
                        "si le repère attend son heure"
                    }
                ),
                if hard {
                    "Ajoutez un titre ou un remplissage avant le repère, ou déplacez le repère dans l'onglet HORLOGES."
                } else {
                    "Ajoutez un titre ou un remplissage avant le repère, ou retirez l'heure du repère (simple enchaînement)."
                },
                format!(
                    "repère {kind} à +{} ({at}) · fin du précédent à +{} · trou {gap} · {tol_text} · position {position}",
                    fmt_ms(offset),
                    fmt_ms(t)
                ),
            )
        } else {
            return;
        };
        conflicts.push(found);
    }

    /// L'heure deborde de sa cible, ou ne l'atteint pas.
    fn check_length(&self, count: usize, t: i64, delta: i64, tol: i64, tol_text: &str, screens_ms: i32) -> Option<ScheduleConflictDto> {
        let hour = self.target_ms == HOUR_MS; // un ecran pub (liste avec duree cible) se mesure sur sa cible
        let with_screens = hour && screens_ms > 0;
        let (kind, severity) = if delta > tol {
            (
                ScheduleConflictKind::HourOverrun,
                if delta > 180_000 {
                    ConflictSeverity::Warning
                } else {
                    ConflictSeverity::Info
                },
            )
        } else if delta < -tol {
            (
                ScheduleConflictKind::HourUnderrun,
                if hour { ConflictSeverity::Error } else { ConflictSeverity::Warning },
            )
        } else {
            return None;
        };
        let target = if hour { "60:00".to_owned() } else { fmt_ms(self.target_ms.into()) };
        let gap = fmt_ms(delta.abs());
        let (message, advice) = match (kind == ScheduleConflictKind::HourOverrun, hour) {
            (true, true) => (
                format!(
                    "{} dépasse 60:00 de {gap} : le dernier titre sera coupé par le repère de l'heure suivante ou la décalera.",
                    if with_screens {
                        "L'heure planifiée, écrans compris,"
                    } else {
                        "L'heure planifiée"
                    }
                ),
                "Retirez un titre ou raccourcissez un remplissage ; sinon l'antenne coupera en fondu au top de l'heure suivante.",
            ),
            (true, false) => (
                format!("L'écran planifié dépasse sa durée cible de {target} de {gap} : le dernier spot sera coupé ou décalera la suite."),
                "Retirez un spot ou raccourcissez le remplissage de l'écran.",
            ),
            (false, true) => (
                format!(
                    "Il manque {gap} pour arriver à 60:00{} : l'heure suivante partira en avance, ou un silence apparaîtra si un repère attend son heure.",
                    if with_screens { " (écrans compris)" } else { "" }
                ),
                "Ajoutez un titre, ou un remplissage automatique en fin d'horloge.",
            ),
            (false, false) => (
                format!("Il manque {gap} pour arriver à la durée cible de l'écran ({target}) : l'antenne reprendra plus tôt que prévu."),
                "Réservez plus de spots pour cet écran, ou ajoutez un remplissage dans son horloge.",
            ),
        };
        let screens = if with_screens {
            format!(" dont écrans {}", fmt_ms(screens_ms.into()))
        } else {
            String::new()
        };
        let sign = if delta >= 0 { "+" } else { "−" };
        // Une heure sans ligne : pas de position pour un manque, -1 pour un debordement (ecrans seuls), comme la version C#.
        let position = if count == 0 && kind == ScheduleConflictKind::HourUnderrun {
            None
        } else {
            Some(count as i32 - 1)
        };
        Some(ScheduleConflictDto {
            kind,
            severity,
            hour_start_utc: self.hour_start_utc,
            position,
            message,
            advice: Some(advice.to_owned()),
            detail: Some(format!(
                "planifié {}{screens} · cible {target} · écart {sign}{gap} · {tol_text}",
                fmt_ms(t)
            )),
        })
    }
}

/// Place les ecrans dus entre la ligne precedente et la suivante, comme l'action InsertList les insere a l'antenne : en position Next (defaut) l'ecran passe
/// apres la ligne suivante de celle qui joue quand il part, donc ici quand il est parti avant le debut de la derniere ligne placee ; en position Top apres la
/// ligne qui joue, donc quand il est parti avant sa fin ; a heure fixe, a son heure (la ligne qui joue est coupee). `at_end` : apres la derniere ligne de
/// l'heure, tout ce qui reste passe.
fn place_screens(pending: &mut Vec<ScreenBreak>, p: &mut Projected, at_end: bool) {
    pending.retain(|s| {
        let offset = i64::from(s.offset_ms);
        if !at_end
            && offset
                >= if s.placement == ScreenPlacement::AfterNext {
                    p.main_start
                } else {
                    p.main_end
                }
        {
            return true;
        }
        p.start = if s.placement == ScreenPlacement::AtTime && !at_end {
            p.start
                .max(air_time::next_start_at_ms(p.start, p.ms, EntryTiming::Hard, Some(offset)))
        } else {
            p.start + p.ms
        };
        p.ms = s.length_ms.into();
        false
    });
}
