//! Ecrans inseres dans les heures principales (complement ADR-0011 / ADR-0020 du 2026-09-30).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use chrono::TimeDelta;
use radio_automation::actions::{ActionList, EventSchedule, ScheduledEvent};
use radio_contracts::{
    ConflictSeverity, DateTime, LogListDto, ScheduleConflictDto, ScheduleConflictKind, ScheduleKind, TimeZone, schedule_conflict_text, text,
};
use radio_server_data::{
    ActionListRow, DbError, EventRow, GridAssignment, GridException, LogHourRow, LogList, RadioDbContext, RotationRules, Station, list,
    params, transaction,
};

use super::SchedulingService;
use super::log_editing::{free_hour_duration, tolerance};
use super::stored_hour::StoredHour;
use crate::error::CoreError;
use crate::grid_time::find_time_zone;
use crate::scheduling::catalog::MediaCatalog;
use crate::scheduling::dotnet::{dm, hm};
use crate::scheduling::error::Result;
use crate::scheduling::grid_resolver::GridResolver;
use crate::scheduling::log_generator::{HourTiming, PlannedEntry};
use crate::scheduling::scheduling_mapping as mapping;
use crate::scheduling::screen_reservation::{
    ScreenHour, ScreenHourSize, ScreenList, ScreenPlan, screen_integration, screen_planner, screen_timeline,
};

/// Heures des ecrans, par (liste, heure).
pub(super) type ScreenHours = HashMap<(i32, DateTime), Arc<ScreenHour>>;

/// Heure principale planifiee, dans une periode.
const PLANNED_MAIN: &str = "`StationId` = ? AND `LogListId` = 0 AND `State` = 0 AND `HourStartUtc` >= ? AND `HourStartUtc` < ?";

impl SchedulingService {
    /// Recalcule la duree des heures principales planifiees (non chargees) de [from, to[ avec les ecrans actuels, sans en changer la version : heures projetees,
    /// duree, ecart, conflits de duree et d'ecran. Les copies des ecrans integres par un creneau Ecran suivent leur ecran (regenere ou edite apres la principale :
    /// lignes remplacees ; ecran disparu : copies retirees, c'est ecrit) ; les autres lignes ne changent pas. Appele apres la generation ou l'edition d'un ecran :
    /// l'ecart affiche au poste dit alors la verite.
    pub async fn retime_main_hours(
        &self,
        station_id: i32,
        from_utc: DateTime,
        to_utc: DateTime,
        except: &HashSet<DateTime>,
    ) -> Result<usize> {
        retime_main_hours(&mut self.db.context(), station_id, from_utc, to_utc, except, (self.now)()).await
    }
}

fn to_event(row: EventRow) -> Option<ScheduledEvent> {
    let mut actions = ActionList::from_xml(&row.actions_xml).ok()?;
    actions.name.get_or_insert_with(|| row.name.clone());
    Some(ScheduledEvent {
        id: row.id,
        name: row.name,
        is_enabled: row.is_enabled,
        schedule: EventSchedule {
            kind: ScheduleKind::from_value(row.schedule_kind),
            once_local: row.once_local,
            days_mask: row.days_mask,
            hours_mask: row.hours_mask,
            minutes: row.minutes,
            second: row.second,
            from_date: row.from_date,
            to_date: row.to_date,
            lead_seconds: row.lead_seconds,
        },
        actions,
    })
}

/// De la premiere heure a la fin de la derniere ; `None` sans heure.
fn span(hours: &[DateTime]) -> Option<(DateTime, DateTime)> {
    Some((*hours.iter().min()?, *hours.iter().max()? + TimeDelta::hours(1)))
}

