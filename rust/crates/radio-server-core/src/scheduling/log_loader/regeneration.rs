//! « Régénérer la suite » d'une heure principale chargee dans la playlist d'antenne (contrat 1.26, complement ADR-0011 du 2026-11-08).

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use chrono::TimeDelta;
use radio_audio::TimeSpan;
use radio_automation::{DateTimeSpans, EntryRef, EntryTiming, PlaylistEntry};
use radio_contracts::{
    ConflictSeverity, DateTime, IncidentDto, LoadedHourLineDto, LoadedHourRegenerationDto, ScheduleConflictDto, ScheduleConflictKind,
    TimeZone, loaded_hour_regeneration, loaded_hour_reload, media_delete_rules, schedule_conflict_text,
};
use radio_server_data::{LogEntryRow, LogHourRow, RadioDbContext, params};
use radio_server_encoders::UtcNow;

use super::{
    AirHeldBy, LoadedLine, LoaderPlaylist, LogLoader, air_ms, announce, clear_time, drop_empty_voice_slots, free_hour_still_on_air,
    hour_text, is_soft_or_hard, loaded_screens, main_hour, plain_rows, playlist_line, programming_incident, save_hours, screen_codes,
    screen_ids, time_zone, to_entry, to_the_end,
};
use crate::error::CoreError;
use crate::grid_time::floor_hour;
use crate::scheduling::dotnet::{dm, fmt_ms, hm, hms, whole};
use crate::scheduling::error::{Result, SchedulingError};
use crate::scheduling::generation_lock;
use crate::scheduling::loaded_hour_tail::{LoadedHourTail, Occurrence, STOP_EARLY, STOP_LATE, handover_utc, start_at};
use crate::scheduling::log_generator::HOUR_MS;
use crate::scheduling::scheduling_mapping as mapping;
use crate::scheduling::scheduling_service::{HourSources, SchedulingService, TailPlan, TailRequest};
use crate::scheduling::screen_reservation::ScreenBreak;

/// Demande de [`LogLoader::regenerate_loaded_hour`].
#[derive(Clone, Default)]
pub struct RegenerateRequest {
    /// Faux : apercu, rien n'est ecrit ni retire.
    pub confirmed: bool,
    /// Jeton de l'apercu confirme.
    pub preview_token: Option<String>,
    pub requested_by: Option<String>,
    pub requested_from: Option<String>,
    pub seed: Option<i32>,
    /// Studio local qui tient l'antenne (relu au remplacement).
    pub air_held_by: Option<AirHeldBy>,
}

/// Refus quand un studio local tient l'antenne : sa playlist est sur son poste (copie prise a la prise d'antenne), le serveur n'y touche pas.
pub fn studio_holds_the_air(studio: &str) -> String {
    format!(
        "l'antenne est tenue par le studio « {studio} » : sa playlist d'antenne est sur son poste, le serveur ne peut pas la régénérer. Rendez l'antenne au serveur, puis régénérez."
    )
}

/// Ce que lit « Régénérer la suite » sous la porte du chargeur : l'heure, son fuseau, ses lignes de log, une copie de la playlist, l'instant.
struct Reading {
    row: LogHourRow,
    tz: TimeZone,
    rows: Vec<LogEntryRow>,
    playlist: Vec<PlaylistEntry>,
    now_utc: DateTime,
}

/// Une regeneration en cours : ce qui a ete lu, la suite, la grille.
struct Regeneration {
    station_id: i32,
    hour: DateTime,
    read: Reading,
    tail: LoadedHourTail,
    kept: Vec<LoadedHourLineDto>,
    grid: HourSources,
    /// Depart et arret de la suite, en heure locale.
    from: String,
    until: Option<String>,
}

/// La suite tiree, prete a entrer dans la playlist.
struct Fresh {
    planned: TailPlan,
    /// Lignes de log, pas encore en base (etat et identifiant de playlist poses).
    rows: Vec<LogEntryRow>,
    entries: Vec<PlaylistEntry>,
    incidents: Vec<IncidentDto>,
    /// Depart de la suite depuis le debut de l'heure.
    at_ms: i32,
}

fn label(e: &PlaylistEntry) -> String {
    media_delete_rules::label(Some(&e.artist), Some(&e.title))
}

fn is_length(kind: ScheduleConflictKind) -> bool {
    matches!(kind, ScheduleConflictKind::HourOverrun | ScheduleConflictKind::HourUnderrun)
}

impl Regeneration {
    fn local(&self, t: DateTime) -> DateTime {
        t.in_zone(self.read.tz)
    }

    fn line(&self, e: &PlaylistEntry, reason: Option<&str>) -> LoadedHourLineDto {
        playlist_line(e, &self.tail.starts, reason)
    }

    fn refusal(&self, why: impl Into<String>) -> LoadedHourRegenerationDto {
        LoadedHourRegenerationDto {
            hour_start_utc: self.hour,
            refusal: Some(why.into()),
            clock_name: self.grid.clock.clone(),
            sequence_name: self.grid.sequence.clone(),
            done: self.tail.done as i32,
            kept: self.kept.clone(),
            ..Default::default()
        }
    }

    fn refusal_with(&self, why: String, conflicts: Vec<ScheduleConflictDto>) -> LoadedHourRegenerationDto {
        LoadedHourRegenerationDto {
            conflicts,
            ..self.refusal(why)
        }
    }

    fn replaced(&self) -> Vec<LoadedHourLineDto> {
        self.tail.replaceable.iter().map(|e| self.line(e, None)).collect()
    }

