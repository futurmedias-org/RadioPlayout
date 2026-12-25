//! Heure libre, suite (contrat 1.31, complement ADR-0011 du 2026-11-17) : marquer une heure deja chargee, savoir si une heure libre est a l'antenne (evenements a heure
//! fixe), et la meme regle sur la playlist du flux de secours.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use chrono::TimeDelta;
use radio_audio::TimeSpan;
use radio_automation::playlist_edit_rules::PlaylistEditContext;
use radio_automation::{EntryOrigin, EntryRef, EntryStatus, EntryTiming, PlaylistEntry, PlaylistRow, air_time};
use radio_contracts::{
    ConflictSeverity, DateTime, ScheduleConflictDto, ScheduleConflictKind, TimeZone, free_hour_on_air_rules, free_hour_rules,
};
use radio_server_data::{LogEntryRow, LogHourRow, RadioDbContext, RotationRules, params};
use radio_server_encoders::UtcNow;

use super::free_hours::{clear_past_time, free_intruders, pending_of_hour, project_before_hour, soft_never_waits};
use super::regeneration::{conflict, info_note, project_hour};
use super::{
    EditContext, LoaderPlaylist, LogLoader, air_ms, clear_time, hour_text, is_soft_or_hard, main_hour, save_hours, time_zone, to_the_end,
};
use crate::grid_time::floor_hour;
use crate::scheduling::dotnet::{dm, fmt_ms, hm, universal};
use crate::scheduling::error::Result;
use crate::scheduling::loaded_hour_tail::HARD_GUARD;
use crate::scheduling::scheduling_mapping as mapping;
use crate::scheduling::scheduling_service::{StoredHour, free_hour_duration};

/// Issue du marquage d'une heure chargee : refus (phrase d'operateur) ou nombre de lignes de la playlist dont l'heure imposee a ete retiree.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoadedHourFree {
    pub ok: bool,
    pub refusal: Option<String>,
    pub retimed: usize,
}

impl LoadedHourFree {
    fn refused(why: String) -> Result<Self> {
        Ok(LoadedHourFree {
            refusal: Some(why),
            ..LoadedHourFree::default()
        })
    }

    fn done(retimed: usize) -> Result<Self> {
        Ok(LoadedHourFree {
            ok: true,
            refusal: None,
            retimed,
        })
    }
}

/// Le geste « heure libre » sur une heure chargee.
struct Marking<'a> {
    station_id: i32,
    hour: DateTime,
    is_free: bool,
    by: Option<&'a str>,
    from: Option<&'a str>,
}

impl LogLoader {
    /// Marque (ou demarque) heure libre une heure principale deja chargee dans la playlist d'antenne, tant qu'elle n'a pas commence. Refus avec la raison : heure passee
    /// ou deja commencee (une de ses lignes partie, sautee, engagee par le moteur ou qui part dans moins de `free_hour_on_air_rules::IMMINENT_GUARD`), plus aucune de
    /// ses lignes a venir, heure suivante deja chargee (comme pour une heure planifiee). Marquer applique la regle de l'heure libre a ses lignes en attente : heures
    /// fixes et souples retirees, sauf celle de sa premiere ligne du log (son top) ; demarquer ne remet rien (comme pour une heure planifiee). La base d'abord (marque,
    /// heures du log, duree et conflits, version, auteur), la playlist ensuite, en une fois, si elle n'a pas bouge depuis la lecture (sinon la base est remise comme
    /// avant). La garde de recalage connait aussitot la marque : l'heure suivante, chargee plus tard (H:45), reprend calee sur sa fin.
    #[allow(clippy::too_many_arguments)]
    pub async fn set_loaded_hour_free(
        &self,
        station_id: i32,
        store: &Arc<dyn LoaderPlaylist>,
        hour_start_utc: DateTime,
        is_free: bool,
        utc_now: &UtcNow,
        edit_context: Option<&EditContext>,
        by: Option<&str>,
        from: Option<&str>,
    ) -> Result<LoadedHourFree> {
        let (loader, store, utc_now, edit_context) = (self.clone(), Arc::clone(store), utc_now.clone(), edit_context.cloned());
        let (by, from) = (by.map(str::to_owned), from.map(str::to_owned));
        to_the_end(async move {
            let marking = Marking {
                station_id,
                hour: floor_hour(hour_start_utc),
                is_free,
                by: by.as_deref(),
                from: from.as_deref(),
            };
            loader.mark_loaded(&marking, &*store, &utc_now, edit_context.as_ref()).await
        })
        .await
    }

