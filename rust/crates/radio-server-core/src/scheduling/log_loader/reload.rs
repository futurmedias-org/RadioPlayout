//! « Recharger l'heure » (contrat 1.35, complement ADR-0011 du 2026-11-17).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use chrono::TimeDelta;
use radio_automation::{EntryRef, PlaylistEntry};
use radio_contracts::{DateTime, LoadedHourLineDto, LoadedHourReloadDto, ScheduleConflictKind, TimeZone, loaded_hour_reload, text};
use radio_server_data::{LogEntryRow, LogHourRow, MediaItem, RadioDbContext, list, params, transaction};
use radio_server_encoders::UtcNow;

use super::regeneration::info_note;
use super::{
    AirHeldBy, LoaderPlaylist, LogLoader, announce, free_hour_still_on_air, hour_text, line_ms, main_hour, plain_rows, playlist_line,
    screen_codes, screen_ids, time_zone, to_entry, to_the_end,
};
use crate::error::CoreError;
use crate::grid_time::floor_hour;
use crate::scheduling::dotnet::{dm, hm, hms};
use crate::scheduling::error::Result;
use crate::scheduling::loaded_hour_reconciliation::{LoadedHourReconciliation, PlanRequest, dropped_ids};
use crate::scheduling::scheduling_mapping as mapping;
use crate::scheduling::scheduling_service::StoredHour;

/// Refus quand le log change entre la relecture et l'ecriture des liens en attente : rien n'a bouge.
pub const RELOAD_LOG_CHANGED: &str = "le LOG a changé : rechargez de nouveau";

/// Demande de [`LogLoader::reload_loaded_hour`].
#[derive(Clone)]
pub struct ReloadRequest {
    /// Faux : apercu, rien n'est ecrit.
    pub confirmed: bool,
    /// Jeton de l'apercu confirme.
    pub preview_token: Option<String>,
    /// Garder les lignes ajoutees a la main dans la playlist.
    pub keep_manual: bool,
    pub requested_by: Option<String>,
    pub requested_from: Option<String>,
    /// Studio local qui tient l'antenne (relu avant le rapprochement).
    pub air_held_by: Option<AirHeldBy>,
}

impl Default for ReloadRequest {
    fn default() -> Self {
        ReloadRequest {
            confirmed: false,
            preview_token: None,
            keep_manual: true,
            requested_by: None,
            requested_from: None,
            air_held_by: None,
        }
    }
}

/// Un rechargement en cours : l'heure lue et ce qui change.
struct Reload {
    hour: DateTime,
    tz: TimeZone,
    row: LogHourRow,
    plan: LoadedHourReconciliation,
}

impl Reload {
    fn line(&self, e: &PlaylistEntry, reason: Option<&str>) -> LoadedHourLineDto {
        playlist_line(e, &self.plan.starts, reason)
    }

    fn row_line(&self, r: &LogEntryRow) -> LoadedHourLineDto {
        LoadedHourLineDto {
            playlist_entry_id: None,
            kind: r.kind,
            title: r.title.clone(),
            artist: r.artist.clone(),
            start_utc: Some(self.plan.starts.get(&-r.id).copied().unwrap_or(r.scheduled_at_utc)),
            air_length_ms: line_ms(r),
            reason: None,
        }
    }

    /// Ce que l'operateur lit, apercu ou resultat.
    fn report(&self) -> LoadedHourReloadDto {
        let plan = &self.plan;
        let lines = |entries: &[PlaylistEntry]| entries.iter().map(|e| self.line(e, None)).collect();
        let missing = |r: &LogEntryRow| LoadedHourLineDto {
            reason: Some(loaded_hour_reload::MISSING_REASON.into()),
            ..self.row_line(r)
        };
        LoadedHourReloadDto {
            hour_start_utc: self.hour,
            from_utc: plan.from_utc,
            frozen: plan.frozen as i32,
            added: plan.added.iter().map(|r| self.row_line(r)).collect(),
            removed: lines(&plan.removed),
            moved: lines(&plan.moved),
            retimed: plan.retimed.iter().map(|(e, ..)| self.line(e, None)).collect(),
            kept: plan.kept.iter().map(|(e, why)| self.line(e, Some(why))).collect(),
            too_late: plan
                .too_late
                .iter()
                .map(|r| self.row_line(r))
                .chain(plan.missing.iter().map(missing))
                .collect(),
            warnings: plan.warnings.clone(),
            ..Default::default()
        }
    }