    /// « « Artiste - Titre » (14:32:10) », ou la fin de l'heure.
    fn stop_text(&self) -> String {
        match &self.tail.stop_entry {
            Some(e) => format!("« {} » ({})", label(e), self.until.as_deref().unwrap_or_default()),
            None => "la fin de l'heure".to_owned(),
        }
    }

    /// Pourquoi la suite ne peut pas etre tiree a nouveau, avant tout apercu.
    fn nothing_to_draw(&self) -> Option<String> {
        let (tail, hour) = (&self.tail, self.hour);
        if !tail.has_replaceable() {
            let to_come = self.read.playlist.iter().any(|e| e.is_pending() && e.log_hour_utc == Some(hour));
            return Some(if to_come {
                "rien à régénérer : ce qui reste à venir de cette heure est gardé tel quel (déjà préchargé, ajouté, déplacé ou retouché à la main, voix enregistrée, écran pub commencé, ou départ dans quelques secondes)".into()
            } else {
                "rien à régénérer : plus aucune ligne de cette heure n'est à venir dans la playlist (« Charger une heure » la remet)".into()
            });
        }
        if self.grid.clock.is_none() {
            return Some("la grille n'a pas d'horloge pour cette heure : rien à tirer (affectez une horloge dans l'onglet GRILLE)".into());
        }
        // Heure qui joue (ou jouera) avant son heure : chargee « en suivant », sans ses heures fixes. La regenerer la ramenerait a son top et a ses reperes :
        // l'antenne attendrait l'heure prevue. Jamais.
        if tail.resume_utc < hour {
            let top = hm(self.local(hour));
            return Some(format!(
                "l'heure de {top} passe avant son heure (chargée « en suivant », sans ses heures fixes) : la régénérer la ramènerait à ses heures fixes et l'antenne attendrait {top} : rien n'a été remplacé. Laissez-la jouer telle quelle, ou retirez ses lignes à venir et rechargez-la à son heure (« Charger une heure »)"
            ));
        }
        if tail.hour_started && tail.resume_utc >= hour + TimeDelta::hours(1) {
            return Some(format!(
                "la suite de cette heure ne partirait qu'à {}, après la fin de l'heure : plus rien à régénérer",
                self.from
            ));
        }
        let short = tail.until_utc.is_some_and(|stop| stop - tail.resume_utc < TimeDelta::seconds(1));
        short.then(|| format!("rien à régénérer : la ligne gardée qui suit part dès {}", self.from))
    }

    fn preview(&self) -> LoadedHourRegenerationDto {
        let tail = &self.tail;
        let stop = tail
            .stop_entry
            .as_ref()
            .and_then(|s| self.kept.iter().find(|k| k.playlist_entry_id == Some(s.id)));
        LoadedHourRegenerationDto {
            hour_start_utc: self.hour,
            from_utc: Some(tail.resume_utc),
            clock_name: self.grid.clock.clone(),
            sequence_name: self.grid.sequence.clone(),
            done: tail.done as i32,
            replaced: self.replaced(),
            kept: self.kept.clone(),
            confirm_question: Some(loaded_hour_regeneration::question(&hm(self.local(self.hour)))),
            confirm_detail: Some(loaded_hour_regeneration::detail(
                &self.from,
                tail.replaceable.len() as i32,
                self.grid.clock.as_deref(),
                tail.done as i32,
                &self.kept,
                self.until.as_deref(),
                stop,
                tail.untouched as i32,
            )),
            until_utc: tail.until_utc,
            untouched: tail.untouched as i32,
            preview_token: Some(tail.token.clone()),
            ..Default::default()
        }
    }

    /// La suite, tiree sans rien ecrire, hors de la porte du chargeur et sous le verrou de generation (jamais avec la generation de la nuit ou un autre poste). Un
    /// spot ou une info reserves de la suite que le premier tirage ne replace pas avant l'arret : second tirage qui leur garde leur temps. L'instant present y entre :
    /// les ecrans que leur evenement inserera encore (meme pendant les lignes gardees devant la suite) gardent leur temps.
    async fn draw(&self, scheduling: &SchedulingService, request: &RegenerateRequest, at_ms: i32) -> Result<TailPlan, SchedulingError> {
        let (tail, hour) = (&self.tail, self.hour);
        let until_ms = tail
            .until_utc
            .map(|stop| (stop - hour).num_milliseconds().clamp(0, HOUR_MS.into()) as i32);
        let now_ms = (self.read.now_utc - hour)
            .num_milliseconds()
            .clamp(-24 * i64::from(HOUR_MS), HOUR_MS.into()) as i32;
        let mut wanted = TailRequest {
            at_ms,
            until_ms,
            aired: tail.aired.clone(),
            replaced_playlist_ids: tail.region_ids(),
            previous_media_id: tail.previous_media_id,
            previous_music_media_id: tail.previous_music_media_id,
            integrable_screens: tail.integrable_screens.clone(),
            obligations: tail.obligations.keys().copied().collect(),
            elsewhere: tail.elsewhere.clone(),
            stop_reserve_ms: 0,
            seed: request.seed,
            now_ms: Some(now_ms),
        };
        let by = request.requested_by.as_ref().map(|by| format!(" ({by})")).unwrap_or_default();
        let holder = format!("régénération de la suite de l'heure{by}");
        let lease = generation_lock::acquire(scheduling.db(), self.station_id, &holder, Duration::from_secs(5)).await?;
        let planned = async {
            let planned = scheduling.plan_loaded_tail(self.station_id, hour, &wanted).await?;
            if planned.missing_obligations.is_empty() || until_ms.is_none() {
                return Ok(planned);
            }
            wanted.stop_reserve_ms = planned.missing_obligations.iter().map(|o| air_ms(&tail.obligations[o])).sum();
            scheduling.plan_loaded_tail(self.station_id, hour, &wanted).await
        }
        .await;
        lease.release().await;
        Ok(planned?)
    }