/// Ecrans de chaque heure principale : listes separees, evenements actifs qui les inserent (InsertList, direct ou par RunList), heures des ecrans deja generees
/// (leur duree planifiee), grille des listes (duree cible d'un ecran pas encore genere). Un evenement ou une liste d'actions illisible est laisse de cote : il ne
/// part pas non plus a l'antenne. Voir [`screen_planner`].
pub(super) async fn load_screens(
    db: &mut RadioDbContext,
    station_id: i32,
    tz: TimeZone,
    hours: &[DateTime],
) -> Result<ScreenPlan, DbError> {
    let Some((lo, hi)) = span(hours) else {
        return Ok(ScreenPlan::default());
    };
    let of_station = || params![station_id];
    let lists = db.query::<LogList>().filter("`StationId` = ?", of_station()).to_list().await?;
    if lists.is_empty() {
        return Ok(ScreenPlan::default());
    }
    let events = db
        .query::<EventRow>()
        .filter("`StationId` = ? AND `IsEnabled`", of_station())
        .to_list()
        .await?;
    let events: Vec<ScheduledEvent> = events.into_iter().filter_map(to_event).collect();
    let named = db
        .query::<ActionListRow>()
        .filter("`StationId` = ?", of_station())
        .to_list()
        .await?;
    let named: HashMap<String, ActionList> = named
        .into_iter()
        .filter_map(|row| Some((text::upper(&row.name), ActionList::from_xml(&row.xml).ok()?)))
        .collect();
    let ids = || list(lists.iter().map(|l| l.id));
    let sizes = db
        .query::<LogHourRow>()
        .filter("`StationId` = ? AND `LogListId` IN ? AND `HourStartUtc` >= ? AND `HourStartUtc` < ?", params![station_id, ids(), lo, hi])
        .columns::<(i32, DateTime, i32, i64)>(
            "`LogListId`, `HourStartUtc`, `PlannedMs`, (SELECT COUNT(*) FROM `LogEntries` WHERE `LogEntries`.`LogHourId` = `LogHours`.`Id`)",
        )
        .await?;
    let sizes = sizes
        .into_iter()
        .map(|(list, hour, planned_ms, entries)| {
            let entries = entries as usize;
            ((list, hour), ScreenHourSize { planned_ms, entries })
        })
        .collect();
    let in_lists = "`StationId` = ? AND `LogListId` IN ?";
    let grid = db
        .query::<GridAssignment>()
        .filter(in_lists, params![station_id, ids()])
        .to_list()
        .await?;
    let exceptions = db
        .query::<GridException>()
        .filter(in_lists, params![station_id, ids()])
        .to_list()
        .await?;
    let resolver = |id: i32| {
        let grid = grid.iter().filter(move |g| g.log_list_id == id);
        (
            id,
            GridResolver::new(tz, grid, exceptions.iter().filter(move |x| x.log_list_id == id)),
        )
    };
    let resolvers: HashMap<i32, GridResolver> = lists.iter().map(|l| resolver(l.id)).collect();
    let screens: Vec<ScreenList> = lists
        .iter()
        .map(|l| ScreenList {
            id: l.id,
            code: l.code.clone(),
            name: l.name.clone(),
            target_ms: l.target_ms,
        })
        .collect();
    let has_clock = |list: i32, hour: DateTime| resolvers.get(&list).is_some_and(|r| r.resolve(hour).cell.clock_id.is_some());
    Ok(screen_planner::plan(
        hours,
        tz,
        &screens,
        &screen_planner::from_events(&events, &named),
        &sizes,
        has_clock,
    ))
}