    fn refusal(&self, why: impl Into<String>) -> LoadedHourReloadDto {
        LoadedHourReloadDto {
            refusal: Some(why.into()),
            ..self.report()
        }
    }

    fn preview(&self) -> LoadedHourReloadDto {
        let (plan, report) = (&self.plan, self.report());
        let from = plan.from_utc.map(|f| hms(f.in_zone(self.tz)));
        let mut detail = if plan.changes_playlist() || !report.too_late.is_empty() {
            let r = &report;
            loaded_hour_reload::detail(
                from.as_deref(),
                r.frozen,
                &r.added,
                &r.removed,
                &r.moved,
                &r.retimed,
                &r.kept,
                &r.too_late,
            )
        } else {
            "Rien ne change dans la playlist d'antenne : les modifications du LOG portent sur ce qui ne bouge plus. Le LOG est marqué à jour.".into()
        };
        for warning in &plan.warnings {
            detail.push(' ');
            detail.push_str(warning);
        }
        LoadedHourReloadDto {
            confirm_question: Some(loaded_hour_reload::question(&hm(self.hour.in_zone(self.tz)))),
            confirm_detail: Some(detail),
            preview_token: Some(plan.token.clone()),
            ..report
        }
    }
}

impl LogLoader {
    /// « Recharger l'heure » : la playlist d'antenne d'une heure principale chargee est rapprochee de son log, modifie depuis le chargement
    /// ([`LoadedHourReconciliation`] : rien ne bouge avant ce qui joue, est precharge ou part bientot ; lignes inchangees reutilisees ; ajouts a la main gardes avec
    /// [`ReloadRequest::keep_manual`] ; lignes retirees a la main jamais remises). Sans [`ReloadRequest::confirmed`] : apercu, rien n'est ecrit. Tout se fait sous la
    /// porte du chargeur, « maintenant » relu une fois la porte prise ; aucun tirage. Refus : heure inconnue, pas chargee, passee, libre, qui suit une heure libre
    /// encore a l'antenne, qui joue avant son heure ; studio local qui tient l'antenne ; apercu confirme qui ne decrit plus les memes changements ; antenne qui a bouge
    /// entre la lecture et le rapprochement. La playlist d'abord, en une fois ; le log ensuite (lignes entrees liees, lignes trop tardives a l'etat 3 avec une note,
    /// version jouee) s'il n'a pas change entre-temps : sinon la playlist reste rapprochee et le rechargement suivant adopte ses lignes (aucun doublon).
    pub async fn reload_loaded_hour(
        &self,
        station_id: i32,
        store: &Arc<dyn LoaderPlaylist>,
        hour_start_utc: DateTime,
        utc_now: &UtcNow,
        request: &ReloadRequest,
    ) -> Result<LoadedHourReloadDto> {
        let (loader, store, utc_now, request) = (self.clone(), Arc::clone(store), utc_now.clone(), request.clone());
        let hour = floor_hour(hour_start_utc);
        to_the_end(async move { loader.reload(station_id, &*store, hour, &utc_now, &request).await }).await
    }

