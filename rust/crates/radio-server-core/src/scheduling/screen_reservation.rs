//! Porte de `ScreenReservation.cs`.

use std::collections::{HashMap, HashSet};

use chrono::TimeDelta;
use indexmap::{IndexMap, IndexSet};
use radio_automation::EntryTiming;
use radio_automation::actions::{ActionList, EventSchedule, PlayoutAction, ScheduledEvent};
use radio_contracts::{
    ConflictSeverity, DateTime, InsertPosition, ScheduleConflictDto, ScheduleConflictKind, TimeZone, schedule_conflict_text, text,
};

use super::log_generator::{HOUR_MS, PlannedEntry, day_hour};
use crate::grid_time::floor_hour;

/// Place d'un ecran dans l'heure par rapport a la ligne a l'antenne quand son evenement part (action InsertList, complement ADR-0020 du 2026-09-30) :
/// c'est la regle de `ServerActionHost.InsertListAsync`, reproduite pour projeter l'heure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScreenPlacement {
    /// Position Top, sans heure : l'ecran passe juste apres la ligne a l'antenne.
    AfterCurrent,
    /// Position Next (defaut, ecrans importes de mAirList) : l'ecran passe apres la ligne suivante, deja prechargee.
    #[default]
    AfterNext,
    /// Heure fixe (timing=Hard) : l'ecran part a son heure, ce qui joue est coupe en fondu.
    AtTime,
}

/// Un ecran (liste separee) insere dans une heure de la liste principale : ou il part (`offset_ms` depuis le debut de l'heure : instant de tir de
/// l'evenement, ou heure fixe), combien de temps il occupe (`length_ms` : duree planifiee de l'heure de l'ecran, ou sa duree cible quand l'ecran n'est pas
/// encore genere, `estimated`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ScreenBreak {
    pub log_list_id: i32,
    pub code: String,
    pub name: String,
    pub offset_ms: i32,
    pub length_ms: i32,
    pub placement: ScreenPlacement,
    pub estimated: bool,
}

/// Heure complete, ecrans compris (complement ADR-0011 du 2026-09-30) : une heure de la liste principale fait 60:00 **avec** les ecrans inseres par leurs
/// evenements. Le generateur place chaque ecran entre deux lignes au fil de la generation, avec la regle de l'action InsertList (position Next : apres la
/// ligne qui suit celle qui joue quand l'evenement part) : la fin de l'heure reserve tous les ecrans, un repere seulement ceux qui passeront avant lui. La
/// projection de l'heure ([`HourTiming`](super::log_generator::HourTiming)) applique la meme regle : les heures affichees au poste sont celles de
/// l'antenne, ecrans compris.
pub mod screen_timeline {
    use super::*;

    /// Ecrans utiles d'une heure : duree positive, depart dans l'heure, dans l'ordre de depart.
    pub fn normalize<'a>(screens: impl IntoIterator<Item = &'a ScreenBreak>) -> Vec<ScreenBreak> {
        let mut kept: Vec<ScreenBreak> = screens
            .into_iter()
            .filter(|s| s.length_ms > 0 && s.offset_ms < HOUR_MS)
            .cloned()
            .collect();
        kept.sort_by(|a, b| a.offset_ms.cmp(&b.offset_ms).then_with(|| text::cmp_ordinal(&a.code, &b.code)));
        kept
    }

    /// Temps d'antenne total des ecrans.
    pub fn total(screens: &[ScreenBreak]) -> i32 {
        saturate(screens.iter().filter(|s| s.length_ms > 0).map(|s| i64::from(s.length_ms)).sum())
    }
}

/// `(int)Math.Min(int.MaxValue, …)`
pub(crate) fn saturate(ms: i64) -> i32 {
    ms.min(i32::MAX.into()) as i32
}

/// Une liste separee telle que le calcul des ecrans la voit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenList {
    pub id: i32,
    pub code: String,
    pub name: String,
    pub target_ms: Option<i32>,
}

/// Une insertion d'ecran par un evenement : sa planification, la position et le timing de l'action InsertList.
#[derive(Debug, Clone)]
pub struct ScreenInsertion {
    pub list_code: String,
    pub schedule: EventSchedule,
    pub position: InsertPosition,
    pub timing: EntryTiming,
    pub offset_seconds: i32,
    pub event_name: String,
}

/// Ecrans de chaque heure principale, et ecrans planifies qu'aucun evenement n'insere (conflit « Écran non inséré »).
#[derive(Debug, Clone, Default)]
pub struct ScreenPlan {
    pub by_hour: HashMap<DateTime, Vec<ScreenBreak>>,
    pub not_inserted: HashMap<DateTime, Vec<ScreenList>>,
}