    async fn mark_loaded(
        &self,
        marking: &Marking<'_>,
        store: &dyn LoaderPlaylist,
        utc_now: &UtcNow,
        edit_context: Option<&EditContext>,
    ) -> Result<LoadedHourFree> {
        let Marking {
            station_id,
            hour: h,
            is_free,
            by,
            from,
        } = *marking;
        let _gate = self.gate.lock().await;
        let (now, playlist) = (utc_now(), store.playlist());
        let mut db = self.db.context();
        let db = &mut db;
        let Some(mut stored) = main_hour(db, station_id, h).await? else {
            return LoadedHourFree::refused("cette heure n'est pas encore générée : générez la programmation d'abord.".into());
        };
        let tz = time_zone(db, station_id).await?;
        let label = hour_text(h, tz);
        let verb = if is_free { "marquée" } else { "démarquée" };
        if stored.hour.state != 1 {
            return LoadedHourFree::refused(format!(
                "l'heure de {label} n'est plus chargée dans la playlist d'antenne : réessayez."
            ));
        }
        if stored.hour.is_free == is_free {
            // Deja dans l'etat demande en base : rien a ecrire. Une heure libre dont la playlist n'a pas suivi (redemarrage entre la base et l'ecriture differee de la
            // playlist, remise en etat de la base en echec) est reparee ici : retrait des heures imposees sur ses lignes en attente, idempotent.
            self.remember_free(station_id, h, is_free);
            let context = edit_context.map(|c| c());
            let top = top_entry_id(stored.lines.iter().map(|r| &**r));
            return LoadedHourFree::done(if is_free {
                repair_free_hour_times(store, h, top, now, context.as_ref())
            } else {
                0
            });
        }
        if h + TimeDelta::hours(1) <= now {
            return LoadedHourFree::refused(format!(
                "l'heure de {label} est passée : elle ne peut plus être {verb} heure libre."
            ));
        }
        let next = "`StationId` = ? AND `LogListId` = 0 AND `HourStartUtc` = ? AND `State` = 1";
        if db
            .query::<LogHourRow>()
            .filter(next, params![station_id, h + TimeDelta::hours(1)])
            .any()
            .await?
        {
            return LoadedHourFree::refused(format!(
                "l'heure qui suit celle de {label} est déjà chargée dans la playlist d'antenne : {label} ne peut plus être {verb} heure libre. Retirez d'abord l'heure suivante de la playlist (elle reviendra à son heure), puis réessayez."
            ));
        }

        let snap = playlist.snapshot();
        let mine: Vec<&PlaylistEntry> = snap.iter().filter(|e| e.log_hour_utc == Some(h)).collect();
        if mine.iter().any(|e| !e.is_pending()) {
            return LoadedHourFree::refused(format!(
                "l'heure de {label} a déjà commencé à l'antenne : elle ne peut plus être {verb} heure libre."
            ));
        }
        if mine.is_empty() {
            return LoadedHourFree::refused(format!(
                "plus aucune ligne de l'heure de {label} n'est à venir dans la playlist d'antenne : rien à {}.",
                if is_free { "marquer" } else { "démarquer" }
            ));
        }
        if let Some(why) = starts_soon(&snap, &mine, h, now, edit_context.map(|c| c()).as_ref()) {
            return LoadedHourFree::refused(format!("l'heure de {label} {why} : elle ne peut plus être {verb} heure libre."));
        }

        // Lignes de la playlist dont l'heure imposee est retiree : toutes celles de l'heure, sauf la premiere ligne du log (son top).
        let is_top = |e: &PlaylistEntry| {
            stored
                .lines
                .iter()
                .find(|r| r.playlist_entry_id == Some(e.id))
                .is_some_and(|r| r.position == 0)
        };
        let strip: HashSet<i64> = mine
            .iter()
            .filter(|e| is_free && is_soft_or_hard(e) && !is_top(e))
            .map(|e| e.id)
            .collect();
        let expected: Vec<i64> = mine.iter().map(|e| e.id).collect();

        // 1) La base d'abord : marque, heures du log, duree et conflits, audit de l'heure.
        let before = stored.clone();
        self.mark_row(db, marking, &mut stored, snap, &strip, now, tz).await?;
        if let Err(error) = save_hours(db, [&mut stored]).await {
            tracing::warn!(
                "Heure {} UTC : marque heure libre non enregistree, playlist inchangee : {error}",
                hm(h)
            );
            return LoadedHourFree::refused(format!(
                "le log de l'heure de {label} n'a pas pu être enregistré : rien n'a changé, réessayez."
            ));
        }

        // 2) Puis la playlist, en une fois, si l'heure n'a pas bouge depuis la lecture (aucune ligne partie, meme ordre, rien d'engage).
        let committed = edit_context.map(|c| c()).and_then(|c| c.is_committed);
        let applied = playlist.with(|list| {
            let live: Vec<&EntryRef> = list.iter().filter(|e| e.log_hour_utc() == Some(h)).collect();
            let moved = live.iter().any(|e| !e.is_pending()) || !live.iter().map(|e| e.id()).eq(expected.iter().copied());
            if moved || committed.as_ref().is_some_and(|committed| expected.iter().any(|id| committed(*id))) {
                return false;
            }
            live.iter().filter(|e| strip.contains(&e.id())).for_each(|e| e.update(clear_time));
            true
        });
        if !applied {
            *stored.hour = before.hour.into_inner();
            for (r, was) in stored.lines.iter_mut().zip(before.lines) {
                **r = was.into_inner();
            }
            if let Err(error) = save_hours(db, [&mut stored]).await {
                tracing::warn!("Heure {} UTC : marque heure libre non remise apres un refus : {error}", hm(h));
            }
            return LoadedHourFree::refused(format!(
                "l'antenne a avancé pendant le geste (une ligne de {label} est partie ou a bougé) : rien n'a changé, réessayez."
            ));
        }
        self.remember_free(station_id, h, is_free); // la garde de recalage le sait sans relire la base
        if !strip.is_empty() {
            playlist.touch();
        }
        tracing::info!(
            "Heure {} UTC deja chargee {} par {}{} : {} heure(s) imposee(s) retiree(s) dans la playlist",
            hm(h),
            if is_free { "passee en heure libre" } else { "rendue ordinaire" },
            by.unwrap_or("opérateur"),
            from.map(|f| format!(" ({f})")).unwrap_or_default(),
            strip.len()
        );
        LoadedHourFree::done(strip.len())
    }