    async fn reload(
        &self,
        station_id: i32,
        store: &dyn LoaderPlaylist,
        hour: DateTime,
        utc_now: &UtcNow,
        request: &ReloadRequest,
    ) -> Result<LoadedHourReloadDto> {
        let refused = |why: &str| Ok(LoadedHourReloadDto::refused(hour, why));
        let _gate = self.gate.lock().await;
        let mut db = self.db.context();
        let db = &mut db;
        let stored = main_hour(db, station_id, hour).await?;
        let tz = time_zone(db, station_id).await?;
        let Some(stored) = stored else {
            return refused("heure pas encore générée : générez la programmation d'abord");
        };
        let rows = plain_rows(&stored.lines);
        let row = stored.hour.into_inner();
        let codes = screen_codes(db, station_id, &screen_ids(&rows)).await?;
        let now = utc_now();
        if row.state != 1 {
            return refused(
                "heure pas chargée dans la playlist d'antenne : elle y entrera avec son LOG à jour (« Charger une heure » pour la charger maintenant)",
            );
        }
        if hour + TimeDelta::hours(1) <= now {
            return refused("heure passée : plus rien à recharger");
        }
        let hour_label = hour_text(hour, tz);
        if row.is_free {
            return refused(&format!(
                "l'heure de {hour_label} est une heure libre : elle passe en entier telle qu'elle est. Retouchez-la dans la playlist d'antenne si besoin."
            ));
        }
        let snapshot = store.playlist().snapshot();
        if let Some(free) = free_hour_still_on_air(db, station_id, &snapshot, hour).await? {
            return refused(&format!(
                "l'heure libre de {} est encore à l'antenne : l'heure de {hour_label} reprendra à sa fin, calée sur l'heure. Rechargez-la une fois l'heure libre terminée.",
                hour_text(free, tz)
            ));
        }

        let unavailable = unavailable_rows(db, station_id, &rows).await?;
        let dropped = dropped_ids::read(row.dropped_entry_ids.as_deref());
        let plan = LoadedHourReconciliation::plan(
            &snapshot,
            hour,
            &rows,
            &PlanRequest {
                now_utc: now,
                dropped: &dropped,
                wanted: &|r| to_entry(r, hour, &codes, 0),
                version: row.version,
                keep_manual: request.keep_manual,
                local: &|t| hms(t.in_zone(tz)),
                unavailable: &unavailable,
            },
        );
        if let Some(why) = &plan.refusal {
            return refused(why);
        }
        let work = Reload { hour, tz, row, plan };
        let (row, plan) = (&work.row, &work.plan);
        if !plan.changes_playlist() && !plan.changes_log() && row.loaded_version == Some(row.version) {
            return Ok(work.refusal("rien à recharger : la playlist d'antenne suit déjà le LOG de cette heure"));
        }
        if !request.confirmed {
            return Ok(work.preview());
        }
        if request.preview_token.as_ref().is_some_and(|token| *token != plan.token) {
            return Ok(work.refusal(loaded_hour_reload::PREVIEW_CHANGED));
        }
        if let Some(held_by) = &request.air_held_by
            && let Some(studio) = held_by().await?
        {
            return Ok(work.refusal(format!(
                "l'antenne est tenue par le studio « {studio} » : sa playlist d'antenne est sur son poste, le serveur ne peut pas la recharger. Rendez l'antenne au serveur, puis rechargez."
            )));
        }

        // Le log relu juste avant la playlist : une edition arrivee depuis la lecture (les routes du log ne prennent pas cette porte) arrete tout.
        if version_of(db, row.id).await? != Some(row.version) {
            return Ok(work.refusal("le LOG de l'heure a changé pendant le rechargement : rien n'a été rechargé, relisez l'aperçu"));
        }

        // 1) La playlist, en une fois : lignes entrantes avec leur identifiant deja pris.
        let fresh: HashMap<i64, EntryRef> = plan
            .added
            .iter()
            .map(|r| (r.id, EntryRef::new(to_entry(r, hour, &codes, store.playlist().new_id()))))
            .collect();
        // Lien en attente, ecrit avant la playlist : chaque ligne qui entre porte deja l'identifiant de sa ligne de playlist (etat 0 garde). Une coupure ensuite ne
        // fait jamais de doublon (adoption par cet identifiant), et retirer cette ligne du log fait sortir celle-la seule. Base injoignable : rien.
        if !plan.added.is_empty() {
            if let Some(hook) = &self.before_links {
                hook().await;
            }
            match link_added(db, row, &fresh).await {
                Ok(()) => {}
                Err(CoreError::InvalidOperation(why)) => return Ok(work.refusal(why)),
                Err(_) => {
                    return Ok(
                        work.refusal("le LOG de l'heure n'a pas pu être préparé (base injoignable) : rien n'a été rechargé, réessayez")
                    );
                }
            }
        }
        if plan.changes_playlist() {
            if !store.playlist().with(|list| plan.apply(list, &fresh, utc_now())) {
                return Ok(work.refusal(
                    "l'antenne a avancé pendant le rechargement (une ligne est partie, a été préchargée, retouchée ou ajoutée) : rien n'a été rechargé, réessayez",
                ));
            }
            announce(store.playlist(), hour, "rechargée");
        }
        // Ce que le log a retire ne s'oublie qu'une fois la playlist ecrite en base : un redemarrage entre les deux la relirait d'avant le rechargement.
        let persisted = !plan.changes_playlist() || store.flush(self.persist_timeout).await;

        // 2) Le log, s'il n'a pas change depuis la lecture : version jouee, lignes entrees liees, lignes trop tardives notees, adoptions.
        let mut message = (!persisted).then(|| {
            "la playlist d'antenne est rechargée, mais pas encore écrite en base : l'heure reste « LOG modifié », rechargez de nouveau dans un instant"
                .to_owned()
        });
        let mut report = work.report();
        match write_log(db, &work, &report, &fresh, persisted, utc_now(), request).await {
            Ok(true) => {}
            Ok(false) => {
                message = Some("la playlist d'antenne est rechargée, mais le LOG de l'heure a changé pendant le rechargement : il n'a pas été mis à jour. Rechargez de nouveau pour le rattraper.".into());
            }
            Err(error) => {
                tracing::warn!("Heure {} UTC : rechargée dans la playlist, log non enregistré : {error}", hm(hour));
                message = Some(format!(
                    "la playlist d'antenne est rechargée, mais le LOG de l'heure n'a pas pu être enregistré : rechargez de nouveau pour le rattraper ({error})"
                ));
            }
        }
        let (added, removed, moved, late) = (report.added.len(), report.removed.len(), report.moved.len(), report.too_late.len());
        tracing::info!(
            "Heure {} UTC rechargée par {} : {added} entrée(s), {removed} sortie(s), {moved} déplacée(s), {} heure(s) changée(s), {late} trop tardive(s), {} figée(s)",
            hm(hour),
            request.requested_by.as_deref().unwrap_or("opérateur"),
            report.retimed.len(),
            plan.frozen
        );
        // Lignes entrees : leur identifiant de playlist.
        let entered = |r: &LogEntryRow| LoadedHourLineDto {
            playlist_entry_id: Some(fresh[&r.id].id()),
            ..work.row_line(r)
        };
        report.added = plan.added.iter().map(entered).collect();
        report.applied = true;
        report.message = Some(message.unwrap_or_else(|| {
            let h = hour.in_zone(tz).naive().format("%H");
            if plan.changes_playlist() {
                let late = if late == 0 {
                    String::new()
                } else {
                    format!(", {late} trop tardif(s)")
                };
                format!("heure {h}h rechargée : {added} entré(s), {removed} sorti(s), {moved} déplacé(s){late}")
            } else {
                let late = if late == 0 {
                    String::new()
                } else {
                    format!(" ; {late} ligne(s) trop tardive(s) notée(s)")
                };
                format!("heure {h}h : la playlist d'antenne suivait déjà le LOG{late}")
            }
        }));
        Ok(report)
    }
}

