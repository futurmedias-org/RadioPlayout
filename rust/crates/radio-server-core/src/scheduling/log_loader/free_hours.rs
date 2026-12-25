//! Heure libre : l'heure qui la suit reprend a sa fin, calee sur l'heure (complement ADR-0011 du 2026-11-11), et la garde de recalage.

use std::collections::{HashMap, HashSet};
use std::ops::ControlFlow;
use std::sync::Arc;

use chrono::TimeDelta;
use radio_audio::TimeSpan;
use radio_automation::{DateTimeSpans, EntryOrigin, EntryRef, EntryStatus, EntryTiming, PlaylistEntry, PlaylistRow};
use radio_contracts::{DateTime, IncidentDto, ItemKind, TimeZone, free_hour_rules, media_delete_rules};
use radio_server_data::{LogEntryRow, LogHourRow, RadioDbContext, Tracked, list, params};

use super::loading::take;
use super::reload::with_note;
use super::{
    LoadedLine, LoaderPlaylist, LogLoader, Memory, ScreenCodes, clear_time, drop_empty_voice_slots, hour_text, is_soft_or_hard, line_ms,
    loaded_screens, main_hour, programming_incident, save_hours, save_playlist_ids, screen_codes, screen_ids, strip_free_hour_times,
    time_zone, to_entry, to_lines, to_the_end,
};
use crate::scheduling::dotnet::{hm, hms};
use crate::scheduling::error::Result;
use crate::scheduling::loaded_hour_tail::{handover_utc, start_at};
use crate::scheduling::scheduling_mapping as mapping;
use crate::scheduling::scheduling_service::StoredHour;
use crate::scheduling::screen_reservation::ScreenPlacement;
use crate::support::lock;

/// Delai sous lequel la garde ne touche plus a l'heure suivante : sa ligne de reprise est prechargee et armee pour l'enchainement.
pub const REALIGN_GUARD: TimeDelta = TimeDelta::seconds(20);

/// Apres un echec d'ecriture du log, la garde laisse l'heure en paix ce temps-la (jamais de nouvel essai a chaque changement de la playlist).
pub const REALIGN_RETRY: TimeDelta = TimeDelta::seconds(30);

const FREE_HOUR_NOTE: &str = "non diffusé : heure libre de ";

/// Note d'une ligne que l'heure libre empeche de passer.
fn free_hour_note(free_hour_local: &str, resume_local: &str) -> String {
    format!("{FREE_HOUR_NOTE}{free_hour_local} jusqu'à {resume_local}")
}

/// Ligne sautee a cause d'une heure libre.
pub(super) fn has_free_hour_note(r: &LogEntryRow) -> bool {
    r.note.as_deref().is_some_and(|n| n.starts_with(FREE_HOUR_NOTE))
}

/// Note d'une ligne sans la note « non diffusé : heure libre… » d'un chargement precedent (« Vider » puis retour de l'heure) ; `None` si rien ne reste.
pub(super) fn without_free_hour_note(note: Option<&str>) -> Option<&str> {
    let note = note?;
    if note.starts_with(FREE_HOUR_NOTE) {
        note.split_once(" · ").map(|(_, own)| own)
    } else {
        Some(note)
    }
}

fn own_note(r: &LogEntryRow) -> Option<String> {
    without_free_hour_note(r.note.as_deref()).map(str::to_owned)
}

/// Ligne de log sautee a cause de l'heure libre : etat 3, note devant la note d'origine (gardee derriere : « … · remplacé à la main »).
fn mark_not_aired(r: &mut LogEntryRow, note: &str) {
    r.state = 3;
    r.note = Some(with_note(note, without_free_hour_note(r.note.as_deref())));
    r.playlist_entry_id = None;
}

/// Instant affiche a la seconde la plus proche : la fin projetee tombe a quelques millisecondes pres (depart reel, blocs audio).
fn nearest_second(utc: DateTime) -> DateTime {
    DateTime::from_ticks(
        (utc.ticks() + TimeSpan::TICKS_PER_SECOND / 2) / TimeSpan::TICKS_PER_SECOND * TimeSpan::TICKS_PER_SECOND,
        utc.kind(),
    )
}

fn second_text(utc: DateTime, tz: TimeZone) -> String {
    hms(nearest_second(utc).in_zone(tz))
}

/// Ecran pub que son evenement inserera encore dans une heure libre.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FreeScreen {
    /// Instant de tir.
    pub at: DateTime,
    pub length: TimeSpan,
    /// Apres la ligne suivante ; sinon apres celle qui joue.
    pub after_next: bool,
}

/// Ce qui passera avant une heure ([`project_before_hour`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BeforeHour {
    /// Fin prevue de la derniere ligne (ou du dernier ecran) d'une heure libre, et cette heure libre ; `None` : aucune.
    pub free: Option<(DateTime, DateTime)>,
    /// Fin prevue de tout ce qui passe avant l'heure.
    pub end_utc: DateTime,
}

impl BeforeHour {
    /// L'heure libre deborde sur l'heure `y`.
    pub fn overruns(&self, y: DateTime) -> bool {
        self.free.is_some_and(|(end, _)| end > y) && self.end_utc > y
    }
}

/// Avancee de la projection.
struct Projection {
    screens: Vec<FreeScreen>,
    cursor: DateTime,
    /// Depart de la ligne precedente (position par defaut des ecrans).
    previous_start: DateTime,
    /// Dans l'heure libre : sa derniere ligne de log vue est libre ; une ligne hors log qui la suit (ajout a la main, ecran insere) la prolonge.
    in_free: bool,
    free_end: Option<DateTime>,
    free_hour: Option<DateTime>,
}

impl Projection {
    /// Ecrans dus avant la ligne qui part a `at` : apres la ligne qui joue a leur tir (tir avant `at`), ou apres la suivante (tir avant le depart de la ligne
    /// precedente). Vrai si un ecran a pris sa place.
    fn place_screens(&mut self, at: DateTime, at_end: bool) -> bool {
        let mut placed = false;
        let mut k = 0;
        while let Some(s) = self.screens.get(k).copied() {
            let due = if s.after_next {
                s.at < self.previous_start
            } else {
                s.at < at || (s.at == at && !at_end)
            };
            if !due {
                k += 1;
                continue;
            }
            self.screens.remove(k);
            self.cursor = s.at.max(self.cursor).plus(s.length);
            if self.in_free {
                self.free_end = Some(self.cursor);
            }
            placed = true;
        }
        placed
    }

