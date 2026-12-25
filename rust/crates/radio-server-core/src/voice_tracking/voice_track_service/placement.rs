//! Voix posee avant, apres ou pendant une ligne d'une heure planifiee.

use radio_automation::{EntryTiming, air_time};
use radio_contracts::{CuePointsDto, LogHourDto, ScheduleConflictKind, VoiceDuckDto, VoiceOverlayDto, cue_rules, voice_overlay_rules};
use radio_server_data::{LogEntryRow, LogHourRow, RadioDbContext, RotationRules, VoiceOverlayColumns, params};

use super::{Editor, VoiceTrackService, rows_of};
use crate::error::{CoreError, Result};
use crate::scheduling::dotnet::{dm, hm, universal};
use crate::scheduling::log_generator::{HourTiming, PlannedEntry, row_cues};
use crate::scheduling::log_loader::time_zone;
use crate::scheduling::scheduling_mapping as mapping;
use crate::scheduling::scheduling_service::{StoredHour, manual_note, tolerance};

/// Ou se pose une voix.
#[derive(Debug, Clone, Copy)]
struct Placement<'a> {
    /// Ligne sur laquelle elle se cale.
    anchor: i64,
    /// Avant la ligne ; sinon apres elle.
    before: bool,
    voice_track: i64,
    previous_cues: Option<&'a CuePointsDto>,
    duck: Option<&'a VoiceDuckDto>,
}

/// Marqueurs d'une ligne dont une voix couvre la fin : segue avance a l'instant ou la voix commence, fondu de la session ; le reste inchange. La voix peut avoir
/// commence pendant l'intro du precedent (sweeper, jingle) : l'intro est ramenee au nouveau segue pour que les marqueurs restent coherents (fin d'intro <= segue), comme
/// le fait le planificateur.
pub(super) fn revised_cues(old: &CuePointsDto, session: &CuePointsDto, duration_ms: i32) -> Result<CuePointsDto> {
    let segue_ms = session.segue_ms.or(old.segue_ms);
    let revised = CuePointsDto {
        segue_ms,
        fade_out_ms: session.fade_out_ms.or(old.fade_out_ms),
        intro_end_ms: old.intro_end_ms.map(|intro| segue_ms.map_or(intro, |segue| intro.min(segue))),
        ..old.clone()
    };
    let errors = cue_rules::validate(&revised, duration_ms);
    if !errors.is_empty() {
        return Err(CoreError::argument(format!(
            "Marqueurs révisés du précédent incohérents : {}",
            errors.join(" ")
        )));
    }
    Ok(revised)
}

/// « 1:30 », « 12:05 » : position dans l'element, lisible par l'operateur.
fn clock(ms: i32) -> String {
    format!("{}:{:02}", ms / 60_000, ms / 1000 % 60)
}

impl VoiceTrackService {
    /// Insere le VT juste apres la ligne donnee, dans son heure de log (planifiee seulement : une heure deja chargee dans la playlist est refusee, elle se modifie dans la
    /// playlist). La ligne precedente recoit le segue et le fondu de `previous_cues` (les autres marqueurs sont conserves), puis l'heure est recalculee : positions, heures
    /// projetees, conflits de duree, note « voice track inséré à la main ». `None` : ligne inconnue.
    #[allow(clippy::too_many_arguments)]
    pub async fn insert_into_log(
        &self,
        station_id: i32,
        log_entry_id_before: i64,
        voice_track: i64,
        previous_cues: Option<&CuePointsDto>,
        duck: Option<&VoiceDuckDto>,
        by: Option<&str>,
        from: Option<&str>,
    ) -> Result<Option<LogHourDto>> {
        let placement = Placement {
            anchor: log_entry_id_before,
            before: false,
            voice_track,
            previous_cues,
            duck,
        };
        self.place_in_log(station_id, placement, Editor { by, from }).await
    }