    /// Spot, info ou ecran pub de la suite que le nouveau tirage ne replace pas : jamais retires sans le dire. Le conseil depend de la cause : la nouvelle horloge ne
    /// les prevoit plus (ou ne recopie plus l'ecran), ou ils ne trouvent pas leur place avant la ligne gardee qui arrete la suite.
    fn incomplete(&self, planned: &TailPlan) -> Option<String> {
        let tail = &self.tail;
        let spot = |o: &Occurrence| format!("« {} »", label(&tail.obligations[o]));
        let screen = |id: &i32| {
            let name = self
                .read
                .rows
                .iter()
                .find(|r| r.screen_list_id == Some(*id))
                .and_then(|r| r.screen_name.clone());
            format!("l'écran « {} »", name.unwrap_or_else(|| format!("liste {id}")))
        };
        let names = |obligations: &[Occurrence], screens: &[i32]| -> (Vec<String>, Vec<String>) {
            (obligations.iter().map(spot).collect(), screens.iter().map(screen).collect())
        };
        let (mut gone, mut gone_screens) = names(&planned.dropped_obligations, &planned.dropped_screens);
        let (mut late, late_screens) = names(&planned.missing_obligations, &planned.missing_screens);
        let first = |names: &[String]| names.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
        let Some(stop) = &tail.stop_entry else {
            gone.extend(late);
            gone_screens.extend(late_screens);
            gone.extend(gone_screens);
            return no_room(&gone, &first(&gone));
        };
        gone.extend(gone_screens);
        late.extend(late_screens);
        no_room(&gone, &first(&gone)).or_else(|| {
            let nt = if late.len() > 1 { "nt" } else { "" };
            let until = self.until.as_deref().unwrap_or_default();
            (!late.is_empty()).then(|| {
                format!(
                    "{} de la suite ne retrouve{nt} pas sa place avant « {} » ({until}), la ligne gardée qui arrête la suite : rien n'a été remplacé. Retirez ou déplacez cette ligne gardée, ou régénérez une fois qu'elle sera passée",
                    first(&late),
                    label(stop)
                )
            })
        })
    }

    /// Lignes de log de la suite (pas encore en base), puis lignes de playlist avec leur identifiant. Seule une heure fixe deja passee quand la suite reprend (spot ou
    /// ecran qui la rouvre) perd son heure ; le top d'une heure a venir et une heure fixe a venir gardent la leur.
    async fn fresh(&self, db: &mut RadioDbContext, store: &dyn LoaderPlaylist, planned: TailPlan, at_ms: i32) -> Result<Fresh> {
        let (hour, read) = (self.hour, &self.read);
        let numbered = planned.plan.entries.iter().zip(read.rows.len() as i32..);
        let mut rows: Vec<LogEntryRow> = numbered.map(|(e, i)| mapping::to_row(e, self.station_id, read.row.id, i)).collect();
        let codes = screen_codes(db, self.station_id, &screen_ids(&rows)).await?;
        let line = |(row, r): (usize, &LogEntryRow)| LoadedLine {
            row,
            entry: to_entry(r, hour, &codes, store.playlist().new_id()),
        };
        let lines: Vec<LoadedLine> = rows.iter().enumerate().map(line).collect();
        let mut incidents = Vec::new();
        let mut lines = drop_empty_voice_slots(
            &mut rows.iter_mut().collect::<Vec<_>>(),
            lines,
            read.tz,
            read.now_utc,
            &mut incidents,
        );
        let resume = hour.add_ms(at_ms.into());
        if self.tail.hour_started {
            for LoadedLine { entry, .. } in &mut lines {
                if is_soft_or_hard(entry) && entry.fixed_time_utc.is_some_and(|f| f < resume) {
                    clear_time(entry);
                }
            }
        } else if let Some(LoadedLine { entry, .. }) = lines.first_mut().filter(|l| !is_soft_or_hard(&l.entry)) {
            // Heure pas encore commencee : sa premiere ligne part a son top, en heure fixe, comme au chargement (la regle « premiere ligne de l'heure » de
            // `to_hour_playlist_entry` ne la voit pas : les lignes tirees sont numerotees apres celles du log). Horloges sans repere a :00 (mAirList).
            entry.timing = EntryTiming::Hard;
            entry.fixed_time_utc = Some(hour);
        }
        for line in &lines {
            rows[line.row].state = 1;
            rows[line.row].playlist_entry_id = Some(line.entry.id);
        }
        Ok(Fresh {
            planned,
            rows,
            entries: lines.into_iter().map(|l| l.entry).collect(),
            incidents,
            at_ms,
        })
    }