    /// Une ligne de la playlist ; arret a la premiere ligne de l'heure `hour` ou d'apres.
    fn line(&mut self, e: &PlaylistEntry, hour: DateTime, free_hours: &HashSet<DateTime>, now_utc: DateTime) -> ControlFlow<()> {
        if !e.is_pending() {
            return ControlFlow::Continue(());
        }
        // Meme predicat que `Playlist::insert_hour` : ligne de cette heure ou d'une heure de log posterieure, ou hors log a une heure imposee a partir de la fin de
        // l'heure.
        let hour_end = hour + TimeDelta::hours(1);
        let imposed = e.fixed_time_utc.filter(|_| is_soft_or_hard(e));
        match (e.log_hour_utc, imposed) {
            (Some(h), _) if h >= hour => return ControlFlow::Break(()),
            (None, Some(f)) if f >= hour_end => return ControlFlow::Break(()),
            (None, Some(f)) if f >= hour => return ControlFlow::Continue(()),
            _ => {}
        }
        if e.is_command() {
            return ControlFlow::Continue(());
        }
        let mut at = start_at(e, self.cursor, now_utc);
        if self.place_screens(at, false) {
            at = start_at(e, self.cursor, now_utc);
        }
        self.cursor = at.plus(e.air_length());
        self.previous_start = at;
        if let Some(h) = e.log_hour_utc {
            self.in_free = free_hours.contains(&h);
        }
        if self.in_free {
            self.free_end = Some(self.cursor);
            self.free_hour = e.log_hour_utc.or(self.free_hour);
        }
        ControlFlow::Continue(())
    }
}

/// Projection de ce qui passera avant l'heure `hour` (sur une copie de la playlist ou sous son verrou) : depuis l'instant ou la ligne a l'antenne laissera la place, les
/// lignes en attente enchainees, jusqu'a la premiere ligne de l'heure (ou d'une heure posterieure, ou hors log a une heure imposee a partir de la fin de l'heure : la ou
/// `Playlist::insert_hour` la placerait). Une ligne hors log a heure imposee dans l'heure n'y compte pas ; une commande ne prend pas l'antenne. Les ecrans que leur
/// evenement inserera encore dans l'heure libre (`screens`) prennent leur place comme l'action InsertList les insere (meme regle que
/// [`HourTiming`](crate::scheduling::log_generator::HourTiming)) : apres la ligne qui joue a leur tir, ou apres la suivante (position par defaut) ; un ecran qui part
/// pendant la derniere ligne de l'heure libre en position par defaut passe apres la premiere ligne de l'heure suivante : il ne prolonge pas l'heure libre. Une pause ou
/// une ligne retouchee pendant qu'elle joue ne se voient qu'apres coup : la garde de recalage ([`LogLoader::realign_after_free_hours`]) relance la projection a chaque
/// changement.
pub fn project_before_hour<E: PlaylistRow>(
    list: &[E],
    hour: DateTime,
    free_hours: &HashSet<DateTime>,
    now_utc: DateTime,
    screens: &[FreeScreen],
) -> BeforeHour {
    let playing = |e: &PlaylistEntry| (e.status == EntryStatus::Playing).then(|| (e.log_hour_utc, e.air_anchor_utc.or(e.started_at_utc)));
    let (playing_hour, started) = list.iter().rev().find_map(|e| e.read(playing)).unwrap_or_default();
    let free_hour = playing_hour.filter(|h| free_hours.contains(h));
    let cursor = handover_utc(list, now_utc);
    let mut screens = screens.to_vec();
    screens.sort_by_key(|s| s.at);
    let mut projection = Projection {
        screens,
        cursor,
        previous_start: started.unwrap_or(now_utc),
        in_free: free_hour.is_some(),
        free_end: free_hour.map(|_| cursor),
        free_hour,
    };
    for e in list {
        if e.read(|e| projection.line(e, hour, free_hours, now_utc)).is_break() {
            break;
        }
    }
    // Ecrans qui partent pendant la fin de l'heure libre : apres elle, avant l'heure suivante (position par defaut : seulement s'ils sont partis avant le depart de sa
    // derniere ligne).
    if projection.in_free {
        projection.place_screens(projection.cursor, true);
    }
    BeforeHour {
        free: projection.free_end.zip(projection.free_hour),
        end_utc: projection.cursor,
    }
}

/// Filet contre le silence apres une heure libre : en enchainant les lignes depuis `start_utc`, un repere souple qui ferait attendre l'antenne (rien a jouer avant son
/// heure, et un repere souple n'a pas de bouche-trou) perd son heure et part a la suite. Les heures fixes restent (le bouche-trou comble le trou devant elles). Rend le
/// nombre de reperes retires.
pub(super) fn soft_never_waits<'a, E: PlaylistRow + 'a>(pending: impl IntoIterator<Item = &'a mut E>, start_utc: DateTime) -> usize {
    let mut removed = 0;
    let mut cursor = start_utc;
    for e in pending {
        e.write(|e| {
            if e.is_command() {
                return;
            }
            if e.timing == EntryTiming::Soft && e.fixed_time_utc.is_some_and(|soft| soft > cursor + TimeDelta::seconds(1)) {
                clear_time(e);
                removed += 1;
            }
            let at = radio_automation::air_time::next_start_at(cursor, TimeSpan::ZERO, e.timing, e.imposed_start_utc());
            cursor = (if e.timing == EntryTiming::Hard { at } else { at.max(cursor) }).plus(e.air_length());
        });
    }
    removed
}

/// Lignes en attente de l'heure `y` depuis `from`, avec les lignes hors log entre elles.
pub(super) fn pending_of_hour<E: PlaylistRow>(list: &mut [E], y: DateTime) -> impl Iterator<Item = &mut E> {
    let of_hour = move |e: &PlaylistEntry| e.log_hour_utc.is_none_or(|h| h == y);
    list.iter_mut()
        .filter(|e| e.read(PlaylistEntry::is_pending))
        .take_while(move |e| e.read(of_hour))
}

/// Une heure imposee deja passee a la reprise `at` ferait couper ou sauter : elle est retiree ; les heures plus loin restent. Une heure libre a la suite n'en garde
/// aucune. Vrai si la ligne a change.
pub(super) fn clear_past_time(e: &mut PlaylistEntry, at: DateTime, is_free: bool) -> bool {
    let past = is_soft_or_hard(e) && (is_free || e.imposed_start_utc().is_none_or(|t| t <= at));
    if past {
        clear_time(e);
    }
    past
}

/// Lignes d'une heure qui ne passent pas quand elle reprend a `at`.
fn resume_index<'a>(rows: impl IntoIterator<Item = &'a LogEntryRow>, at: DateTime) -> usize {
    let lines: Vec<_> = rows
        .into_iter()
        .map(|r| (r.scheduled_at_utc, line_ms(r), r.screen_list_id))
        .collect();
    free_hour_rules::resume_index(&lines, at)
}