/// Heures des ecrans (listes separees) aux heures donnees, telles que les creneaux Ecran les recopient (complement ADR-0011 du 2026-09-30) : lignes dans l'ordre
/// (avec leur candidat du catalogue si fourni), code et nom de la liste, etat de l'heure.
pub(super) async fn load_screen_hours(
    db: &mut RadioDbContext,
    station_id: i32,
    hours: &[DateTime],
    catalog: Option<&MediaCatalog>,
) -> Result<ScreenHours, DbError> {
    let Some((lo, hi)) = span(hours) else { return Ok(HashMap::new()) };
    let lists = db
        .query::<LogList>()
        .filter("`StationId` = ?", params![station_id])
        .to_list()
        .await?;
    if lists.is_empty() {
        return Ok(HashMap::new());
    }
    let wanted: HashSet<&DateTime> = hours.iter().collect();
    let rows = db
        .query::<LogHourRow>()
        .filter(
            "`StationId` = ? AND `LogListId` <> 0 AND `HourStartUtc` >= ? AND `HourStartUtc` < ?",
            params![station_id, lo, hi],
        )
        .include()
        .to_list()
        .await?;
    let screen = |h: LogHourRow| {
        let list = lists.iter().find(|l| l.id == h.log_list_id)?;
        let by_hand = removed_by_hand(&h);
        let stored = StoredHour::new(h);
        let h = &stored.hour;
        let hour = ScreenHour {
            list_id: h.log_list_id,
            code: list.code.clone(),
            name: list.name.clone(),
            entries: stored.planned(catalog),
            state: h.state,
            edited_by: by_hand.then(|| h.edited_by.clone().unwrap_or_else(|| "opérateur".into())),
            edited_at_utc: h.edited_at_utc.filter(|_| by_hand),
        };
        Some(((h.log_list_id, h.hour_start_utc), Arc::new(hour)))
    };
    Ok(rows
        .into_iter()
        .filter(|h| wanted.contains(&h.hour_start_utc))
        .filter_map(screen)
        .collect())
}

/// Heure d'ecran videe par un geste de retrait (note dediee), pas par une autre edition (suppression d'un media, editeur de la liste).
fn removed_by_hand(h: &LogHourRow) -> bool {
    let note = |c: &ScheduleConflictDto| {
        c.kind == ScheduleConflictKind::ManualEdit && c.detail.as_deref().is_some_and(|d| d.starts_with(SCREEN_REMOVED_NOTE_DETAIL))
    };
    h.is_manually_edited && h.entries.is_empty() && mapping::conflicts_from_json(&h.conflicts_json).iter().any(note)
}

/// Marque les heures d'ecran de `hour_start_utc` : integrees (etat 2) celles dont les lignes sont dans l'heure principale, planifiees (0) les anciennes integrees
/// qui n'y sont plus (horloge sans creneau Ecran, import, ecran retire) — leur evenement les insere alors comme avant. Une heure deja chargee (1) ne bouge pas.
/// `known` : les heures d'ecran lues avant ; rien a changer (cas courant), pas de requete.
pub(super) async fn apply_integration(
    db: &mut RadioDbContext,
    station_id: i32,
    hour_start_utc: DateTime,
    integrated: &[i32],
    known: Option<&ScreenHours>,
) -> Result<(), DbError> {
    if let Some(known) = known {
        let state = |id: i32| known.get(&(id, hour_start_utc)).map(|s| s.state);
        let marked = |((id, hour), s): (&(i32, DateTime), &Arc<ScreenHour>)| {
            *hour == hour_start_utc && s.state == screen_integration::INTEGRATED_STATE && !integrated.contains(id)
        };
        if integrated.iter().all(|id| state(*id) == Some(screen_integration::INTEGRATED_STATE)) && !known.iter().any(marked) {
            return Ok(());
        }
    }
    let ids = || list(integrated.iter().copied());
    db.query::<LogHourRow>()
        .filter(
            "`StationId` = ? AND `HourStartUtc` = ? AND `LogListId` <> 0 AND `State` = ? AND NOT (`LogListId` IN ?)",
            params![station_id, hour_start_utc, screen_integration::INTEGRATED_STATE, ids()],
        )
        .update("`State` = 0", params![])
        .await?;
    if !integrated.is_empty() {
        db.query::<LogHourRow>()
            .filter(
                "`StationId` = ? AND `HourStartUtc` = ? AND `LogListId` IN ? AND `State` = 0",
                params![station_id, hour_start_utc, ids()],
            )
            .update("`State` = ?", params![screen_integration::INTEGRATED_STATE])
            .await?;
    }
    Ok(())
}