    /// Pose la marque, les heures du log, la duree et les conflits d'une heure chargee, sans rien ecrire. `strip` : lignes de la playlist `snap` qui perdent leur heure.
    #[allow(clippy::too_many_arguments)]
    async fn mark_row(
        &self,
        db: &mut RadioDbContext,
        marking: &Marking<'_>,
        stored: &mut StoredHour,
        mut snap: Vec<PlaylistEntry>,
        strip: &HashSet<i64>,
        now: DateTime,
        tz: TimeZone,
    ) -> Result<()> {
        let Marking {
            station_id,
            hour: h,
            is_free,
            by,
            from,
        } = *marking;
        if is_free {
            for r in stored
                .lines
                .iter_mut()
                .filter(|r| r.position >= 1 && r.timing != EntryTiming::Normal.value())
            {
                r.timing = EntryTiming::Normal.value();
                r.fixed_time_utc = None;
            }
        }
        let by = by.unwrap_or("opérateur");
        let row = &mut *stored.hour;
        row.is_free = is_free;
        row.is_manually_edited = true;
        row.version += 1;
        row.edited_by = Some(by.to_owned());
        row.edited_from = from.map(str::to_owned);
        row.edited_at_utc = Some(now);
        snap.iter_mut().filter(|e| strip.contains(&e.id)).for_each(clear_time);
        let screens = match &self.scheduling {
            Some(scheduling) => scheduling.screens_to_come(station_id, h, now).await?,
            None => Vec::new(),
        };
        (row.planned_ms, row.delta_ms, _) = project_hour(&snap, h, now, &screens);
        let mut conflicts = mapping::conflicts_from_json(&row.conflicts_json);
        conflicts.retain(|c| !matches!(c.kind, ScheduleConflictKind::HourOverrun | ScheduleConflictKind::HourUnderrun));
        if is_free {
            free_hour_duration(h, row.planned_ms, &mut conflicts, tz);
        } else {
            conflicts.extend(ordinary_overrun(db, station_id, h, row.delta_ms).await?);
        }
        let suffix = |open: &str, close: &str| from.map(|f| format!("{open}{f}{close}")).unwrap_or_default();
        let (local, version) = (now.in_zone(tz), row.version);
        let stripped = match strip.len() {
            0 => String::new(),
            n => format!(" : {n} heure(s) fixe(s) ou souple(s) retirée(s) dans la playlist d'antenne"),
        };
        conflicts.push(info_note(
            h,
            format!(
                "{} une fois chargée, le {} à {} par {by}{} · v{version}{stripped}",
                if is_free { "Passée en heure libre" } else { "Rendue ordinaire" },
                dm(local),
                hm(local),
                suffix(" (", ")")
            ),
            format!("v{version} · {by}{} · {}", suffix(" @ ", ""), universal(now)),
        ));
        row.conflicts_json = mapping::conflicts_to_json(&conflicts);
        Ok(())
    }