impl ScreenPlan {
    /// Ecrans reserves dans l'heure principale ; `integrated` : listes dont les lignes sont deja dans l'heure (creneau Ecran, complement ADR-0011 du
    /// 2026-09-30) — leur evenement ne les insere pas, leur place n'est pas reservee une seconde fois.
    pub fn for_hour(&self, hour_start_utc: DateTime, integrated: &[i32]) -> Vec<ScreenBreak> {
        let screens = self.by_hour.get(&hour_start_utc).map_or(&[][..], Vec::as_slice);
        screen_timeline::normalize(screens.iter().filter(|s| !integrated.contains(&s.log_list_id)))
    }

    /// Conflits de l'heure principale : un ecran planifie sans evenement d'insertion (sauf s'il est integre dans l'heure par un creneau Ecran).
    pub fn conflicts(&self, hour_start_utc: DateTime, tz: TimeZone, integrated: &[i32]) -> Vec<ScheduleConflictDto> {
        let kind = ScheduleConflictKind::ScreenNotInserted;
        let severity = ConflictSeverity::Warning;
        let local = hour_start_utc.in_zone(tz);
        let lists = self.not_inserted.get(&hour_start_utc).map_or(&[][..], Vec::as_slice);
        let conflict = |l: &ScreenList| ScheduleConflictDto {
            kind,
            severity,
            hour_start_utc,
            position: None,
            message: format!(
                "L'écran « {} » est planifié {} mais aucun événement ne l'insère à l'antenne : il ne passera pas et sa place n'est pas réservée dans l'heure.",
                l.name,
                day_hour(local)
            ),
            advice: Some(schedule_conflict_text::default_advice(kind, Some(severity))),
            detail: Some(format!(
                "liste {} (#{}) · aucun événement actif avec « InsertList list={} »",
                l.code, l.id, l.code
            )),
        };
        lists.iter().filter(|l| !integrated.contains(&l.id)).map(conflict).collect()
    }
}

/// Heure generee d'un ecran vue par [`screen_planner::plan`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScreenHourSize {
    pub planned_ms: i32,
    pub entries: usize,
}

/// Ecrans de chaque heure de la liste principale (complement ADR-0020 du 2026-09-30), sans base : l'evenement fait foi. Une liste est inseree a l'heure H si
/// l'un de ses evenements actifs (action InsertList, directe ou dans une liste d'actions appelee par RunList) a une heure nominale dans H — c'est l'heure
/// que l'action lit (`InsertListAsync` prend l'heure de l'heure nominale). Sa duree : l'heure de l'ecran si elle est generee (vide = rien d'insere, 0),
/// sinon la duree cible de la liste si sa grille a une horloge a H. Une liste sans aucun evenement n'est jamais inseree : si elle a une heure planifiee non
/// vide, l'heure principale le signale.
pub mod screen_planner {
    use super::*;

    /// - `lists` : listes separees de la station ;
    /// - `insertions` : insertions trouvees dans les evenements actifs ;
    /// - `screen_hours` : heures generees des ecrans, par (liste, heure) ;
    /// - `has_clock` : la grille de la liste a-t-elle une horloge a cette heure (duree cible d'un ecran pas encore genere).
    pub fn plan(
        hours: &[DateTime],
        tz: TimeZone,
        lists: &[ScreenList],
        insertions: &[ScreenInsertion],
        screen_hours: &HashMap<(i32, DateTime), ScreenHourSize>,
        has_clock: impl Fn(i32, DateTime) -> bool,
    ) -> ScreenPlan {
        let mut plan = ScreenPlan::default();
        let (Some(lo), Some(hi)) = (hours.iter().min().copied(), hours.iter().max().map(|h| *h + TimeDelta::hours(1))) else {
            return plan;
        };
        let wanted: IndexSet<DateTime> = hours.iter().copied().collect();
        for list in lists {
            let mine: Vec<&ScreenInsertion> = insertions
                .iter()
                .filter(|i| text::eq_ignore_case(i.list_code.trim(), &list.code))
                .collect();
            if mine.is_empty() {
                for h in &wanted {
                    if screen_hours.get(&(list.id, *h)).is_some_and(|s| s.entries > 0) {
                        plan.not_inserted.entry(*h).or_default().push(list.clone());
                    }
                }
                continue;
            }
            // Une seule insertion par heure et par liste : InsertList ne charge l'heure de l'ecran qu'une fois (etat charge ensuite).
            let mut by_hour: IndexMap<DateTime, (i32, ScreenPlacement)> = IndexMap::new();
            for ins in mine {
                for nominal in nominals(&ins.schedule, lo, hi, tz) {
                    let hour = floor_hour(nominal);
                    if !wanted.contains(&hour) {
                        continue;
                    }
                    let at = place(ins, nominal, hour);
                    let known = by_hour.entry(hour).or_insert(at);
                    if at.0 < known.0 {
                        *known = at;
                    }
                }
            }
            for (hour, (offset_ms, placement)) in by_hour {
                let (length_ms, estimated) = match (screen_hours.get(&(list.id, hour)), list.target_ms) {
                    (Some(s), _) => (if s.entries > 0 { s.planned_ms.max(0) } else { 0 }, false),
                    (None, Some(target)) if target > 0 && has_clock(list.id, hour) => (target, true),
                    _ => (0, false),
                };
                if length_ms > 0 {
                    plan.by_hour.entry(hour).or_default().push(ScreenBreak {
                        log_list_id: list.id,
                        code: list.code.clone(),
                        name: list.name.clone(),
                        offset_ms,
                        length_ms,
                        placement,
                        estimated,
                    });
                }
            }
        }
        plan
    }