    /// La suite tiree doit tomber juste avant la ligne gardee qui l'arrete : sinon elle la pousserait (ou la ferait partir en avance, ou couperait une heure fixe).
    /// Projection de la playlist une fois la suite en place, sur la copie lue.
    fn misses_the_stop(&self, entries: &[PlaylistEntry]) -> Option<String> {
        let shift = self.tail.stop_shift(&self.read.playlist, entries, self.read.now_utc)?;
        if (-STOP_EARLY..=STOP_LATE).contains(&shift) {
            return None;
        }
        let gap = fmt_ms(shift.num_milliseconds().abs());
        let how = if shift > TimeDelta::zero() {
            format!("la décalerait de +{gap}")
        } else {
            format!("finirait {gap} avant elle")
        };
        Some(format!(
            "la suite tirée ne tombe pas juste avant {} : elle {how} : rien n'a été remplacé. Retirez ou déplacez cette ligne gardée, ou régénérez une fois qu'elle sera passée",
            self.stop_text()
        ))
    }
}

fn no_room(gone: &[String], first: &str) -> Option<String> {
    let (ont, les) = if gone.len() > 1 { ("ont", "les") } else { ("a", "le") };
    (!gone.is_empty()).then(|| {
        format!(
            "{first} de la suite n'{ont} plus de place dans ce qui reste de l'heure (la nouvelle horloge ne {les} prévoit plus) : rien n'a été remplacé ; retirez de la playlist d'antenne ce qui ne doit plus passer, ou vérifiez l'horloge"
        )
    })
}

impl LogLoader {
    /// « Régénérer la suite » d'une heure principale chargee. Sans [`RegenerateRequest::confirmed`] : apercu, rien n'est ecrit ni retire (avec l'empreinte de la
    /// lecture, [`LoadedHourTail::token`]). Sinon la suite de l'heure ([`LoadedHourTail`] : les lignes a venir de l'heure, du log, non retouchees, jusqu'a la premiere
    /// ligne a venir qui les suit quand l'heure continue apres elles) est tiree a nouveau avec la grille, les horloges et les regles actuelles
    /// ([`SchedulingService::plan_loaded_tail`]), puis remplace en une seule modification ; le log de l'heure suit (lignes remplacees retirees, nouvelles lignes
    /// chargees, version, auteur, duree projetee de la playlist, conflits). L'antenne d'abord : des qu'un cas sort du chemin simple et sur, rien n'est remplace et le
    /// refus dit quoi faire.
    ///
    /// - refus : heure qui joue avant son heure (chargee « en suivant »), suite qui ne tombe pas juste avant la ligne gardee qui l'arrete, spot, info ou ecran de la
    ///   suite que le tirage ne replace pas, studio qui tient l'antenne (verifie avant le tirage et au remplacement) ;
    /// - lecture puis remplacement sous la porte du chargeur, l'horloge (`utc_now`) relue une fois la porte prise ; le tirage se fait hors d'elle (le chargement et la
    ///   securite d'antenne continuent), sous le verrou de generation (5 s d'attente, [`SchedulingError::GenerationBusy`]) ;
    /// - rien n'est retire si la playlist ou le log de l'heure ont bouge depuis la lecture ([`LoadedHourTail::splice`]), ni si l'apercu confirme ne correspond plus
    ///   (lignes, horloge, sequence) ;
    /// - une fois la playlist remplacee, plus d'annulation : le log s'ecrit quoi qu'il arrive ; un log qui ne peut pas etre ecrit est signale sans rien defaire a
    ///   l'antenne.
    pub async fn regenerate_loaded_hour(
        &self,
        station_id: i32,
        store: &Arc<dyn LoaderPlaylist>,
        hour_start_utc: DateTime,
        utc_now: &UtcNow,
        request: &RegenerateRequest,
    ) -> Result<LoadedHourRegenerationDto, SchedulingError> {
        let hour = floor_hour(hour_start_utc);
        let refused = |why: &str| Ok(LoadedHourRegenerationDto::refused(hour, why));
        let Some(scheduling) = &self.scheduling else {
            return refused("régénération indisponible sur ce serveur (chargeur sans programmation)");
        };
        let grid = scheduling.grid_for_hour(station_id, hour).await?;

        // 1) Lecture, sous la porte du chargeur : l'heure, son log, la playlist ; « maintenant » se lit une fois la porte prise.
        let mut db = self.db.context();
        let read = {
            let _gate = self.gate.lock().await;
            match read_hour(&mut db, station_id, &**store, hour, utc_now()).await? {
                Ok(read) => read,
                Err(why) => return refused(why),
            }
        };
        let tz = read.tz;
        // Heure libre : elle passe telle quelle, en entier, et l'heure qui la suit reprend a sa fin, calee sur l'heure. Regenerer l'une ou l'autre ramenerait des
        // heures fixes (le top de l'heure suivante) qui couperaient l'heure libre : jamais.
        if read.row.is_free {
            return refused(&format!(
                "l'heure de {} est une heure libre : elle passe en entier telle qu'elle est, « Régénérer la suite » ne s'y applique pas. Retouchez-la dans la playlist d'antenne si besoin.",
                hour_text(hour, tz)
            ));
        }
        if let Some(free) = free_hour_still_on_air(&mut db, station_id, &read.playlist, hour).await? {
            return refused(&format!(
                "l'heure libre de {} est encore à l'antenne : l'heure de {} reprendra à sa fin, sur ce qui est prévu à cet instant. La régénérer maintenant la ramènerait à son top, qui couperait l'heure libre : rien n'a été remplacé. Régénérez-la une fois l'heure libre terminée.",
                hour_text(free, tz),
                hour_text(hour, tz)
            ));
        }
        // LOG modifie depuis le chargement : la suite tiree ecraserait ces retouches (une ligne ajoutee revient en tete, une ligne retiree reste).
        if read.row.loaded_version.is_some_and(|played| read.row.version > played) {
            return refused(loaded_hour_reload::REGENERATE_AFTER_EDIT);
        }
        let guard = loaded_hour_regeneration::IMMINENT_GUARD;
        let tail = LoadedHourTail::classify(
            &read.playlist,
            hour,
            &read.rows,
            read.now_utc,
            guard,
            read.row.version,
            Some(&grid.stamp),
        );
        let mut work = Regeneration {
            station_id,
            hour,
            from: hms(tail.resume_utc.in_zone(tz)),
            until: tail.until_utc.map(|u| hms(u.in_zone(tz))),
            read,
            tail,
            kept: Vec::new(),
            grid,
        };
        work.kept = work.tail.kept.iter().map(|(e, why)| work.line(e, Some(why))).collect();
        if let Some(why) = work.nothing_to_draw() {
            return Ok(work.refusal(why));
        }
        if !request.confirmed {
            return Ok(work.preview());
        }
        if request
            .preview_token
            .as_ref()
            .is_some_and(|token| !work.tail.matches_preview(token, &work.read.playlist))
        {
            return Ok(work.refusal(loaded_hour_regeneration::PREVIEW_CHANGED));
        }
        if let Some(studio) = studio(request.air_held_by.as_ref()).await? {
            return Ok(work.refusal(studio_holds_the_air(&studio)));
        }

        // 2) Le tirage.
        let started = work.tail.hour_started;
        let at_ms = if started {
            (work.tail.resume_utc - hour).num_milliseconds().clamp(0, HOUR_MS.into()) as i32
        } else {
            0
        };
        let planned = work.draw(scheduling, request, at_ms).await?;
        if let Some(why) = work.incomplete(&planned) {
            return Ok(work.refusal_with(why, planned.plan.conflicts));
        }
        if planned.plan.entries.is_empty() {
            let from = &work.from;
            let why = match &work.until {
                None => {
                    format!("rien n'a été remplacé : la grille ne donne rien pour la suite de cette heure après {from} (voir les conflits)")
                }
                Some(until) => format!("rien n'a été remplacé : la grille ne donne rien entre {from} et {until} (voir les conflits)"),
            };
            return Ok(work.refusal_with(why, planned.plan.conflicts));
        }

        // 3) Ses lignes.
        let fresh = work.fresh(&mut db, &**store, planned, at_ms).await?;
        if let Some(why) = work.misses_the_stop(&fresh.entries) {
            return Ok(work.refusal(why));
        }
        drop(db);

        // 4) Le remplacement.
        let (loader, store, utc_now, request) = (self.clone(), Arc::clone(store), utc_now.clone(), request.clone());
        Ok(to_the_end(async move { loader.replace_tail(&work, &*store, fresh, &utc_now, &request).await }).await?)
    }