/// Lignes ajoutees au log dont l'element n'est plus jouable (supprime de la mediatheque, fichier manquant, hors diffusion) : elles n'entreront pas.
async fn unavailable_rows(db: &mut RadioDbContext, station_id: i32, rows: &[LogEntryRow]) -> Result<HashSet<i64>> {
    let wanted: HashMap<i64, i64> = rows
        .iter()
        .filter(|r| r.state == 0)
        .filter_map(|r| Some((r.id, r.media_item_id?)))
        .collect();
    if wanted.is_empty() {
        return Ok(HashSet::new());
    }
    let media: HashSet<i64> = wanted.values().copied().collect();
    let playable = "`StationId` = ? AND `Id` IN ? AND NOT `IsMissing` AND `IsEnabled`";
    let playable = db.query::<MediaItem>().filter(playable, params![station_id, list(media)]);
    let playable: HashSet<i64> = playable.columns::<i64>("`Id`").await?.into_iter().collect();
    Ok(wanted
        .into_iter()
        .filter(|(_, media)| !playable.contains(media))
        .map(|(row, _)| row)
        .collect())
}

async fn version_of(db: &mut RadioDbContext, hour_id: i64) -> Result<Option<i32>> {
    Ok(db
        .query::<LogHourRow>()
        .filter("`Id` = ?", params![hour_id])
        .column::<i32>("`Version`")
        .await?)
}

/// Ecrit les liens en attente, d'un seul tenant, et seulement si le log est encore celui de l'apercu : chaque ligne qui entre doit etre encore la, non chargee, et la
/// version inchangee. Sinon (edition passee entre la relecture et ici : ligne retiree, deplacee…), rien n'est lie ([`CoreError::InvalidOperation`]), la playlist ne
/// bouge pas.
async fn link_added(db: &mut RadioDbContext, row: &LogHourRow, fresh: &HashMap<i64, EntryRef>) -> Result<()> {
    transaction!(db, {
        for (id, entry) in fresh {
            let line = db.query::<LogEntryRow>().filter("`Id` = ? AND `State` = 0", params![*id]);
            if line.update("`PlaylistEntryId` = ?", params![entry.id()]).await? != 1 {
                return Err(CoreError::invalid(RELOAD_LOG_CHANGED));
            }
        }
        if version_of(db, row.id).await? != Some(row.version) {
            return Err(CoreError::invalid(RELOAD_LOG_CHANGED));
        }
        Ok::<_, CoreError>(())
    })
}