    /// Voix « avant B » dans une heure planifiee (complement ADR-0014 du 2026-10-01) : le VT est insere juste avant la ligne donnee, qui part sous la voix a son segue ;
    /// rien n'est retouche sur B. Si B portait une heure (fixe ou souple, le top de l'heure par exemple), le VT la reprend et B devient enchaine : la voix part a l'heure,
    /// B sous elle. Memes refus et meme recalcul que l'insertion apres une ligne.
    pub async fn insert_before_in_log(
        &self,
        station_id: i32,
        log_entry_id_after: i64,
        voice_track: i64,
        duck: Option<&VoiceDuckDto>,
        by: Option<&str>,
        from: Option<&str>,
    ) -> Result<Option<LogHourDto>> {
        let placement = Placement {
            anchor: log_entry_id_after,
            before: true,
            voice_track,
            previous_cues: None,
            duck,
        };
        self.place_in_log(station_id, placement, Editor { by, from }).await
    }

    async fn place_in_log(&self, station_id: i32, placement: Placement<'_>, editor: Editor<'_>) -> Result<Option<LogHourDto>> {
        let Placement {
            anchor,
            before,
            voice_track,
            previous_cues,
            duck,
        } = placement;
        let mut db = self.db.context();
        let db = &mut db;
        let Some(mut stored) = hour_of_line(db, station_id, anchor).await? else {
            return Ok(None);
        };
        let start = stored.hour.hour_start_utc;
        if stored.hour.state != 0 {
            return Err(CoreError::invalid(format!(
                "L'heure {} est déjà chargée dans la playlist : insérez le voice track dans la playlist.",
                universal(start)
            )));
        }
        let vt = self.voice_track(db, station_id, voice_track).await?;
        let mut list = stored.planned(None);
        let Some(index) = list.iter().position(|e| e.row_id == Some(anchor)) else {
            return Ok(None);
        };
        // Un emplacement vide ne s'entend pas : une voix ne se cale pas sur lui (contrat 1.13).
        if stored.lines[index].is_empty_voice_slot() {
            return Err(CoreError::argument(
                "Cette ligne est un emplacement voice track encore vide : remplissez-le, ou posez la voix par rapport à une ligne qui s'entend.",
            ));
        }
        let insert_at = if before { index } else { index + 1 };
        // Un ecran integre reste d'un seul tenant : une voix se pose avant son premier spot ou apres son dernier, jamais au milieu.
        if let (Some(previous), Some(next)) = (insert_at.checked_sub(1).and_then(|i| list.get(i)), list.get(insert_at))
            && previous.screen_list_id.is_some()
            && previous.screen_list_id == next.screen_list_id
        {
            return Err(CoreError::invalid(format!(
                "Cette ligne fait partie de l'écran « {} » intégré à l'heure : posez la voix avant son premier spot ou après son dernier.",
                next.screen_name.as_deref().unwrap_or("écran")
            )));
        }
        if let Some(session) = previous_cues.filter(|_| !before) {
            let revised = revised_cues(&list[index].cues, session, list[index].duration_ms)?;
            list[index].set_cues(revised);
        }

        // Ligne VT : copie figee de l'element, timing normal, etiquette « VT ».
        let cues = vt.effective_cues();
        let mut entry = PlannedEntry {
            media_item_id: Some(vt.id),
            kind: vt.kind,
            title: vt.title.clone(),
            artist: vt.artist.clone(),
            file_path: vt.file_path.clone(),
            duration_ms: vt.duration_ms,
            fade_out_ms: cues.fade_out_ms.unwrap_or(3000),
            air_length_ms: air_time::line_ms(vt.kind, None, &cues, vt.duration_ms),
            cues,
            category_id: vt.category_id,
            source_label: Some("VT".to_owned()),
            note: Some("voice track inséré à la main".to_owned()),
            duck: duck.map(voice_overlay_rules::normalize_duck),
            ..PlannedEntry::default()
        };
        if before && list[index].timing != EntryTiming::Normal {
            // Voix avant une ligne a heure imposee : la voix part a l'heure, la ligne enchaine sous elle.
            entry.timing = std::mem::replace(&mut list[index].timing, EntryTiming::Normal);
            entry.fixed_time_utc = list[index].fixed_time_utc.take();
        }
        list.insert(insert_at, entry);

        // Recalcul de l'heure : memes conflits conserves que l'editeur (on jette ceux de duree, recalcules), tolerance des regles de la station.
        let now = (self.now)();
        let rules = db
            .query::<RotationRules>()
            .filter("`StationId` = ?", params![station_id])
            .column::<i32>("`HourToleranceSec`")
            .await?;
        let rules = rules.unwrap_or(RotationRules::default().hour_tolerance_sec);
        let tz = time_zone(db, station_id).await?;
        let mut conflicts = mapping::conflicts_from_json(&stored.hour.conflicts_json);
        conflicts.retain(|c| {
            !matches!(
                c.kind,
                ScheduleConflictKind::HourOverrun
                    | ScheduleConflictKind::HourUnderrun
                    | ScheduleConflictKind::MarkerGap
                    | ScheduleConflictKind::MarkerOverrun
                    | ScheduleConflictKind::ManualEdit
            )
        });
        conflicts.iter_mut().for_each(|c| c.position = None);
        let (planned_ms, delta_ms) = HourTiming::new(start, tolerance(rules)).tz(tz).apply(&mut list, &mut conflicts);
        let local = now.in_zone(tz);
        let mut note = manual_note(
            start,
            format!("Voice track inséré à la main le {} à {} ({}).", dm(local), hm(local), vt.title),
            format!("voice track n° {} · position {} · {}", vt.id, insert_at + 1, universal(now)),
        );
        note.position = Some(insert_at as i32);
        conflicts.push(note);

        let hour = &mut stored.hour;
        hour.is_manually_edited = true; // le generateur ne l'ecrase plus sans confirmation (option « conserver les heures modifiees »)
        editor.touch(hour, now);
        (hour.planned_ms, hour.delta_ms) = (planned_ms, delta_ms);
        hour.conflicts_json = mapping::conflicts_to_json(&conflicts);
        stored.rewrite(&list, station_id);
        let saved = self.save_hour(db, stored, false).await?;
        tracing::info!(
            "Voice track #{} inséré dans l'heure {} de la station {station_id} en position {insert_at}",
            vt.id,
            universal(start)
        );
        Ok(Some(mapping::log_hour_dto(&saved.into_row())))
    }