    /// Remplacement, sous la porte du chargeur, « maintenant » relu : rien ne bouge si le log de l'heure ou la playlist ont change depuis la lecture, ni si un studio a
    /// pris l'antenne pendant le tirage.
    async fn replace_tail(
        &self,
        work: &Regeneration,
        store: &dyn LoaderPlaylist,
        mut fresh: Fresh,
        utc_now: &UtcNow,
        request: &RegenerateRequest,
    ) -> Result<LoadedHourRegenerationDto> {
        let _gate = self.gate.lock().await;
        let (hour, tail, playlist) = (work.hour, &work.tail, store.playlist());
        let now = utc_now();
        let mut db = self.db.context();
        let unchanged = "`Id` = ? AND `State` = 1 AND `Version` = ?";
        if !db
            .query::<LogHourRow>()
            .filter(unchanged, params![work.read.row.id, work.read.row.version])
            .any()
            .await?
        {
            return Ok(work.refusal("le log de l'heure a changé pendant la régénération : rien n'a été remplacé, réessayez"));
        }
        if let Some(studio) = studio(request.air_held_by.as_ref()).await? {
            return Ok(work.refusal(studio_holds_the_air(&studio)));
        }
        let entries: Vec<EntryRef> = fresh.entries.iter().cloned().map(EntryRef::new).collect();
        if !playlist.with(|list| tail.splice(list, entries, now)) {
            return Ok(work.refusal(
                "l'antenne a avancé pendant la régénération (une ligne est partie, a été retouchée ou ajoutée) : rien n'a été remplacé, réessayez",
            ));
        }
        announce(playlist, hour, "suite régénérée");

        // 5) La playlist a change : plus d'annulation. Le log suit, quoi qu'il arrive au poste qui a demande.
        let mut incidents = std::mem::take(&mut fresh.incidents);
        let mut conflicts = fresh.planned.plan.conflicts.clone();
        conflicts.retain(|c| !is_length(c.kind));
        let until = work.until.as_deref().unwrap_or("la fin de l'heure");
        let (placed, replaced) = (fresh.entries.len(), tail.replaceable.len());
        let mut message = None;
        if let Err(error) = write_tail(&mut db, work, store, &fresh, &mut conflicts, now, request).await {
            tracing::warn!(
                "Heure {} UTC : suite régénérée dans la playlist, log non enregistré : {error}",
                hm(hour)
            );
            message = Some(format!(
                "la playlist d'antenne a sa nouvelle suite, mais le log de l'heure n'a pas pu être enregistré : {error}"
            ));
            // Les lignes tirees restent « inconnues du LOG de l'heure » : « Recharger l'heure » les garde ; l'exploitation doit le savoir.
            incidents.push(programming_incident(
                now,
                format!(
                    "Heure de {} : suite régénérée dans la playlist d'antenne, mais son LOG n'a pas pu être enregistré ({placed} ligne(s) inconnue(s) du LOG, gardée(s) au rechargement). Le LOG de l'heure ne dit plus ce qui passe : vérifiez la playlist d'antenne.",
                    hour_text(hour, work.read.tz)
                ),
            ));
        }
        self.raise_incidents(&mut incidents);
        let kept = work.kept.len();
        tracing::info!(
            "Heure {} UTC : suite régénérée de {} à {until} ({}) par {} : {placed} élément(s) tiré(s), {replaced} remplacé(s), {kept} gardé(s)",
            hm(hour),
            work.from,
            fresh.planned.clock_name.as_deref().unwrap_or_default(),
            request.requested_by.as_deref().unwrap_or("opérateur")
        );
        let added = |e: &PlaylistEntry| LoadedHourLineDto {
            start_utc: e.scheduled_at_utc,
            ..work.line(e, None)
        };
        let message = message.unwrap_or_else(|| {
            let kept = if kept == 0 { String::new() } else { format!(", {kept} gardé(s)") };
            format!(
                "suite de l'heure {}h régénérée de {} à {until} : {placed} élément(s) tiré(s), {replaced} remplacé(s){kept}",
                work.local(hour).naive().format("%H"),
                work.from
            )
        });
        Ok(LoadedHourRegenerationDto {
            hour_start_utc: hour,
            applied: true,
            from_utc: Some(tail.resume_utc),
            clock_name: fresh.planned.clock_name.clone(),
            sequence_name: fresh.planned.sequence_name.clone(),
            done: tail.done as i32,
            replaced: work.replaced(),
            kept: work.kept.clone(),
            added: fresh.entries.iter().map(added).collect(),
            conflicts,
            message: Some(message),
            until_utc: tail.until_utc,
            untouched: tail.untouched as i32,
            ..Default::default()
        })
    }
}