/// Ligne hors log a heure imposee entre le debut de l'heure suivante et la reprise : elle couperait l'heure libre.
fn is_intruder(e: &PlaylistEntry, y: DateTime, resume_at: DateTime) -> bool {
    e.is_pending() && e.log_hour_utc.is_none() && is_soft_or_hard(e) && e.fixed_time_utc.is_some_and(|f| f >= y && f <= resume_at)
}

/// Les lignes [intruses](is_intruder) passent a la reprise. Rend leur nombre.
pub(super) fn free_intruders<E: PlaylistRow>(list: &mut [E], y: DateTime, resume_at: DateTime) -> usize {
    let intruders = list.iter_mut().filter(|e| e.read(|e| is_intruder(e, y, resume_at)));
    intruders.map(|e| e.write(clear_time)).count()
}

fn names_of<'a>(rows: impl IntoIterator<Item = &'a LogEntryRow>) -> String {
    const SHOWN: usize = 12;
    let name = |r: &LogEntryRow| {
        let spot = if r.kind == ItemKind::Ad { "spot " } else { "" };
        format!("{spot}« {} »", media_delete_rules::label(Some(&r.artist), Some(&r.title)))
    };
    let mut names: Vec<String> = rows.into_iter().map(name).collect();
    let more = names.len().saturating_sub(SHOWN);
    names.truncate(SHOWN);
    let more = if more > 0 { format!(" et {more} autre(s)") } else { String::new() };
    names.join(", ") + &more
}

/// L'heure `y` qui suit une heure libre, d'apres son log (`rows`, dans l'ordre), calee sur la reprise `at` :
/// - heure ordinaire : les lignes dont la suivante aurait deja commence ne passent pas (jamais au milieu d'un ecran pub, qui repasse alors en entier) ; toute heure
///   imposee deja passee a la reprise est retiree (top implicite de la position 0, heure reportee d'un emplacement voice track vide compris), les heures fixes et souples
///   plus loin restent ; un repere souple que l'antenne atteindrait en avance perd son heure ([`soft_never_waits`]) ;
/// - heure libre elle aussi : en entier, sans heure imposee, rien ne saute.
///
/// Rend le nombre de lignes qui ne passent pas (les premieres), et les lignes de playlist des autres. Emplacements voice track vides retires (incidents dans
/// `incidents`, ligne de log a l'etat 3).
#[allow(clippy::too_many_arguments)]
fn plan_next_hour(
    rows: &mut [Tracked<LogEntryRow>],
    y: DateTime,
    y_free: bool,
    at: DateTime,
    codes: &ScreenCodes,
    tz: TimeZone,
    now_utc: DateTime,
    incidents: &mut Vec<IncidentDto>,
) -> (usize, Vec<LoadedLine>) {
    let not_aired = if y_free { 0 } else { resume_index(rows.iter().map(|r| &**r), at) };
    let mut lines = to_lines(rows, y, codes).split_off(not_aired);
    if y_free {
        strip_free_hour_times(rows, &mut lines);
    }
    let mut lines = drop_empty_voice_slots(rows, lines, tz, now_utc, incidents);
    for line in &mut lines {
        clear_past_time(&mut line.entry, at, y_free);
    }
    soft_never_waits(lines.iter_mut().map(|l| &mut l.entry), at);
    (not_aired, lines)
}

/// Etat, note et ligne de playlist des lignes d'heures deja ecrites, tels qu'ils etaient en base.
struct Before(Vec<(i32, Vec<RowState>)>);

/// Etat, note, ligne de playlist.
type RowState = (i32, Option<String>, Option<i64>);

impl Before {
    fn of(hours: &[StoredHour]) -> Self {
        let line = |r: &Tracked<LogEntryRow>| (r.original().state, r.original().note.clone(), r.original().playlist_entry_id);
        Before(
            hours
                .iter()
                .map(|h| (h.hour.original().state, h.lines.iter().map(line).collect()))
                .collect(),
        )
    }

    fn put_back(self, hours: &mut [StoredHour]) {
        for (hour, (state, lines)) in hours.iter_mut().zip(self.0) {
            hour.hour.state = state;
            for (row, line) in hour.lines.iter_mut().zip(lines) {
                (row.state, row.note, row.playlist_entry_id) = line;
            }
        }
    }
}

/// Une ligne de l'heure presente dans la playlist, et le rang de sa ligne de log.
struct Present {
    entry: PlaylistEntry,
    row: usize,
}

type Timing = (EntryTiming, Option<DateTime>);

/// Heure imposee voulue d'une ligne de l'heure qui suit une heure libre : celle du log (top implicite de la position 0 compris), aucune sur une heure libre a la suite ;
/// une heure posee a la main sur la ligne (`current`, ni celle du log ni retiree) reste la sienne. Toute heure deja passee a la reprise (`resume_at`) est retiree : elle
/// couperait l'heure libre ou ferait sauter.
fn wanted_timing(r: &LogEntryRow, current: Option<&PlaylistEntry>, y: DateTime, y_free: bool, resume_at: Option<DateTime>) -> Timing {
    let mut e = mapping::to_hour_playlist_entry(r, y, 0);
    if let Some(by_hand) = current.filter(|c| is_soft_or_hard(c) && (c.timing, c.fixed_time_utc) != (e.timing, e.fixed_time_utc)) {
        e = by_hand.clone();
    } else if y_free && (resume_at.is_some() || r.position >= 1) {
        clear_time(&mut e);
    }
    if let Some(at) = resume_at {
        clear_past_time(&mut e, at, false);
    }
    (e.timing, e.fixed_time_utc)
}

/// Ou `Playlist::insert_hour` placerait l'heure `y` : avant la premiere ligne en attente prevue plus tard, sinon a la fin.
fn insert_index(list: &[EntryRef], y: DateTime) -> usize {
    let later = |e: &PlaylistEntry| match e.log_hour_utc {
        Some(h) => h > y,
        None => is_soft_or_hard(e) && e.fixed_time_utc.is_some_and(|f| f >= y + TimeDelta::hours(1)),
    };
    list.iter()
        .position(|e| e.with(|e| e.is_pending() && later(e)))
        .unwrap_or(list.len())
}

/// Ce que [`LogLoader::realign_hour`] sait de la passe en cours.
struct Realign<'a> {
    station_id: i32,
    store: &'a dyn LoaderPlaylist,
    free: &'a HashSet<DateTime>,
    now_utc: DateTime,
    tz: TimeZone,
}