    /// Voix posee prete a jouer sur ce serveur : le voice track de la station fait foi (chemin, titre, duree copies de la mediatheque : le chemin envoye par un poste n'est
    /// jamais cru), cue-in / cue-out bornes au fichier, reglages bornes. [`CoreError::Argument`] : voix absente, pas un voice track, incoherente.
    pub async fn resolve_overlay(&self, station_id: i32, overlay: &VoiceOverlayDto) -> Result<VoiceOverlayDto> {
        let id = overlay.media_item_id;
        let id = id.ok_or_else(|| CoreError::argument("La voix doit être un voice track enregistré (mediaItemId manquant)."))?;
        let vt = self.voice_track(&mut self.db.context(), station_id, id).await?;
        let whole = overlay.cue_out_ms <= 0 || overlay.cue_out_ms > vt.duration_ms;
        Ok(voice_overlay_rules::normalize(&VoiceOverlayDto {
            file_path: vt.file_path,
            title: vt.title,
            duration_ms: vt.duration_ms,
            cue_out_ms: if whole { vt.duration_ms } else { overlay.cue_out_ms },
            ..overlay.clone()
        }))
    }

    /// Pose, deplace ou retire (`None`) la voix posee pendant une ligne d'une heure planifiee. Heure chargee dans la playlist : refusee (la voix se pose alors dans la
    /// playlist) ; ligne d'un ecran integre, commande ou voice track : refusee. Aucun recalcul de l'heure : une voix posee n'ajoute aucun temps d'antenne ; l'heure passe
    /// « modifiée à la main » (audit ADR-0031) avec une note qui dit ce qui a change.
    pub async fn set_overlay(
        &self,
        station_id: i32,
        log_entry_id: i64,
        overlay: Option<&VoiceOverlayDto>,
        by: Option<&str>,
        from: Option<&str>,
    ) -> Result<LogHourDto> {
        let resolved = match overlay {
            Some(overlay) => Some(self.resolve_overlay(station_id, overlay).await?),
            None => None,
        };
        let unknown = || CoreError::argument(format!("Ligne de log #{log_entry_id} inconnue"));
        let mut db = self.db.context();
        let db = &mut db;
        let mut stored = hour_of_line(db, station_id, log_entry_id).await?.ok_or_else(unknown)?;
        let start = stored.hour.hour_start_utc;
        if stored.hour.state != 0 {
            return Err(CoreError::invalid(format!(
                "L'heure {} est déjà chargée dans la playlist : posez la voix dans la playlist.",
                universal(start)
            )));
        }
        let index = rows_of(&stored).position(|r| r.id == log_entry_id).ok_or_else(unknown)?;
        let target = &mut stored.lines[index];
        if target.screen_list_id.is_some() {
            return Err(CoreError::invalid(format!(
                "Cette ligne fait partie de l'écran « {} » intégré à l'heure : une voix ne se pose pas sur un spot.",
                target.screen_name.as_deref().unwrap_or("écran")
            )));
        }
        if let Some(voice) = &resolved {
            if !voice_overlay_rules::can_host(target.kind, Some(&target.file_path)) {
                return Err(CoreError::argument(
                    "Cette ligne ne peut pas porter de voix (commande ou voice track).",
                ));
            }
            let air_ms = air_time::line_ms(target.kind, Some(&target.file_path), &row_cues(target), target.duration_ms);
            let errors = voice_overlay_rules::validate(Some(voice), air_ms);
            if !errors.is_empty() {
                return Err(CoreError::argument(errors.join(" ")));
            }
        }
        let before = target.read_overlay();
        if before.is_none() && resolved.is_none() {
            return Ok(mapping::log_hour_dto(&stored.into_row())); // rien a retirer
        }
        target.write_overlay(resolved.as_ref());

        let what = match &resolved {
            None => format!("Voix posée retirée de « {} »", target.title),
            Some(voice) => {
                let done = if before.is_none() { "à" } else { "réglée à" };
                format!("Voix posée pendant « {} » {done} {}", target.title, clock(voice.offset_ms))
            }
        };
        let voice = match &resolved {
            None => "retirée".to_owned(),
            Some(voice) => format!(
                "voice track n° {}, {} dB",
                voice.media_item_id.map(|id| id.to_string()).unwrap_or_default(),
                crate::scheduling::dotnet::whole(voice.duck_db)
            ),
        };
        let (position, now) = (target.position, (self.now)());
        let hour = &mut stored.hour;
        hour.is_manually_edited = true;
        Editor { by, from }.touch(hour, now);
        let tz = time_zone(db, station_id).await?;
        let local = now.in_zone(tz);
        let mut conflicts = mapping::conflicts_from_json(&hour.conflicts_json);
        conflicts.retain(|c| c.kind != ScheduleConflictKind::ManualEdit);
        let mut note = manual_note(
            start,
            format!(
                "{what} le {} à {} par {}{} · v{}.",
                dm(local),
                hm(local),
                by.unwrap_or("opérateur"),
                from.map(|f| format!(" ({f})")).unwrap_or_default(),
                hour.version
            ),
            format!(
                "voix posée · ligne n° {log_entry_id} · position {} · {voice} · {}",
                position + 1,
                universal(now)
            ),
        );
        note.position = Some(position);
        conflicts.push(note);
        hour.conflicts_json = mapping::conflicts_to_json(&conflicts);
        let saved = self.save_hour(db, stored, false).await?;
        tracing::info!(
            "{what} (heure {}, station {station_id}, par {})",
            universal(start),
            by.unwrap_or("opérateur")
        );
        Ok(mapping::log_hour_dto(&saved.into_row()))
    }
}

/// L'heure de la ligne `id` de la station, avec ses lignes.
pub(super) async fn hour_of_line(db: &mut RadioDbContext, station_id: i32, id: i64) -> Result<Option<StoredHour>> {
    let hour = db
        .query::<LogEntryRow>()
        .filter("`Id` = ? AND `StationId` = ?", params![id, station_id])
        .column::<i64>("`LogHourId`")
        .await?;
    let Some(hour) = hour else { return Ok(None) };
    let one = db
        .query::<LogHourRow>()
        .filter("`Id` = ? AND `StationId` = ?", params![hour, station_id]);
    Ok(StoredHour::first(one).await?)
}