async fn studio(air_held_by: Option<&AirHeldBy>) -> Result<Option<String>> {
    match air_held_by {
        Some(held_by) => held_by().await,
        None => Ok(None),
    }
}

async fn read_hour(
    db: &mut RadioDbContext,
    station_id: i32,
    store: &dyn LoaderPlaylist,
    hour: DateTime,
    now_utc: DateTime,
) -> Result<std::result::Result<Reading, &'static str>> {
    let Some(stored) = main_hour(db, station_id, hour).await? else {
        return Ok(Err("heure pas encore générée : générez la programmation d'abord"));
    };
    if stored.hour.state != 1 {
        return Ok(Err(
            "heure pas chargée dans la playlist d'antenne : « Régénérer l'heure » la tire à nouveau en entier",
        ));
    }
    if hour + TimeDelta::hours(1) <= now_utc {
        return Ok(Err("heure passée : plus rien à venir"));
    }
    Ok(Ok(Reading {
        tz: time_zone(db, station_id).await?,
        rows: plain_rows(&stored.lines),
        row: stored.hour.into_inner(),
        playlist: store.playlist().snapshot(),
        now_utc,
    }))
}

/// Ecrit la suite dans le log : lignes, ordre, audit, duree, conflits (ceux de cette regeneration dans `conflicts`, completes ici), ecrans recopies.
async fn write_tail(
    db: &mut RadioDbContext,
    work: &Regeneration,
    store: &dyn LoaderPlaylist,
    fresh: &Fresh,
    conflicts: &mut Vec<ScheduleConflictDto>,
    now: DateTime,
    request: &RegenerateRequest,
) -> Result<()> {
    let (hour, tail, planned, tz) = (work.hour, &work.tail, &fresh.planned, work.read.tz);
    // Ecrans encore a venir a l'instant du remplacement : un ecran tire depuis la lecture est deja dans la playlist, il ne compte pas deux fois.
    let to_come: Vec<ScreenBreak> = planned
        .screens_to_come
        .iter()
        .filter(|s| hour.add_ms(s.offset_ms.into()) >= now)
        .cloned()
        .collect();
    let playlist = store.playlist().snapshot();
    let (planned_ms, delta_ms, end_utc) = project_hour(&playlist, hour, now, &to_come);
    let mut stored = main_hour(db, work.station_id, hour)
        .await?
        .filter(|h| h.hour.id == work.read.row.id);
    let stored = stored
        .as_mut()
        .ok_or_else(|| CoreError::invalid("Sequence contains no elements."))?;
    // Conflits deja ecrits (notes des regenerations precedentes, regles assouplies de la partie jouee ou gardee) : gardes, sauf la duree de l'heure (recalculee) et
    // ceux des lignes remplacees ; leur ligne garde sa reference apres la nouvelle numerotation.
    let replaced: HashSet<i64> = tail.region_ids().into_iter().collect();
    let is_replaced = |r: &LogEntryRow| r.playlist_entry_id.is_some_and(|id| replaced.contains(&id));
    let mut old_lines: HashMap<i32, i64> = HashMap::new();
    for r in stored.lines.iter().filter(|r| !is_replaced(r)) {
        old_lines.entry(r.position).or_insert(r.id);
    }
    let previous = mapping::conflicts_from_json(&stored.hour.conflicts_json);
    stored.remove_where(is_replaced);
    let mut new_rows = fresh.rows.clone();
    number(
        &playlist,
        &mut stored.lines.iter_mut().map(|r| &mut **r).chain(&mut new_rows).collect::<Vec<_>>(),
        fresh.rows.len(),
    );
    for c in conflicts.iter_mut() {
        c.position = c.position.and_then(|p| new_rows.get(usize::try_from(p).ok()?)).map(|r| r.position);
    }
    let position_of: HashMap<i64, i32> = stored.lines.iter().map(|r| (r.id, r.position)).collect();
    // Sans ligne : seules les notes (geste a la main, regenerations precedentes) restent ; un diagnostic d'heure (campagne non placee, ecran non insere, source
    // vide…) peut porter sur la suite remplacee : le nouveau tirage le recalcule pour ce qui reste de l'heure.
    let still_true = |mut c: ScheduleConflictDto| {
        match c.position {
            None => (c.kind == ScheduleConflictKind::ManualEdit).then_some(())?,
            Some(p) => c.position = Some(position_of[old_lines.get(&p)?]),
        }
        Some(c)
    };
    let mut kept: Vec<ScheduleConflictDto> = previous.into_iter().filter(|c| !is_length(c.kind)).filter_map(still_true).collect();
    let row = &mut *stored.hour;
    // La playlist suivait le log : elle suit la nouvelle version. Sinon (log modifie depuis le chargement) le rechargement reste a faire.
    let synced = row.loaded_version.is_none_or(|v| v == row.version);
    row.version += 1;
    if synced {
        row.loaded_version = Some(row.version);
    }
    let by = request.requested_by.as_deref().unwrap_or("opérateur");
    row.edited_by = Some(by.to_owned());
    row.edited_from.clone_from(&request.requested_from);
    row.edited_at_utc = Some(now);
    row.clock_id = planned.clock_id;
    row.clock_name.clone_from(&planned.clock_name);
    row.music_template_id = planned.sequence_id;
    row.music_template_name.clone_from(&planned.sequence_name);
    row.planned_ms = planned_ms;
    row.delta_ms = delta_ms;
    row.screens_ms = planned.plan.screens_ms();
    conflicts.extend(duration_conflict(hour, delta_ms, end_utc, planned.tolerance, tz));
    let from = |open: &str, close: &str| {
        request
            .requested_from
            .as_ref()
            .map(|f| format!("{open}{f}{close}"))
            .unwrap_or_default()
    };
    let (version, local) = (row.version, now.in_zone(tz));
    conflicts.push(info_note(
        hour,
        format!(
            "Suite de l'heure régénérée le {} à {} par {by}{} · v{version} : {} élément(s) remplacé(s) de {} à {}",
            dm(local),
            hm(local),
            from(" (", ")"),
            tail.replaceable.len(),
            work.from,
            work.until.as_deref().unwrap_or("la fin de l'heure")
        ),
        format!(
            "v{version} · {by}{} · reprise à +{} · {} tirée(s), {} gardée(s)",
            from(" @ ", ""),
            fmt_ms(fresh.at_ms.into()),
            fresh.entries.len(),
            work.kept.len()
        ),
    ));
    // Au log : les conflits gardes, puis ceux de cette regeneration (la reponse ne rend que les nouveaux).
    kept.retain(|c| {
        !conflicts
            .iter()
            .any(|n| (n.kind, &n.message, n.position) == (c.kind, &c.message, c.position))
    });
    kept.extend(conflicts.iter().cloned());
    row.conflicts_json = mapping::conflicts_to_json(&kept);
    let copied: Vec<i32> = planned.plan.integrated.iter().map(|i| i.list_id).collect();
    let mut ordered: Vec<&LogEntryRow> = stored.lines.iter().map(|r| &**r).chain(&new_rows).collect();
    ordered.sort_by_key(|r| r.position);
    let mut screens = loaded_screens(db, work.station_id, hour, &ordered, &copied).await?;
    stored.add(new_rows);
    save_hours(db, std::iter::once(stored).chain(&mut screens)).await
}