impl LogLoader {
    /// Ecrans pub que leur evenement inserera encore dans les heures libres donnees (pas encore dans la playlist), a leur instant de tir, avec leur duree et leur place :
    /// la fin projetee d'une heure libre les compte, comme la duree de l'heure et le bandeau du poste. Vide sans programmation.
    async fn free_screens_to_come(&self, station_id: i32, free_hours: &HashSet<DateTime>, now_utc: DateTime) -> Result<Vec<FreeScreen>> {
        let mut all = Vec::new();
        let Some(scheduling) = &self.scheduling else { return Ok(all) };
        for hour in free_hours {
            for s in scheduling.screens_to_come(station_id, *hour, now_utc).await? {
                all.push(FreeScreen {
                    at: hour.add_ms(s.offset_ms.into()),
                    length: TimeSpan::from_millis(s.length_ms.into()),
                    after_next: s.placement == ScreenPlacement::AfterNext,
                });
            }
        }
        all.sort_by_key(|s| s.at);
        Ok(all)
    }

    /// Chargement de l'heure `hour` quand une heure libre placee avant elle doit encore passer apres son debut. `None` : la regle ne s'applique pas (heure libre
    /// absente, ou finie a temps), rien n'est touche et le chemin ordinaire charge l'heure. Sinon l'heure reprend a la fin prevue de tout ce qui passe avant elle
    /// ([`project_before_hour`], ecrans de l'heure libre a venir compris) et suit [`plan_next_hour`] : lignes sautees a l'etat 3 avec une note, jamais inserees, un
    /// incident les nomme (spots compris) ; heure entierement couverte : rien n'est insere. Une ligne hors log a heure imposee avant la reprise perd son heure. Pas de
    /// silence : la ligne de reprise est une ligne ordinaire, la suivante dans la playlist des le chargement (H:45), prechargee et enchainee au segue ; la garde de
    /// recalage la tient ensuite a jour si la fin de l'heure libre change. Rend le nombre de lignes ajoutees a la playlist.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn load_after_free_hour(
        &self,
        db: &mut RadioDbContext,
        station_id: i32,
        store: &dyn LoaderPlaylist,
        hour: &mut StoredHour,
        free_hours: &HashSet<DateTime>,
        now_utc: DateTime,
        tz: TimeZone,
        incidents: &mut Vec<IncidentDto>,
        memory: &mut Memory,
    ) -> Result<Option<usize>> {
        let (y, playlist) = (hour.hour.hour_start_utc, store.playlist());
        if playlist.with(|list| list.iter().any(|e| e.log_hour_utc() == Some(y))) {
            return Ok(None);
        }
        let mut on_air = playlist.with(|list| super::hours_to_come(list));
        on_air.retain(|h| *h < y && free_hours.contains(h));
        if on_air.is_empty() {
            return Ok(None);
        }
        let screens = self.free_screens_to_come(station_id, &on_air, now_utc).await?;
        let before = playlist.with(|list| project_before_hour(list, y, free_hours, now_utc, &screens));
        let Some((_, free_hour)) = before.free.filter(|_| before.overruns(y)) else {
            return Ok(None);
        };
        let resume_at = before.end_utc;

        let (resume_local, free_label, hour_label) = (second_text(resume_at, tz), hour_text(free_hour, tz), hour_text(y, tz));
        take(hour);
        let codes = screen_codes(db, station_id, &screen_ids(hour.lines.iter().map(|r| &**r))).await?;
        let is_free = hour.hour.is_free;
        let (not_aired, lines) = plan_next_hour(&mut hour.lines, y, is_free, resume_at, &codes, tz, now_utc, incidents);
        let note = free_hour_note(&free_label, &resume_local);
        for r in &mut hour.lines[..not_aired] {
            mark_not_aired(r, &note);
        }
        for line in &lines {
            let r = &mut hour.lines[line.row];
            r.state = 1;
            r.note = own_note(r);
        }
        if not_aired > 0 {
            let resume = match lines.first() {
                Some(LoadedLine { entry: e, .. }) => {
                    let label = media_delete_rules::label(Some(&e.artist), Some(&e.title));
                    format!("l'heure de {hour_label} reprend à {resume_local} sur « {label} »")
                }
                None => format!("elle couvre toute l'heure de {hour_label}"),
            };
            let lost = if not_aired == 1 {
                "ne passe pas".to_owned()
            } else {
                format!("ne passent pas ({not_aired})")
            };
            let names = names_of(hour.lines[..not_aired].iter().map(|r| &**r));
            let message = format!("Heure libre de {free_label} jusqu'à {resume_local} : {resume} ; {lost} : {names}");
            incidents.extend(memory.free_incident(station_id, y, now_utc, message));
        }

        // 1) base d'abord (lignes non diffusees a l'etat 3), 2) puis playlist, a sa place, en un seul ajout groupe. Heure modifiee depuis sa lecture : rien.
        if !self.take_hour(db, hour).await? {
            incidents.clear();
            return Ok(Some(0));
        }
        self.raise_incidents(incidents);
        let inserted = if lines.is_empty() {
            Vec::new()
        } else {
            playlist.insert_hour(y, lines.iter().map(|l| l.entry.clone()))
        };
        if inserted.is_empty() && !lines.is_empty() {
            tracing::warn!("Heure {} UTC deja presente dans la playlist : pas de seconde insertion", hm(y));
        }
        for (line, entry) in lines.iter().zip(&inserted) {
            hour.lines[line.row].playlist_entry_id = Some(entry.id());
        }
        if playlist.with(|list| free_intruders(list, y, resume_at)) > 0 {
            playlist.touch();
        }
        save_playlist_ids(db, station_id, hour).await;
        let (free_text, at_text, added) = (hm(free_hour), hms(resume_at), inserted.len());
        if is_free {
            tracing::info!(
                "Heure libre {} UTC chargee a la suite de l'heure libre de {free_text} UTC (fin prevue {at_text} UTC) : {added} element(s), sans heure imposee",
                hm(y)
            );
        } else {
            tracing::info!(
                "Heure {} UTC calee apres l'heure libre de {free_text} UTC : reprise a {at_text} UTC, {added} element(s), {not_aired} non diffuse(s) ({})",
                hm(y),
                hour.hour.clock_name.as_deref().unwrap_or_default()
            );
        }
        Ok(Some(added))
    }

    /// Marque des heures donnees ; une lecture de la base seulement pour une heure encore inconnue (une fois : elle est ensuite en memoire).
    pub(super) async fn known_free(&self, station_id: i32, hours: impl IntoIterator<Item = DateTime>) -> Result<HashSet<DateTime>> {
        let hours: HashSet<DateTime> = hours.into_iter().collect();
        let unknown: Vec<DateTime> = {
            let known = lock(&self.free_known);
            hours.iter().copied().filter(|h| !known.contains_key(&(station_id, *h))).collect()
        };
        if !unknown.is_empty() {
            let mut db = self.db.context();
            let of_hours = "`StationId` = ? AND `LogListId` = 0 AND `HourStartUtc` IN ?";
            let of_hours = db
                .query::<LogHourRow>()
                .filter(of_hours, params![station_id, list(unknown.iter().copied())]);
            let rows: HashMap<DateTime, bool> = of_hours
                .columns::<(DateTime, bool)>("`HourStartUtc`, `IsFree`")
                .await?
                .into_iter()
                .collect();
            // Ligne d'une heure sans heure de log (supprimee) : jamais libre. Lue sans la porte, cette valeur peut etre perimee : elle n'ecrase jamais celle qu'un
            // chargement ou un marquage a posee entre-temps.
            let mut known = lock(&self.free_known);
            for h in unknown {
                known
                    .entry((station_id, h))
                    .or_insert_with(|| rows.get(&h).copied().unwrap_or(false));
            }
        }
        let known = lock(&self.free_known);
        Ok(hours
            .into_iter()
            .filter(|h| known.get(&(station_id, *h)).copied().unwrap_or(false))
            .collect())
    }

    /// Garde de recalage de l'heure libre : appelee par la station a chaque passage du chargeur et peu apres chaque changement de la playlist, seulement en AUTO, hors
    /// pause, quand le serveur tient l'antenne (rien en ASSIST, en LIVE, en pause, quand un studio local tient l'antenne, ni sur le flux de secours). La presence d'une
    /// heure libre se decide en memoire avant toute porte : sans heure libre connue dans la playlist, rien, ni attente ni requete (une seule lecture pour une heure
    /// arrivee sans passer par le chargement). La porte du chargeur n'est jamais attendue : prise (chargement, geste d'un poste), la garde repassera au prochain
    /// changement ou chargement.
    ///
    /// Pour l'heure qui suit une heure libre, deja chargee, la garde part des lignes de l'heure PRESENTES dans la playlist, dans leur ordre (une ligne retiree par
    /// l'operateur ne revient jamais, une ligne ajoutee ou deplacee a la main garde sa place) et ne decide que de ce qui passe autour de l'instant de reprise :
    /// - heure pas encore partie : fin plus tardive, les lignes prevues avant la nouvelle reprise sortent de la playlist (sautees, etat 3, note), l'heure imposee deja
    ///   passee de la ligne de reprise est retiree ; fin plus tot, seules les lignes que la garde ou le chargement ont sautees a cause de l'heure libre (etat 3, note
    ///   « non diffusé : heure libre… ») reviennent, juste avant les lignes presentes, pour reprendre a la ligne prevue a la vraie fin (le top a son heure si l'heure
    ///   libre finit avant). Jamais dans les [`REALIGN_GUARD`] qui precedent la reprise ;
    /// - heure deja partie plus tot que prevu (PLAY NEXT pendant l'emission) : les lignes sautees prevues a partir de la vraie fin reviennent juste apres la ligne qui
    ///   joue ;
    /// - filet : un repere souple de l'heure que l'antenne atteindrait en avance perd son heure (jamais d'attente en silence).
    ///
    /// La base d'abord, la playlist ensuite : une ecriture du log qui echoue ne touche pas a la playlist, et l'heure n'est pas reessayee avant [`REALIGN_RETRY`]. Rend le
    /// nombre de lignes de playlist ajoutees, retirees ou retouchees ; `None` si la porte est tenue : rien n'a ete fait, la garde repassera.
    pub async fn realign_after_free_hours(
        &self,
        station_id: i32,
        store: &Arc<dyn LoaderPlaylist>,
        now_utc: DateTime,
    ) -> Result<Option<usize>> {
        lock(&self.free_known).retain(|(station, hour), _| *station != station_id || *hour >= now_utc - TimeDelta::hours(6));
        lock(&self.realign_retry_at).retain(|(station, _), at| *station != station_id || *at >= now_utc - TimeDelta::hours(1));
        let from = now_utc - TimeDelta::hours(4);
        let recent: HashSet<DateTime> = store
            .playlist()
            .with(|list| list.iter().filter_map(|e| e.log_hour_utc()).filter(|h| *h >= from).collect());
        if recent.is_empty() {
            return Ok(Some(0));
        }
        let free = self.known_free(station_id, recent).await?;
        if free.is_empty() {
            return Ok(Some(0));
        }
        // Heures libres dont quelque chose est encore a venir ou a l'antenne, a partir d'elles : sinon, plus rien a recaler.
        let last = store.playlist().with(|list| super::hours_to_come(list)).into_iter().max();
        let mut active: Vec<DateTime> = free.iter().copied().filter(|f| last.is_some_and(|h| h >= *f)).collect();
        if active.is_empty() {
            return Ok(Some(0));
        }
        active.sort_unstable();
        let (loader, store) = (self.clone(), Arc::clone(store));
        to_the_end(async move {
            let Ok(mut memory) = loader.gate.try_lock() else { return Ok(None) };
            loader
                .realign(station_id, &*store, &active, &free, now_utc, &mut memory)
                .await
                .map(Some)
        })
        .await
    }

    async fn realign(
        &self,
        station_id: i32,
        store: &dyn LoaderPlaylist,
        active: &[DateTime],
        free: &HashSet<DateTime>,
        now_utc: DateTime,
        memory: &mut Memory,
    ) -> Result<usize> {
        let mut db = self.db.context();
        let tz = time_zone(&mut db, station_id).await?;
        // Heure libre dont la playlist a garde des heures imposees (marquage a moitie applique) : reparee d'abord, idempotent.
        let mut changed = self.repair_active_free_hours(&mut db, station_id, store, active, now_utc).await?;
        let pass = Realign {
            station_id,
            store,
            free,
            now_utc,
            tz,
        };
        for f in active {
            // Heure entierement couverte : la suivante est recalee a son tour (trois heures au plus).
            for k in 1..=3 {
                let y = *f + TimeDelta::hours(k);
                let retry = lock(&self.realign_retry_at).get(&(station_id, y)).copied();
                if retry.is_some_and(|at| at > now_utc) {
                    // Ecriture du log en echec il y a moins de REALIGN_RETRY : rien qui l'exige ; le filet contre le silence (playlist seule) reste.
                    if store
                        .playlist()
                        .with(|list| list.iter().any(|e| e.with(|e| e.log_hour_utc == Some(y) && !e.is_pending())))
                    {
                        changed += soft_guard(store, y, now_utc);
                    }
                    break;
                }
                let (n, covered) = self.realign_hour(&mut db, &pass, y, memory).await?;
                changed += n;
                if !covered {
                    break;
                }
            }
        }
        Ok(changed)
    }

    fn retry_later(&self, pass: &Realign<'_>, y: DateTime) {
        lock(&self.realign_retry_at).insert((pass.station_id, y), pass.now_utc + REALIGN_RETRY);
    }

    /// Une heure `y` qui suit une heure libre : voir [`realign_after_free_hours`](Self::realign_after_free_hours). Rend les lignes touchees et si l'heure est entierement
    /// couverte.
    async fn realign_hour(&self, db: &mut RadioDbContext, pass: &Realign<'_>, y: DateTime, memory: &mut Memory) -> Result<(usize, bool)> {
        let Realign {
            station_id,
            store,
            free,
            now_utc,
            tz,
        } = *pass;
        let playlist = store.playlist();
        // Pas encore chargee : le chargement (H:45) appliquera la regle.
        let Some(mut stored) = main_hour(db, station_id, y).await?.filter(|h| h.hour.state == 1) else {
            return Ok((0, false));
        };
        let snap = playlist.snapshot();
        let screens_of_hour = screen_ids(stored.lines.iter().map(|r| &**r));
        let codes = screen_codes(db, station_id, &screens_of_hour).await?;
        // Une ligne de l'heure deja partie, passee ou sautee par l'antenne : l'heure est commencee, seules des lignes sautees a cause de l'heure libre reviennent.
        if snap.iter().any(|e| e.log_hour_utc == Some(y) && !e.is_pending()) {
            return Ok((self.after_early_start(db, pass, stored, &codes, &snap, memory).await?, false));
        }

        let mut free_before = super::hours_to_come(&snap);
        free_before.retain(|h| *h < y && free.contains(h));
        let screens = self.free_screens_to_come(station_id, &free_before, now_utc).await?;
        let before = project_before_hour(&snap, y, free, now_utc, &screens);
        // L'heure libre n'est plus a l'antenne (ce qui joue avant l'heure n'est pas d'elle) : l'heure suivante reste comme elle a ete calee.
        let Some((_, free_hour)) = before.free else { return Ok((0, false)) };
        let resume_at = before.end_utc;
        let mut row_of: HashMap<i64, usize> = HashMap::new();
        for (k, r) in stored.lines.iter().enumerate() {
            if let Some(id) = r.playlist_entry_id {
                row_of.entry(id).or_insert(k);
            }
        }
        // Les lignes de l'heure presentes dans la playlist, dans leur ordre : la verite (retraits, deplacements, ajouts de l'operateur compris).
        let of_log =
            |e: &PlaylistEntry| e.is_pending() && e.log_hour_utc == Some(y) && e.origin == EntryOrigin::Log && row_of.contains_key(&e.id);
        let present: Vec<Present> = snap
            .iter()
            .filter(|e| of_log(e))
            .map(|e| Present {
                entry: e.clone(),
                row: row_of[&e.id],
            })
            .collect();
        let starts_at = present.first().map_or(resume_at, |p| {
            radio_automation::air_time::next_start_at(resume_at, TimeSpan::ZERO, p.entry.timing, p.entry.imposed_start_utc())
        });
        if starts_at.min(resume_at) - now_utc < REALIGN_GUARD {
            return Ok((0, false));
        }
        let aligned = before.overruns(y);
        // Revenir a l'heure ordinaire remettrait son top : jamais s'il est deja passe ou trop proche.
        if !aligned && y - now_utc < REALIGN_GUARD {
            return Ok((0, false));
        }
        let y_free = stored.hour.is_free;
        let at = aligned.then_some(resume_at);

        // Seules les lignes sautees a cause de l'heure libre peuvent revenir (jamais une ligne retiree par l'operateur) ; elles se placent devant les presentes. Ce qui
        // passe se decide sur les heures prevues du log (lignes presentes et lignes remettables, dans l'ordre du log) : une ligne deplacee a la main garde sa place dans
        // la playlist, elle ne passe pas si elle etait prevue avant la reprise.
        let is_present: HashSet<usize> = present.iter().map(|p| p.row).collect();
        let lines = &stored.lines;
        let back =
            |k: usize| !is_present.contains(&k) && lines[k].state == 3 && has_free_hour_note(&lines[k]) && !lines[k].is_empty_voice_slot();
        let sequence: Vec<usize> = (0..lines.len()).filter(|k| is_present.contains(k) || back(*k)).collect();
        let n = at
            .filter(|_| !y_free)
            .map_or(0, |at| resume_index(sequence.iter().map(|k| &*lines[*k]), at));
        let not_aired: HashSet<usize> = sequence[..n].iter().copied().collect();
        let restored: Vec<usize> = sequence[n..].iter().copied().filter(|k| back(*k)).collect();
        let (removed, kept): (Vec<Present>, Vec<Present>) = present.into_iter().partition(|p| not_aired.contains(&p.row));

        // Heures imposees voulues, puis le filet (repere souple atteint en avance) sur l'ordre final : lignes remises, puis le bloc present tel qu'il est.
        let restored_entry = |k: &usize| {
            let r = &lines[*k];
            let mut e = to_entry(r, y, &codes, playlist.new_id());
            (e.timing, e.fixed_time_utc) = wanted_timing(r, None, y, y_free, at);
            e.log_hour_utc = Some(y);
            e.origin = EntryOrigin::Log;
            e
        };
        let mut restored_entries: Vec<PlaylistEntry> = restored.iter().map(restored_entry).collect();
        let wanted = |p: &Present| (p.entry.id, wanted_timing(&lines[p.row], Some(&p.entry), y, y_free, at));
        let mut wanted: HashMap<i64, Timing> = kept.iter().map(wanted).collect();
        let removed_ids: HashSet<i64> = removed.iter().map(|p| p.entry.id).collect();
        if let Some(at) = at {
            let first = snap
                .iter()
                .position(|e| e.log_hour_utc == Some(y) && e.is_pending())
                .unwrap_or(snap.len());
            let after = snap[first..].iter().filter(|e| e.is_pending() && !removed_ids.contains(&e.id));
            let after = after.take_while(|e| e.log_hour_utc.is_none_or(|h| h == y)).map(|e| {
                let mut e = e.clone();
                if let Some(w) = wanted.get(&e.id) {
                    (e.timing, e.fixed_time_utc) = *w;
                }
                e
            });
            let mut order: Vec<PlaylistEntry> = restored_entries.iter().cloned().chain(after).collect();
            soft_never_waits(&mut order, at);
            for e in &order {
                if let Some(w) = wanted.get_mut(&e.id) {
                    *w = (e.timing, e.fixed_time_utc);
                } else if let Some(r) = restored_entries.iter_mut().find(|r| r.id == e.id) {
                    (r.timing, r.fixed_time_utc) = (e.timing, e.fixed_time_utc);
                }
            }
        }
        let timing_changed = kept.iter().any(|p| wanted[&p.entry.id] != (p.entry.timing, p.entry.fixed_time_utc));
        let intruders = if aligned {
            playlist.with(|list| list.iter().filter(|e| e.with(|e| is_intruder(e, y, resume_at))).count())
        } else {
            0
        };
        let covered = aligned && kept.is_empty() && restored.is_empty();
        if removed.is_empty() && restored.is_empty() && !timing_changed && intruders == 0 {
            return Ok((0, covered));
        }

        // 1) La base d'abord : un echec ne touche pas a la playlist, et l'heure n'est pas reessayee avant REALIGN_RETRY.
        let (resume_local, free_label, hour_label) = (second_text(resume_at, tz), hour_text(free_hour, tz), hour_text(y, tz));
        let note = free_hour_note(&free_label, &resume_local);
        for p in &removed {
            mark_not_aired(&mut stored.lines[p.row], &note);
        }
        restore_rows(&mut stored.lines, &restored, &restored_entries);
        let (mut hours, before) = match self.save_realigned(db, station_id, stored, &screens_of_hour).await {
            Ok(saved) => saved,
            Err(error) => {
                self.retry_later(pass, y);
                tracing::warn!(
                    "Heure {} UTC : recalage apres l'heure libre non ecrit dans le log, playlist inchangee, nouvel essai dans {} s : {error}",
                    hm(y),
                    REALIGN_RETRY.num_seconds()
                );
                return Ok((0, false));
            }
        };

        // 2) Puis la playlist, en une fois, si elle n'a pas bouge depuis la lecture ; sinon le log est remis comme avant et la garde repassera.
        let expected: Vec<i64> = snap.iter().filter(|e| of_log(e)).map(|e| e.id).collect();
        let applied = playlist.with(|list| {
            let live: Vec<i64> = list.iter().filter(|e| e.with(of_log)).map(EntryRef::id).collect();
            if live != expected || list.iter().any(|e| e.with(|e| e.log_hour_utc == Some(y) && !e.is_pending())) {
                return false;
            }
            for e in list.iter() {
                e.update(|e| {
                    if let Some(w) = wanted.get(&e.id) {
                        (e.timing, e.fixed_time_utc) = *w;
                    }
                });
            }
            // Les lignes remises precedent dans le log celles qui restent : devant la premiere ligne de l'heure presente, sinon a la place de l'heure.
            let first = expected.first().and_then(|id| list.iter().position(|e| e.id() == *id));
            let index = first.unwrap_or_else(|| insert_index(list, y));
            list.splice(index..index, restored_entries.iter().cloned().map(EntryRef::new));
            list.retain(|e| !removed_ids.contains(&e.id()));
            if aligned {
                free_intruders(list, y, resume_at);
            }
            true
        });
        if !applied {
            before.put_back(&mut hours);
            if let Err(error) = save_hours(db, &mut hours).await {
                self.retry_later(pass, y);
                tracing::warn!("Heure {} UTC : log du recalage non remis : {error}", hm(y));
            }
            return Ok((0, false));
        }
        playlist.touch();

        let mut incidents = Vec::new();
        let resume = if kept.is_empty() && restored.is_empty() {
            format!("elle couvre toute l'heure de {hour_label}")
        } else if aligned {
            format!("l'heure de {hour_label} reprendra à {resume_local}")
        } else {
            format!("l'heure de {hour_label} partira à son heure")
        };
        let lines = &hours[0].lines;
        if !removed.is_empty() {
            let lost = if removed.len() == 1 {
                "ne passe plus".to_owned()
            } else {
                format!("ne passent plus ({})", removed.len())
            };
            let names = names_of(removed.iter().map(|p| &*lines[p.row]));
            let message = format!("Heure libre de {free_label} : elle finit maintenant à {resume_local} ; {resume} ; {lost} : {names}");
            incidents.extend(memory.free_incident(station_id, y, now_utc, message));
        }
        if !restored.is_empty() {
            let back = if restored.len() == 1 {
                "passe de nouveau".to_owned()
            } else {
                format!("passent de nouveau ({})", restored.len())
            };
            let when = if aligned {
                format!("à {resume_local}")
            } else {
                "avant l'heure".to_owned()
            };
            let names = names_of(restored.iter().map(|k| &*lines[*k]));
            let message = format!("Heure libre de {free_label} : elle finit plus tôt, {when} ; {resume} ; {back} : {names}");
            incidents.extend(memory.free_incident(station_id, y, now_utc, message));
        }
        self.raise_incidents(&mut incidents);
        tracing::info!(
            "Heure {} UTC recalee apres l'heure libre : {}, {} non diffuse(s), {} remis, heures imposees {}",
            hm(y),
            if aligned {
                format!("reprise a {} UTC", hms(resume_at))
            } else {
                "a son heure".to_owned()
            },
            removed.len(),
            restored.len(),
            if timing_changed { "retouchees" } else { "inchangees" }
        );
        Ok((removed.len() + restored.len() + usize::from(timing_changed) + intruders, covered))
    }

    /// Ecrit l'heure recalee avec les heures de ses ecrans ; rend ces heures, et de quoi les remettre comme avant.
    async fn save_realigned(
        &self,
        db: &mut RadioDbContext,
        station_id: i32,
        stored: StoredHour,
        screens_of_hour: &[i32],
    ) -> Result<(Vec<StoredHour>, Before)> {
        let rows: Vec<&LogEntryRow> = stored.lines.iter().map(|r| &**r).collect();
        let screens = loaded_screens(db, station_id, stored.hour.hour_start_utc, &rows, screens_of_hour).await?;
        let mut hours: Vec<StoredHour> = std::iter::once(stored).chain(screens).collect();
        let before = Before::of(&hours);
        save_hours(db, &mut hours).await?;
        Ok((hours, before))
    }

    /// L'heure qui suit une heure libre est deja partie : si elle est partie plus tot que prevu (l'heure libre a fini avant sa fin projetee, PLAY NEXT pendant l'emission
    /// par exemple), les lignes sautees a cause de l'heure libre et prevues a partir de la vraie fin reviennent juste apres la ligne qui joue (le top a son heure si la
    /// vraie fin precede l'heure : le bouche-trou comble le trou devant lui), jamais dans les [`REALIGN_GUARD`] qui precedent la fin de la ligne qui joue. La ligne
    /// partie en avance ne repasse pas. La base d'abord, la playlist ensuite. Puis le filet : un repere souple de l'heure que l'antenne atteindrait en avance perd son
    /// heure.
    async fn after_early_start(
        &self,
        db: &mut RadioDbContext,
        pass: &Realign<'_>,
        stored: StoredHour,
        codes: &ScreenCodes,
        snap: &[PlaylistEntry],
        memory: &mut Memory,
    ) -> Result<usize> {
        let y = stored.hour.hour_start_utc;
        let restored = self.restore_after_early_start(db, pass, stored, codes, snap, memory).await?;
        Ok(restored + soft_guard(pass.store, y, pass.now_utc))
    }

    async fn restore_after_early_start(
        &self,
        db: &mut RadioDbContext,
        pass: &Realign<'_>,
        mut stored: StoredHour,
        codes: &ScreenCodes,
        snap: &[PlaylistEntry],
        memory: &mut Memory,
    ) -> Result<usize> {
        let Realign {
            station_id,
            store,
            now_utc,
            tz,
            ..
        } = *pass;
        let (y, playlist) = (stored.hour.hour_start_utc, store.playlist());
        let started = |e: &&PlaylistEntry| {
            e.log_hour_utc == Some(y) && e.started_at_utc.is_some() && matches!(e.status, EntryStatus::Playing | EntryStatus::Played)
        };
        let Some(first) = snap.iter().filter(started).min_by_key(|e| e.started_at_utc) else {
            return Ok(0);
        };
        let real_end = first.started_at_utc.unwrap_or(now_utc);
        let playing = snap.iter().rfind(|e| e.status == EntryStatus::Playing);
        let Some(playing) = playing.filter(|e| e.log_hour_utc == Some(y)) else {
            return Ok(0);
        };
        let Some(k) = stored.lines.iter().position(|r| r.playlist_entry_id == Some(first.id)) else {
            return Ok(0);
        };
        if k == 0 || stored.hour.is_free || handover_utc(snap, now_utc) - now_utc < REALIGN_GUARD {
            return Ok(0);
        }
        let from = resume_index(stored.lines.iter().map(|r| &**r), real_end);
        let lines = &stored.lines;
        let is_back = |k: &usize| lines[*k].state == 3 && has_free_hour_note(&lines[*k]) && !lines[*k].is_empty_voice_slot();
        let back: Vec<usize> = (from..k).filter(is_back).collect();
        if back.is_empty() {
            return Ok(0);
        }
        let entry = |k: &usize| {
            let mut e = to_entry(&lines[*k], y, codes, playlist.new_id());
            // Le top revient a son heure s'il est encore a venir ; une heure imposee deja passee (ou trop proche) partirait en retard ou couperait.
            if is_soft_or_hard(&e) && e.imposed_start_utc().is_none_or(|t| t - now_utc < REALIGN_GUARD) {
                clear_time(&mut e);
            }
            e.log_hour_utc = Some(y);
            e.origin = EntryOrigin::Log;
            e
        };
        let entries: Vec<PlaylistEntry> = back.iter().map(entry).collect();
        // 1) La base d'abord.
        let screens_of_hour = screen_ids(stored.lines.iter().map(|r| &**r));
        restore_rows(&mut stored.lines, &back, &entries);
        let (mut hours, before) = match self.save_realigned(db, station_id, stored, &screens_of_hour).await {
            Ok(saved) => saved,
            Err(error) => {
                self.retry_later(pass, y);
                tracing::warn!(
                    "Heure {} UTC : lignes a remettre non ecrites dans le log, playlist inchangee, nouvel essai dans {} s : {error}",
                    hm(y),
                    REALIGN_RETRY.num_seconds()
                );
                return Ok(0);
            }
        };
        // 2) Puis la playlist, si la ligne a l'antenne est toujours la meme ; sinon le log est remis comme avant.
        let done = playlist.with(|list| {
            if list.iter().rfind(|e| e.status() == EntryStatus::Playing).map(EntryRef::id) != Some(playing.id) {
                return false;
            }
            let at = list.iter().position(EntryRef::is_pending).unwrap_or(list.len());
            list.splice(at..at, entries.into_iter().map(EntryRef::new));
            true
        });
        if !done {
            before.put_back(&mut hours);
            if let Err(error) = save_hours(db, &mut hours).await {
                self.retry_later(pass, y);
                tracing::warn!("Heure {} UTC : log des lignes remises non retabli : {error}", hm(y));
            }
            return Ok(0);
        }
        playlist.touch();
        let count = back.len();
        let again = if count == 1 {
            "passe de nouveau, juste après".to_owned()
        } else {
            format!("passent de nouveau, juste après ({count})")
        };
        let message = format!(
            "Heure libre finie plus tôt, à {} : l'heure de {} a repris sur « {} » ; {again} : {}",
            second_text(real_end, tz),
            hour_text(y, tz),
            media_delete_rules::label(Some(&first.artist), Some(&first.title)),
            names_of(back.iter().map(|k| &*hours[0].lines[*k]))
        );
        self.raise_incidents(&mut memory.free_incident(station_id, y, now_utc, message).into_iter().collect());
        tracing::info!(
            "Heure {} UTC partie plus tot apres l'heure libre ({} UTC) : {count} ligne(s) remise(s) apres la ligne a l'antenne",
            hm(y),
            hms(real_end)
        );
        Ok(count)
    }
}