    /// Instant de depart et place de l'ecran dans l'heure : heure fixe (heure nominale + decalage), sinon instant de tir (avance comprise).
    fn place(ins: &ScreenInsertion, nominal_utc: DateTime, hour_start_utc: DateTime) -> (i32, ScreenPlacement) {
        let offset = |at: DateTime| (at - hour_start_utc).num_milliseconds().clamp(0, HOUR_MS.into()) as i32;
        if ins.timing == EntryTiming::Hard {
            return (
                offset(nominal_utc + TimeDelta::seconds(ins.offset_seconds.into())),
                ScreenPlacement::AtTime,
            );
        }
        let placement = if ins.position == InsertPosition::Top {
            ScreenPlacement::AfterCurrent
        } else {
            ScreenPlacement::AfterNext
        };
        (offset(ins.schedule.fire_time_utc(nominal_utc)), placement)
    }

    /// Heures nominales de l'evenement dans [lo, hi[. Minutes illisibles : aucune (l'evenement ne part pas non plus a l'antenne).
    pub fn nominals(schedule: &EventSchedule, lo: DateTime, hi: DateTime, tz: TimeZone) -> impl Iterator<Item = DateTime> {
        let next = move |after: DateTime| schedule.next_nominal_utc(after, tz).ok().flatten().filter(|n| *n < hi);
        std::iter::successors(next(lo - TimeDelta::nanoseconds(100)), move |n| next(*n)).take(100_000)
    }

    /// Insertions d'ecran des evenements actifs : chaque action InsertList, directe ou dans une liste d'actions nommee appelee par RunList (un niveau).
    /// `named_lists` : par nom, en majuscules ([`text::upper`]).
    pub fn from_events(events: &[ScheduledEvent], named_lists: &HashMap<String, ActionList>) -> Vec<ScreenInsertion> {
        let mut result = Vec::new();
        for ev in events.iter().filter(|e| e.is_enabled) {
            for action in &ev.actions.actions {
                let named = match action {
                    PlayoutAction::RunList { name } => named_lists.get(&text::upper(name)),
                    _ => None,
                };
                for a in named.map_or(std::slice::from_ref(action), |l| &l.actions) {
                    if let PlayoutAction::InsertList {
                        list,
                        position,
                        timing,
                        offset_seconds,
                    } = a
                    {
                        result.push(ScreenInsertion {
                            list_code: text::upper(list.trim()),
                            schedule: ev.schedule.clone(),
                            position: *position,
                            timing: *timing,
                            offset_seconds: *offset_seconds,
                            event_name: ev.name.clone(),
                        });
                    }
                }
            }
        }
        result
    }
}

/// Heure d'un ecran (liste separee) telle qu'un creneau Ecran la recopie dans l'heure principale (complement ADR-0011 du 2026-09-30, ecrans dans l'heure) :
/// liste, code, nom (libelle du groupe), lignes dans l'ordre (vide = heure sans ligne), etat de l'heure (1 = deja inseree a l'antenne par son evenement ou
/// chargee : jamais recopiee). `edited_by` / `edited_at_utc` : auteur et date de sa derniere retouche a la main (`None` si generee telle quelle).
#[derive(Debug, Clone, Default)]
pub struct ScreenHour {
    pub list_id: i32,
    pub code: String,
    pub name: String,
    pub entries: Vec<PlannedEntry>,
    pub state: i32,
    pub edited_by: Option<String>,
    pub edited_at_utc: Option<DateTime>,
}