/// Ordre du log d'une heure apres « Régénérer la suite » : d'abord ce qui n'est plus a venir (passe, a l'antenne, saute, hors de la playlist), dans l'ordre d'avant ;
/// puis ce qui est a venir, dans l'ordre de la playlist. Un emplacement voice track vide retire de la suite (jamais diffuse) reste juste avant la ligne tiree qui le
/// suivait. `rows` : toutes les lignes, les `new` dernieres sont celles du tirage ; leur position devient leur rang.
fn number(playlist: &[PlaylistEntry], rows: &mut [&mut LogEntryRow], new: usize) {
    let index: HashMap<i64, usize> = playlist
        .iter()
        .enumerate()
        .filter(|(_, e)| e.is_pending())
        .map(|(i, e)| (e.id, i))
        .collect();
    let place = |r: &LogEntryRow| r.playlist_entry_id.and_then(|id| index.get(&id)).map(|i| *i as f64);
    let mut keys: Vec<Option<f64>> = rows.iter().map(|r| place(r)).collect();
    let mut next = f64::MAX;
    let first_new = keys.len() - new;
    for key in keys[first_new..].iter_mut().rev() {
        match key {
            Some(at) => next = *at,
            None => *key = Some(if next == f64::MAX { next } else { next - 0.5 }),
        }
    }
    let mut order: Vec<usize> = (0..rows.len()).collect();
    order.sort_by(|a, b| match (keys[*a], keys[*b]) {
        (None, None) => rows[*a].position.cmp(&rows[*b].position),
        (a, b) => a.partial_cmp(&b).expect("rangs comparables"),
    });
    for (position, i) in (0..).zip(order) {
        rows[i].position = position;
    }
}