    /// Garde : reparation des heures libres actives ([`repair_free_hour_times`]), le top relu dans le log de chaque heure (une lecture par heure libre active, seulement
    /// quand il y en a une).
    pub(super) async fn repair_active_free_hours(
        &self,
        db: &mut RadioDbContext,
        station_id: i32,
        store: &dyn LoaderPlaylist,
        active: &[DateTime],
        now_utc: DateTime,
    ) -> Result<usize> {
        let mut changed = 0;
        for f in active {
            // Heure pas chargee (ou supprimee) : rien a reparer.
            let Some(stored) = main_hour(db, station_id, *f)
                .await?
                .filter(|h| h.hour.state == 1 && !h.lines.is_empty())
            else {
                continue;
            };
            changed += repair_free_hour_times(store, *f, top_entry_id(stored.lines.iter().map(|r| &**r)), now_utc, None);
        }
        Ok(changed)
    }

    /// Au demarrage de la station : la marque des heures deja dans la playlist (rechargee de la base) entre dans la memoire de la garde, en une lecture. Une heure libre
    /// chargee avant un redemarrage est ainsi connue tout de suite, en ASSIST aussi, sans lecture au moment d'un evenement. Ne recule jamais une valeur posee.
    pub async fn warm_free_hours(&self, station_id: i32, store: &dyn LoaderPlaylist) -> Result<()> {
        let hours: HashSet<DateTime> = store.playlist().with(|list| list.iter().filter_map(|e| e.log_hour_utc()).collect());
        self.known_free(station_id, hours).await?;
        Ok(())
    }

    /// Heure libre a l'antenne, pour les evenements a heure fixe : la ligne qui joue est d'une heure libre, ou hors log a la suite d'une heure libre (ecran insere, ajout
    /// a la main) sans qu'aucune ligne d'une heure suivante soit partie. Un bouche-trou a l'antenne n'en est pas : l'heure libre a fini, il comble le trou devant une
    /// heure fixe. Rend le debut de cette heure libre, `None` sinon (rien a l'antenne, heure ordinaire, bouche-trou). Decision en memoire : une lecture de la base
    /// seulement pour une heure encore inconnue de la garde (une fois).
    pub async fn free_hour_on_air(&self, station_id: i32, store: &dyn LoaderPlaylist) -> Result<Option<DateTime>> {
        let hour = store.playlist().with(|list| {
            let playing = list.iter().rposition(|e| e.status() == EntryStatus::Playing)?;
            if list[playing].with(|e| e.origin == EntryOrigin::Filler) {
                return None;
            }
            list[..=playing].iter().rev().find_map(EntryRef::log_hour_utc)
        });
        let Some(hour) = hour else { return Ok(None) };
        Ok(self.known_free(station_id, [hour]).await?.into_iter().next())
    }
}