/// Listes d'ecran dont des lignes sont dans l'heure principale (creneaux Ecran).
pub(super) fn integrated_lists(lines: &[PlannedEntry]) -> Vec<i32> {
    screen_integration::integrated_lists(lines.iter().map(|e| e.screen_list_id))
}

/// Regles de rotation de la station ; celles par defaut tant qu'elle n'en a pas.
pub(super) async fn station_rules(db: &mut RadioDbContext, station_id: i32) -> Result<RotationRules, DbError> {
    let rules = db
        .query::<RotationRules>()
        .filter("`StationId` = ?", params![station_id])
        .first()
        .await?;
    Ok(rules.unwrap_or_else(|| RotationRules {
        station_id,
        ..RotationRules::default()
    }))
}

/// Conflits de duree et d'ecran : recalcules avec les lignes, jamais gardes.
pub(super) fn is_timing_conflict(kind: ScheduleConflictKind) -> bool {
    use ScheduleConflictKind::{HourOverrun, HourUnderrun, MarkerGap, MarkerOverrun, ScreenNotInserted};
    matches!(kind, HourOverrun | HourUnderrun | MarkerGap | MarkerOverrun | ScreenNotInserted)
}

/// Copies d'un ecran retirees d'une heure principale : voulu (information) ou subi (avertissement).
fn screen_missing(
    hour: DateTime,
    list_id: i32,
    name: &str,
    screen: Option<&ScreenHour>,
    tz: TimeZone,
    now_utc: DateTime,
) -> ScheduleConflictDto {
    let by_hand = screen
        .filter(|s| s.state != 1 && s.entries.is_empty())
        .and_then(|s| Some((s.edited_by.as_ref()?, s.edited_at_utc)));
    let (severity, message, detail) = match by_hand {
        Some((by, at)) => {
            let at = at.unwrap_or(now_utc).in_zone(tz);
            (
                ConflictSeverity::Info,
                format!(
                    "Écran « {name} » retiré de l'heure à la main par {by} le {} à {} : sa place est rendue à l'heure.",
                    dm(at),
                    hm(at)
                ),
                format!("liste #{list_id} · heure de l'écran vidée à la main · copies retirées"),
            )
        }
        None => (
            ConflictSeverity::Warning,
            format!(
                "L'écran « {name} » n'a plus de lignes à cette heure (vide, supprimé ou déjà passé à l'antenne) : ses lignes ont été retirées de l'heure."
            ),
            format!("liste #{list_id} · copies retirées au recalcul"),
        ),
    };
    let kind = ScheduleConflictKind::ScreenMissing;
    ScheduleConflictDto {
        kind,
        severity,
        hour_start_utc: hour,
        position: None,
        message,
        advice: Some(schedule_conflict_text::default_advice(kind, Some(severity))),
        detail: Some(detail),
    }
}