impl ScreenHour {
    pub fn air_ms(&self) -> i32 {
        saturate(self.entries.iter().map(|e| i64::from(e.air_length_ms)).sum())
    }
}

/// Ecrans integres dans les heures principales par les creneaux Ecran (complement ADR-0011 du 2026-09-30) : copie des lignes de l'ecran, et mise a jour des
/// copies quand l'ecran est regenere ou edite apres la principale (les copies suivent toujours leur ecran).
pub mod screen_integration {
    use super::*;

    /// Etat d'une heure d'ecran integree a l'heure principale (`LogHourRow::state`).
    pub const INTEGRATED_STATE: i32 = 2;

    /// Copies des lignes de l'ecran pour l'heure principale : la premiere porte l'heure du creneau (`timing`, a `fixed_at_utc`), les suivantes enchainent ;
    /// chaque copie est marquee de sa liste et du nom du groupe.
    pub fn copy(screen: &ScreenHour, timing: EntryTiming, fixed_at_utc: Option<DateTime>, clock_slot_id: Option<i32>) -> Vec<PlannedEntry> {
        let mut list: Vec<PlannedEntry> = screen
            .entries
            .iter()
            .map(|e| e.copy_for_screen(screen.list_id, &screen.name, clock_slot_id))
            .collect();
        if let Some(first) = list.first_mut()
            && timing != EntryTiming::Normal
            && fixed_at_utc.is_some()
        {
            first.timing = timing;
            first.fixed_time_utc = fixed_at_utc;
        }
        list
    }

    /// Memes lignes, dans le meme ordre (element, fichier, marqueurs, libelles) : la copie est a jour.
    pub fn same_content<'a>(copies: impl ExactSizeIterator<Item = &'a PlannedEntry>, screen: &[PlannedEntry]) -> bool {
        copies.len() == screen.len()
            && copies.zip(screen).all(|(a, b)| {
                a.media_item_id == b.media_item_id
                    && a.file_path == b.file_path
                    && a.title == b.title
                    && a.cues == b.cues
                    && a.duration_ms == b.duration_ms
                    && a.source_label == b.source_label
            })
    }

    /// Remplace les copies d'un ecran dans les lignes d'une heure principale par ses lignes actuelles (a la place de la premiere copie, meme heure fixe) ;
    /// ecran absent, vide ou deja passe a l'antenne : les copies sont retirees sans deplacer leur heure sur une autre ligne (jamais de repere orphelin).
    /// Retourne vrai si les lignes ont change.
    pub fn refresh(lines: &mut Vec<PlannedEntry>, list_id: i32, screen: Option<&ScreenHour>) -> bool {
        let is_copy = |e: &PlannedEntry| e.screen_list_id == Some(list_id);
        let Some(first) = lines.iter().position(is_copy) else {
            return false;
        };
        let screen = screen.filter(|s| s.state != 1 && !s.entries.is_empty());
        if let Some(screen) = screen {
            let old: Vec<&PlannedEntry> = lines.iter().filter(|e| is_copy(e)).collect();
            if same_content(old.into_iter(), &screen.entries) {
                // Nom de liste change : le libelle du groupe suit.
                let mut renamed = false;
                for e in lines
                    .iter_mut()
                    .filter(|e| is_copy(e) && e.screen_name.as_ref() != Some(&screen.name))
                {
                    e.screen_name = Some(screen.name.clone());
                    renamed = true;
                }
                return renamed;
            }
        }
        let head = &lines[first];
        let (timing, fixed_at, slot) = (head.timing, head.fixed_time_utc, head.clock_slot_id);
        lines.retain(|e| !is_copy(e));
        if let Some(screen) = screen {
            let at = first.min(lines.len());
            lines.splice(at..at, copy(screen, timing, fixed_at, slot));
        }
        true
    }

    /// Listes dont l'heure porte les lignes recopiees, dans l'ordre de l'heure.
    pub fn integrated_lists(lines: impl IntoIterator<Item = Option<i32>>) -> Vec<i32> {
        lines.into_iter().flatten().collect::<IndexSet<i32>>().into_iter().collect()
    }

    /// Listes qu'une horloge integre par ses creneaux Ecran.
    pub fn slot_lists(slots: &[radio_server_data::ClockSlot]) -> HashSet<i32> {
        slots
            .iter()
            .filter(|s| s.kind == radio_contracts::ClockSlotKind::ListInsert)
            .filter_map(|s| s.log_list_id)
            .collect()
    }
}