/// Note d'information sur un geste.
pub(super) fn info_note(hour_start_utc: DateTime, message: String, detail: String) -> ScheduleConflictDto {
    conflict(
        ScheduleConflictKind::ManualEdit,
        ConflictSeverity::Info,
        hour_start_utc,
        message,
        detail,
    )
}

pub(super) fn conflict(
    kind: ScheduleConflictKind,
    severity: ConflictSeverity,
    hour_start_utc: DateTime,
    message: String,
    detail: String,
) -> ScheduleConflictDto {
    ScheduleConflictDto {
        kind,
        severity,
        hour_start_utc,
        position: None,
        message,
        advice: Some(schedule_conflict_text::default_advice(kind, Some(severity))),
        detail: Some(detail),
    }
}

/// Fin prevue de l'heure telle que l'antenne la jouera : la playlist (lignes gardees comprises) et les ecrans que leur evenement inserera encore (`screens_to_come`,
/// pas encore dans la playlist), chacun a son instant de tir, comme InsertList les place : il passe a la premiere fin de ligne apres son tir et pousse ce qui suit ; un
/// repere souple absorbe ce qui passe avant lui (il ne part jamais avant son heure), une heure fixe ne bouge pas. Un ecran tire pendant la derniere ligne de l'heure (ou
/// apres) passe apres elle. Duree depuis le top, ecart a 60:00, instant.
///
/// Approximation assumee : le placement de l'ecran n'est pas distingue. AfterNext (passe en realite apres la ligne suivante, deja prechargee) et AtTime (part a son
/// heure, ce qui joue est coupe) sont projetes comme AfterCurrent, a la premiere fin de ligne apres le tir : l'ordre des lignes peut differer d'une ligne, la duree
/// totale de l'heure non.
pub fn project_hour(list: &[PlaylistEntry], hour: DateTime, now_utc: DateTime, screens_to_come: &[ScreenBreak]) -> (i32, i32, DateTime) {
    let Some(last) = list.iter().rfind(|e| e.log_hour_utc == Some(hour)) else {
        return (0, -HOUR_MS, hour);
    };
    let mut screens: Vec<&ScreenBreak> = screens_to_come.iter().collect();
    screens.sort_by_key(|s| s.offset_ms);
    let mut screens: VecDeque<(DateTime, TimeDelta)> = screens
        .iter()
        .map(|s| (hour.add_ms(s.offset_ms.into()), TimeDelta::milliseconds(s.length_ms.into())))
        .collect();
    let mut end;
    if last.is_pending() {
        let mut cursor = handover_utc(list, now_utc);
        end = cursor;
        for e in list.iter().filter(|e| e.is_pending()) {
            let mut at = start_at(e, cursor, now_utc);
            while let Some((fire, length)) = screens.pop_front_if(|s| s.0 <= at) {
                cursor = fire.max(cursor) + length;
                at = start_at(e, cursor, now_utc);
            }
            cursor = at.plus(e.air_length());
            if e.id == last.id {
                end = cursor;
                break;
            }
        }
    } else {
        end = last
            .ended_at_utc
            .unwrap_or_else(|| last.started_at_utc.unwrap_or(hour).plus(last.air_length()));
    }
    let hour_end = hour + TimeDelta::hours(1);
    while let Some((fire, length)) = screens.pop_front_if(|s| s.0 < hour_end) {
        end = fire.max(end) + length;
    }
    let ms = (end - hour).num_milliseconds();
    let delta = (ms - i64::from(HOUR_MS)).clamp(i32::MIN.into(), i32::MAX.into());
    (ms.clamp(0, i32::MAX.into()) as i32, delta as i32, end)
}

/// Ecart a 60:00 de l'heure telle que la playlist la jouera, suite regeneree et lignes gardees comprises, au-dela de la tolerance de la station.
fn duration_conflict(hour: DateTime, delta_ms: i32, end_utc: DateTime, tolerance: TimeSpan, tz: TimeZone) -> Option<ScheduleConflictDto> {
    let delta = i64::from(delta_ms);
    let tolerance_ms = tolerance.ticks() / TimeSpan::TICKS_PER_MILLISECOND;
    let detail = format!(
        "fin prévue de l'heure dans la playlist à {} · écart {}{} · tolérance {} s",
        hms(end_utc.in_zone(tz)),
        if delta >= 0 { "+" } else { "−" },
        fmt_ms(delta.abs()),
        whole(tolerance.total_seconds())
    );
    if delta > tolerance_ms {
        let severity = if delta > 180_000 {
            ConflictSeverity::Warning
        } else {
            ConflictSeverity::Info
        };
        let message = format!(
            "L'heure, suite régénérée comprise, dépasse 60:00 de {} : le dernier titre sera coupé par le repère de l'heure suivante ou la décalera.",
            fmt_ms(delta)
        );
        return Some(conflict(ScheduleConflictKind::HourOverrun, severity, hour, message, detail));
    }
    (delta < -tolerance_ms).then(|| {
        let message = format!(
            "Il manque {} pour arriver à 60:00, suite régénérée comprise : l'heure suivante partira en avance, ou un silence apparaîtra si un repère attend son heure.",
            fmt_ms(-delta)
        );
        conflict(ScheduleConflictKind::HourUnderrun, ConflictSeverity::Error, hour, message, detail)
    })
}