/// Le log suit la playlist rapprochee, d'un seul tenant ; faux s'il a change depuis la lecture (rien n'est ecrit).
async fn write_log(
    db: &mut RadioDbContext,
    work: &Reload,
    report: &LoadedHourReloadDto,
    fresh: &HashMap<i64, EntryRef>,
    persisted: bool,
    at: DateTime,
    request: &ReloadRequest,
) -> Result<bool> {
    let (row, plan) = (&work.row, &work.plan);
    transaction!(db, {
        let as_read = db
            .query::<LogHourRow>()
            .filter("`Id` = ? AND `Version` = ? AND `State` = 1", params![row.id, row.version]);
        let (loaded, dropped) = if persisted {
            (Some(row.version), None)
        } else {
            (row.loaded_version, row.dropped_entry_ids.clone())
        };
        let claimed = as_read
            .update("`LoadedVersion` = ?, `DroppedEntryIds` = ?", params![loaded, dropped])
            .await?;
        if claimed == 0 {
            return Ok(false);
        }
        let Some(mut stored) = StoredHour::first(db.query::<LogHourRow>().filter("`Id` = ?", params![row.id])).await? else {
            return Ok(false);
        };
        let mut entry_of: HashMap<i64, i64> = plan.adopted.iter().map(|(r, entry)| (r.id, *entry)).collect();
        // Lignes entrees liees seulement une fois la playlist ecrite en base ; sinon leur lien reste en attente (etat 0) : apres un redemarrage qui relirait la
        // playlist d'avant, elles entreraient de nouveau ; sans redemarrage, le rechargement suivant les adopte.
        if persisted {
            entry_of.extend(fresh.iter().map(|(row, entry)| (*row, entry.id())));
        }
        let notes = plan.too_late.iter().map(|r| (r.id, loaded_hour_reload::TOO_LATE_NOTE));
        let notes: HashMap<i64, &str> = notes
            .chain(plan.missing.iter().map(|r| (r.id, loaded_hour_reload::MISSING_NOTE)))
            .collect();
        for line in &mut stored.lines {
            if let Some(entry) = entry_of.get(&line.id) {
                line.state = 1;
                line.playlist_entry_id = Some(*entry);
            }
            if let Some(note) = notes.get(&line.id) {
                line.state = 3;
                line.note = Some(with_note(note, line.note.as_deref()));
            }
        }
        let mut conflicts = mapping::conflicts_from_json(&stored.hour.conflicts_json);
        conflicts.retain(|c| !(c.kind == ScheduleConflictKind::ManualEdit && c.message == loaded_hour_reload::EDITED_WHILE_LOADED));
        let by = request.requested_by.as_deref().unwrap_or("opérateur");
        let from = |open: &str, close: &str| {
            request
                .requested_from
                .as_ref()
                .map(|f| format!("{open}{f}{close}"))
                .unwrap_or_default()
        };
        let (local, version) = (at.in_zone(work.tz), row.version);
        conflicts.push(info_note(
            work.hour,
            format!(
                "Heure rechargée dans la playlist d'antenne le {} à {} par {by}{} · v{version} : {} entré(s), {} sorti(s), {} déplacé(s), {} trop tardif(s)",
                dm(local),
                hm(local),
                from(" (", ")"),
                report.added.len(),
                report.removed.len(),
                report.moved.len(),
                report.too_late.len()
            ),
            format!(
                "v{version} · {by}{} · {} heure(s) imposée(s) changée(s), {} gardé(s), {} figé(s)",
                from(" @ ", ""),
                report.retimed.len(),
                report.kept.len(),
                plan.frozen
            ),
        ));
        stored.hour.conflicts_json = mapping::conflicts_to_json(&conflicts);
        let mut save = db.save();
        stored.stage(&mut save);
        save.commit().await?;
        Ok::<_, CoreError>(true)
    })
}

/// Note devant la note d'origine, gardee derriere.
pub(super) fn with_note(note: &str, own: Option<&str>) -> String {
    match own.filter(|n| !n.is_empty()) {
        Some(own) => text::truncate(&format!("{note} · {own}"), 256).to_owned(),
        None => text::truncate(note, 256).to_owned(),
    }
}