/// Ligne de playlist du top d'une heure libre, comme au chargement et au marquage : la ligne de position 0 du log, quelle que soit son heure (souple, fixe a :00:05) et sa
/// place dans la playlist (une ligne deplacee devant elle n'y change rien). Un emplacement voice track vide en tete, retire au chargement, passe son heure a la ligne
/// suivante : c'est elle alors. `None` si la premiere ligne du log n'est pas dans la playlist (sautee, retiree) : plus de top a garder. `rows` : dans l'ordre du log.
pub fn top_entry_id<'a>(rows: impl IntoIterator<Item = &'a LogEntryRow>) -> Option<i64> {
    rows.into_iter()
        .find(|r| r.playlist_entry_id.is_some() || !r.is_empty_voice_slot())?
        .playlist_entry_id
}

/// Reparation d'une heure libre chargee dont la playlist a garde des heures imposees (marquage a moitie applique : redemarrage entre la base et l'ecriture differee de la
/// playlist, remise en etat de la base en echec). Sur ses lignes en attente, toute heure fixe ou souple est retiree, sauf celle de son top (`top_id`, [`top_entry_id`] :
/// la meme regle que le chargement et le marquage) ; jamais une ligne deja prechargee, engagee par le moteur (`context`) ou dont l'heure fixe tombe dans moins de
/// [`HARD_GUARD`]. Idempotent : sans heure imposee a retirer, rien ne change (le cas d'une heure marquee au planning). Rend le nombre de lignes retouchees.
pub fn repair_free_hour_times(
    store: &dyn LoaderPlaylist,
    free_hour: DateTime,
    top_id: Option<i64>,
    now_utc: DateTime,
    context: Option<&PlaylistEditContext>,
) -> usize {
    let committed = context.and_then(|c| c.is_committed.as_ref());
    let left = |e: &PlaylistEntry| {
        e.log_hour_utc == Some(free_hour)
            && e.is_pending()
            && is_soft_or_hard(e)
            && Some(e.id) != top_id
            && e.status != EntryStatus::Loaded
            && !committed.is_some_and(|committed| committed(e.id))
            && !e.imposed_start_utc().is_some_and(|t| t - now_utc < HARD_GUARD)
    };
    let repaired = store
        .playlist()
        .with(|list| list.iter().filter(|e| e.with(left)).map(|e| e.update(clear_time)).count());
    if repaired > 0 {
        store.playlist().touch();
        tracing::warn!(
            "Heure libre {} UTC : {repaired} heure(s) imposee(s) restee(s) dans la playlist (marquage a moitie applique), retiree(s)",
            hm(free_hour)
        );
    }
    repaired
}

/// L'heure a-t-elle deja commence pour un geste ? Une de ses lignes est engagee par le moteur, ou sa premiere ligne part dans moins de
/// `free_hour_on_air_rules::IMMINENT_GUARD` (projection de ce qui passe avant elle, son heure imposee comprise). Rend la raison, `None` sinon.
fn starts_soon(
    snap: &[PlaylistEntry],
    mine: &[&PlaylistEntry],
    h: DateTime,
    now: DateTime,
    context: Option<&PlaylistEditContext>,
) -> Option<String> {
    if let Some(committed) = context.and_then(|c| c.is_committed.as_ref())
        && mine.iter().any(|e| committed(e.id))
    {
        return Some("part déjà à l'antenne".into());
    }
    let before = project_before_hour(snap, h, &HashSet::new(), now, &[]);
    let first = mine[0];
    let start = air_time::next_start_at(before.end_utc, TimeSpan::ZERO, first.timing, first.imposed_start_utc()).max(now);
    let guard = free_hour_on_air_rules::IMMINENT_GUARD;
    (start - now < guard).then(|| format!("part dans moins de {} secondes", guard.num_seconds()))
}

/// Heure rendue ordinaire : son conflit de duree redevient celui d'une heure ordinaire (au-dela de la tolerance de la station).
async fn ordinary_overrun(db: &mut RadioDbContext, station_id: i32, h: DateTime, delta_ms: i32) -> Result<Option<ScheduleConflictDto>> {
    let rules = db.query::<RotationRules>().filter("`StationId` = ?", params![station_id]);
    let tolerance = rules.column::<i32>("`HourToleranceSec`").await?.unwrap_or(0);
    if i64::from(delta_ms) <= i64::from(tolerance.max(0)) * 1000 {
        return Ok(None);
    }
    let severity = if delta_ms > 180_000 {
        ConflictSeverity::Warning
    } else {
        ConflictSeverity::Info
    };
    let message = format!(
        "L'heure dépasse 60:00 de {} dans la playlist d'antenne : le dernier titre sera coupé par le repère de l'heure suivante ou la décalera.",
        fmt_ms(delta_ms.into())
    );
    let detail = format!("rendue ordinaire une fois chargée · tolérance {tolerance} s");
    Ok(Some(conflict(ScheduleConflictKind::HourOverrun, severity, h, message, detail)))
}