/// [`SchedulingService::retime_main_hours`] sur un contexte donne : dans la transaction d'une edition d'ecran, l'heure principale suit dans le meme commit.
pub(crate) async fn retime_main_hours(
    db: &mut RadioDbContext,
    station_id: i32,
    from_utc: DateTime,
    to_utc: DateTime,
    except: &HashSet<DateTime>,
    now_utc: DateTime,
) -> Result<usize> {
    let mut rows = StoredHour::list(db.query::<LogHourRow>().filter(PLANNED_MAIN, params![station_id, from_utc, to_utc])).await?;
    rows.retain(|h| !except.contains(&h.hour.hour_start_utc));
    if rows.is_empty() {
        return Ok(0);
    }
    let station = db.query::<Station>().filter("`Id` = ?", params![station_id]).first().await?;
    let station = station.ok_or_else(|| CoreError::argument(format!("Station #{station_id} inconnue")))?;
    let tz = find_time_zone(Some(&station.time_zone));
    let tolerance = tolerance(station_rules(db, station_id).await?.hour_tolerance_sec);
    let hours: Vec<DateTime> = rows.iter().map(|h| h.hour.hour_start_utc).collect();
    let screens = load_screens(db, station_id, tz, &hours).await?;
    let screen_hours = load_screen_hours(db, station_id, &hours, None).await?;
    let mut integrations = Vec::new();
    let mut changed = Vec::new();
    for mut stored in rows {
        let hour = stored.hour.hour_start_utc;
        let mut list = stored.planned(None);
        let mut conflicts = mapping::conflicts_from_json(&stored.hour.conflicts_json);
        conflicts.retain(|c| !is_timing_conflict(c.kind));
        // Copies des ecrans integres : a jour de leur ecran.
        let mut lines_changed = false;
        for id in integrated_lists(&list) {
            let screen = screen_hours.get(&(id, hour)).map(Arc::as_ref);
            let copy = list.iter().find(|e| e.screen_list_id == Some(id));
            let name = copy.and_then(|e| e.screen_name.clone()).unwrap_or_else(|| format!("liste n° {id}"));
            if !screen_integration::refresh(&mut list, id, screen) {
                continue;
            }
            lines_changed = true;
            if !list.iter().any(|e| e.screen_list_id == Some(id)) {
                conflicts.push(screen_missing(hour, id, &name, screen, tz, now_utc));
            }
        }
        let integrated = integrated_lists(&list);
        let mine = screens.for_hour(hour, &integrated);
        let (planned, delta) = HourTiming::new(hour, tolerance)
            .tz(tz)
            .screens(&mine)
            .apply(&mut list, &mut conflicts);
        if stored.hour.is_free {
            free_hour_duration(hour, planned, &mut conflicts, tz);
        }
        conflicts.extend(screens.conflicts(hour, tz, &integrated));
        integrations.push((hour, integrated));
        let screens_ms = screen_timeline::total(&mine);
        let json = mapping::conflicts_to_json(&conflicts);
        let h = &stored.hour;
        if !lines_changed && (planned, delta, screens_ms) == (h.planned_ms, h.delta_ms, h.screens_ms) && json == h.conflicts_json {
            continue;
        }
        if lines_changed {
            stored.rewrite(&list, station_id);
        } else {
            for (row, e) in stored.lines.iter_mut().zip(&list) {
                row.scheduled_at_utc = e.scheduled_at_utc;
            }
        }
        let h = &mut stored.hour;
        h.planned_ms = planned;
        h.delta_ms = delta;
        h.screens_ms = screens_ms;
        h.conflicts_json = json;
        changed.push(stored);
    }
    // Les heures et les marques d'integration de leurs ecrans s'ecrivent ensemble : un arret entre les deux laisserait un ecran insere deux fois.
    transaction!(db, {
        let mut changed = changed.clone();
        let mut save = db.save();
        for stored in &mut changed {
            stored.stage(&mut save);
        }
        save.commit().await?;
        for (hour, lists) in &integrations {
            apply_integration(db, station_id, *hour, lists, Some(&screen_hours)).await?;
        }
        Ok::<_, CoreError>(())
    })?;
    Ok(changed.len())
}

/// Detail des notes d'un spot retire depuis l'heure (conflit `ManualEdit` d'une heure d'ecran) : elles restent apres les editions suivantes.
pub(super) const SCREEN_LINE_NOTE_DETAIL: &str = "retiré depuis l'heure principale";

/// Detail de la note posee par les deux gestes de retrait (ecran entier, dernier spot) : seul un ecran vide ainsi devient une information dans l'heure principale.
pub(super) const SCREEN_REMOVED_NOTE_DETAIL: &str = "écran retiré de l'heure à la main";

/// Liste principale.
pub(super) const MAIN: i32 = LogListDto::MAIN_ID;