/// Lignes de log de nouveau dans la playlist, chacune liee a sa ligne.
fn restore_rows(lines: &mut [Tracked<LogEntryRow>], restored: &[usize], entries: &[PlaylistEntry]) {
    for (k, e) in restored.iter().zip(entries) {
        let r = &mut lines[*k];
        r.state = 1;
        r.note = own_note(r);
        r.playlist_entry_id = Some(e.id);
    }
}

/// Filet contre le silence : en enchainant ce qui reste a venir de l'heure `y` depuis la fin de la ligne a l'antenne, un repere souple que l'antenne atteindrait en avance
/// perd son heure : jamais d'attente en silence apres une heure libre (un repere souple n'a pas de bouche-trou, une heure fixe si). Rend le nombre de reperes retires.
fn soft_guard(store: &dyn LoaderPlaylist, y: DateTime, now_utc: DateTime) -> usize {
    let soft = store.playlist().with(|list| {
        let start = handover_utc(list, now_utc);
        soft_never_waits(pending_of_hour(list, y), start)
    });
    if soft > 0 {
        store.playlist().touch();
        tracing::info!(
            "Heure {} UTC : {soft} repere(s) souple(s) atteint(s) en avance apres l'heure libre, sans attente (jamais de silence)",
            hm(y)
        );
    }
    soft
}

impl Memory {
    /// L'incident `message` de l'heure `y`, s'il n'a pas deja ete ecrit.
    fn free_incident(&mut self, station_id: i32, y: DateTime, now_utc: DateTime, message: String) -> Option<IncidentDto> {
        self.free_incidents.retain(|(_, hour, _)| *hour >= now_utc - TimeDelta::hours(4));
        let new = self.free_incidents.insert((station_id, y, message.clone()));
        new.then(|| programming_incident(now_utc, message))
    }
}