/// La regle de l'heure libre sur une playlist sans base (flux de secours, sous le verrou de sa playlist) : chaque heure `y` en attente, pas encore partie, qui suit une
/// heure libre (`free_hours`) encore a l'antenne ou en attente, et que cette heure libre deborde (meme projection [`project_before_hour`] et meme regle que le chargement,
/// sans les ecrans que leur evenement inserera : le secours n'execute pas d'action) :
/// - ordinaire : les lignes prevues avant la reprise sortent de la playlist (jamais au milieu d'un ecran) ; toute heure imposee deja passee a la reprise est retiree (son
///   top compris) ; un repere souple atteint en avance perd son heure ; une ligne hors log a heure imposee avant la reprise passe a la reprise ;
/// - libre elle aussi : elle suit, sans heure imposee.
///
/// Une heure que l'heure libre ne deborde pas (ou qui a deja ete calee par le serveur) ne change pas. `only` : heures a traiter (`None` = toutes). Rend les heures
/// entierement couvertes (plus aucune ligne) et le nombre de lignes retirees ou retouchees ; rien sans heure libre.
pub fn apply_free_hours_offline<E: PlaylistRow>(
    list: &mut Vec<E>,
    free_hours: &HashSet<DateTime>,
    now_utc: DateTime,
    only: Option<&HashSet<DateTime>>,
) -> (Vec<DateTime>, usize) {
    let mut covered = Vec::new();
    let mut changed = 0;
    if free_hours.is_empty() {
        return (covered, 0);
    }
    let pending_hour = |e: &PlaylistEntry| e.log_hour_utc.filter(|_| e.is_pending());
    let mut hours: Vec<DateTime> = list.iter().filter_map(|e| e.read(pending_hour)).collect();
    hours.sort_unstable();
    hours.dedup();
    for y in hours {
        if only.is_some_and(|only| !only.contains(&y)) {
            continue;
        }
        if list.iter().any(|e| e.read(|e| e.log_hour_utc == Some(y) && !e.is_pending())) {
            continue; // deja partie : rien n'y est recale sur le secours
        }
        if !super::hours_to_come(list).iter().any(|f| *f < y && free_hours.contains(f)) {
            continue;
        }
        let before = project_before_hour(list, y, free_hours, now_utc, &[]);
        if !before.overruns(y) {
            continue;
        }
        let resume_at = before.end_utc;
        let y_free = free_hours.contains(&y);
        let is_mine = |e: &PlaylistEntry| pending_hour(e) == Some(y);
        let mut not_aired = 0;
        if !y_free {
            let mut screens: HashMap<String, i32> = HashMap::new();
            let mut lines = Vec::new();
            for e in list.iter() {
                e.read(|e| {
                    if is_mine(e) {
                        let next = screens.len() as i32 + 1;
                        let screen = e.screen.as_ref().map(|s| *screens.entry(s.clone()).or_insert(next));
                        lines.push((e.scheduled_at_utc.or(e.fixed_time_utc).unwrap_or(y), air_ms(e), screen));
                    }
                });
            }
            not_aired = free_hour_rules::resume_index(&lines, resume_at);
        }
        let mut seen = 0;
        list.retain(|e| {
            let mine = e.read(is_mine);
            seen += usize::from(mine);
            !mine || seen > not_aired
        });
        changed += not_aired;
        for e in list.iter_mut().filter(|e| e.read(is_mine)) {
            changed += usize::from(e.write(|e| clear_past_time(e, resume_at, y_free)));
        }
        changed += free_intruders(list, y, resume_at);
        match list.iter().position(|e| e.read(is_mine)) {
            Some(first) => changed += soft_never_waits(pending_of_hour(&mut list[first..], y), resume_at),
            None => covered.push(y),
        }
    }
    (covered, changed)
}
