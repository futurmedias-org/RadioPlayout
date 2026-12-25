//! Tirage des heures de demonstration et generation suivie (contrat 1.27).

use std::sync::Mutex;
use std::time::{Duration, Instant};

use radio_client_core::generation_tracking::{GenerationProgress, GenerationRunning};
use radio_client_core::{Error, Progress, Result};
use radio_contracts::{
    ConflictSeverity, CuePointsDto, DateTime, GenerationJobDto, GenerationJobState, GenerationListReportDto, GenerationReportDto,
    GenerationRequestDto, GenerationStep, ItemKind, LogEntryDto, LogHourDto, LogListDto, ScheduleConflictDto, ScheduleConflictKind,
    VoiceOverlayDto, schedule_conflict_text, tracked_generation, voice_slot_rules, voice_track_conventions,
};

use super::hours::{music, retime};
use super::seed::{POOL, VT_AFTER_SCREEN, VT_OPENING};
use super::{DemoLogStore, DemoVoice, State, conflict, slots_of_hours};
use crate::dotnet_random::DotnetRandom;
use crate::support::{count, days, hours, lock, owned, report};

/// Heures locales qui portent les emplacements voice track.
const VOICED: std::ops::RangeInclusive<u32> = 7..=18;
const MINUTE: i64 = 60_000;

/// `DateTime.GetHashCode()`.
fn date_hash(at: DateTime) -> i32 {
    let ticks = at.ticks();
    ticks as i32 ^ (ticks >> 32) as i32
}

/// Graine d'un tirage sans graine imposee.
fn any_seed() -> i32 {
    (DateTime::utc_now().ticks() / 10_000) as i32
}

/// Marqueurs d'un element joue en entier.
fn whole(duration_ms: i32) -> CuePointsDto {
    CuePointsDto {
        cue_out_ms: Some(duration_ms),
        ..Default::default()
    }
}

/// Une heure en cours de tirage : les lignes s'ajoutent a la suite.
struct Draft<'a> {
    state: &'a mut State,
    rng: DotnetRandom,
    start: DateTime,
    entries: Vec<LogEntryDto>,
    conflicts: Vec<ScheduleConflictDto>,
    at: i64,
    /// Une heure sur neuf est trop courte : conflit visible.
    short: bool,
}

impl Draft<'_> {
    /// Ligne a la suite, avec son numero et sa place.
    fn push(&mut self, line: LogEntryDto) {
        self.at += i64::from(line.air_length_ms);
        self.entries.push(line);
    }

    fn line(&mut self) -> LogEntryDto {
        LogEntryDto {
            id: self.state.new_id(),
            hour_start_utc: self.start,
            position: count(self.entries.len()),
            scheduled_at_utc: self.start.add_ms(self.at),
            ..Default::default()
        }
    }

    fn jingle(&mut self, timing: i32, offset_ms: i64) {
        self.at = if timing == 1 { offset_ms } else { self.at.max(offset_ms) };
        let line = LogEntryDto {
            media_item_id: Some(9000),
            kind: ItemKind::Jingle,
            title: "Jingle station".to_owned(),
            file_path: "/j/jingle.wav".to_owned(),
            duration_ms: 8000,
            cues: whole(8000),
            timing,
            fixed_time_utc: Some(self.start.add_ms(offset_ms)),
            air_length_ms: 8000,
            source_label: owned("Jingle"),
            ..self.line()
        };
        self.push(line);
    }

    fn fill(&mut self, target: i64) {
        while target - self.at > 30_000 {
            if self.short && target == 60 * MINUTE && target - self.at < 200_000 {
                break;
            }
            self.title();
        }
    }

    fn title(&mut self) {
        let p = POOL[self.rng.index(POOL.len())];
        let relaxed = self.rng.next_max(12) == 0;
        let ago = 20 + self.rng.next_max(30);
        let note = relaxed.then(|| format!("séparation artiste réduite de moitié : même artiste il y a {ago} min (minimum 1 h)"));
        let position = count(self.entries.len());
        let mut line = music(self.state.new_id(), self.start, p, position, Some("Musique"), note);
        line.scheduled_at_utc = self.start.add_ms(self.at);
        if relaxed {
            let penalty = 50 * (60 - ago) / 60;
            self.conflicts.push(ScheduleConflictDto {
                kind: ScheduleConflictKind::RuleRelaxed,
                severity: ConflictSeverity::Warning,
                hour_start_utc: self.start,
                position: Some(position),
                message: format!(
                    "{} - {} : séparation artiste réduite de moitié pour trouver un titre — même artiste il y a {ago} min (minimum 1 h).",
                    p.artist, p.title
                ),
                advice: Some(schedule_conflict_text::default_advice(ScheduleConflictKind::RuleRelaxed, Some(ConflictSeverity::Warning))),
                detail: Some(format!(
                    "palier 3/5 · pénalité {penalty} · budget 0 · 4 éligible(s) sur {} · artiste à {ago} min (fenêtre 60 min, pénalité {penalty})",
                    POOL.len()
                )),
            });
        }
        self.push(line);
    }

    /// Ecran recopie dans l'heure par le creneau Ecran de l'horloge : ouverture, spots, fermeture, a la suite du bloc.
    fn screen(&mut self, list: i32, name: &str, spots: &[(&str, &str, i32)]) {
        let block = [("DECRO PUB BIP", "DECRO PUB BIP", 3)]
            .iter()
            .chain(spots)
            .chain(&[("RACCRO PUB BIP", "RACCRO PUB BIP", 3)]);
        for (k, (title, source, seconds)) in block.enumerate() {
            let ms = seconds * 1000;
            let line = LogEntryDto {
                media_item_id: Some(8100 + k as i64),
                kind: if title.ends_with("BIP") || *source == "PROMO" {
                    ItemKind::Jingle
                } else {
                    ItemKind::Ad
                },
                title: (*title).to_owned(),
                file_path: format!("/pub/{list}-{k}.wav"),
                duration_ms: ms,
                cues: whole(ms),
                air_length_ms: ms,
                source_label: owned(source),
                screen_list_id: Some(list),
                screen_name: owned(name),
                ..self.line()
            };
            self.push(line);
        }
    }

    /// Emplacement voice track (contrat 1.13) : vide (duree prevue, sans fichier) ou deja rempli par l'animateur.
    fn voice_slot(&mut self, label: &str, nominal_ms: i32, recorded: bool, voice_ms: i32) {
        let artist = voice_track_conventions::ARTIST.to_owned();
        if !recorded {
            let line = LogEntryDto {
                kind: ItemKind::Voicetrack,
                title: voice_slot_rules::title(Some(label)).to_owned(),
                artist,
                duration_ms: nominal_ms,
                cues: super::voice_slots::empty_cues(nominal_ms),
                air_length_ms: nominal_ms,
                source_label: owned(label),
                note: owned(voice_slot_rules::PENDING_NOTE),
                voice_slot_ms: Some(nominal_ms),
                ..self.line()
            };
            return self.push(line);
        }
        let now = self.state.now();
        let minutes = 17 * 60 + (self.entries.len() as i64 * 3) % 50;
        let midnight = DateTime::from_ticks(now.ticks() - now.time_of_day_ticks(), now.kind());
        let at = (midnight - days(1)).add_ms(minutes * MINUTE);
        let line = self.line();
        let voice = 9700 + line.id;
        let after = self.entries.last().map_or("le top", |e| e.title.as_str());
        let line = LogEntryDto {
            media_item_id: Some(voice),
            kind: ItemKind::Voicetrack,
            title: format!("VT : après {after}"),
            artist,
            file_path: self.state.options.voice_file_path.clone().unwrap_or_default(),
            duration_ms: voice_ms,
            cues: CuePointsDto {
                cue_in_ms: 150,
                cue_out_ms: Some(voice_ms),
                segue_ms: Some(voice_ms),
                fade_out_ms: Some(1000),
                ..Default::default()
            },
            air_length_ms: voice_ms - 150,
            source_label: owned(label),
            note: Some(super::voice_slots::recorded_note(at, self.state.options.time_zone)),
            voice_slot_ms: Some(nominal_ms),
            ..line
        };
        self.state.voices.insert(
            line.id,
            DemoVoice {
                recorded_by: "julie".to_owned(),
                recorded_at_utc: at,
            },
        );
        self.push(line);
    }
}

fn locked(hour_start: DateTime, message: String, advice: String) -> ScheduleConflictDto {
    ScheduleConflictDto {
        kind: ScheduleConflictKind::HourLocked,
        severity: ConflictSeverity::Info,
        hour_start_utc: hour_start,
        message,
        advice: Some(advice),
        detail: owned("démonstration"),
        ..Default::default()
    }
}

/// Une heure qui porte un emplacement rempli n'est jamais regeneree (comme le serveur) ; la phrase du rapport.
fn voice_lock(hour: &LogHourDto) -> Option<ScheduleConflictDto> {
    let filled = hour
        .entries
        .iter()
        .filter(|e| e.is_voice_slot() && !e.is_empty_voice_slot())
        .count();
    let s = if filled > 1 { "s" } else { "" };
    (filled > 0).then(|| {
        locked(
            hour.hour_start_utc,
            format!(
                "Cette heure contient {filled} voix enregistrée{s} ({filled} emplacement{s} rempli{s}) : elle a été conservée telle quelle."
            ),
            "Videz les emplacements (Programmation › VOICE TRACK) pour la régénérer.".to_owned(),
        )
    })
}

/// Ajoute un rapport partiel ; la duree de chacun compte.
fn add(total: &mut GenerationReportDto, part: &GenerationReportDto) {
    total.hours_generated += part.hours_generated;
    total.hours_skipped += part.hours_skipped;
    total.entries += part.entries;
    total.conflicts.extend(part.conflicts.iter().cloned());
    total.elapsed_seconds += part.elapsed_seconds;
}

/// Rapport de toutes les listes : totaux, puis le detail par liste.
fn all_lists(mut total: GenerationReportDto, parts: &[(LogListDto, GenerationReportDto)]) -> GenerationReportDto {
    parts.iter().for_each(|(_, part)| add(&mut total, part));
    let detail = |(list, part): &(LogListDto, GenerationReportDto)| GenerationListReportDto {
        log_list_id: list.id,
        code: list.code.clone(),
        name: list.name.clone(),
        hours_generated: part.hours_generated,
        hours_skipped: part.hours_skipped,
        entries: part.entries,
    };
    total.lists = Some(parts.iter().map(detail).collect());
    total
}

impl State {
    pub(super) fn draw_hour(&mut self, station_id: i32, start: DateTime, seed: i32) -> LogHourDto {
        let zone = self.options.time_zone;
        let local = start.in_zone(zone).hour();
        let voiced = VOICED.contains(&local);
        let now = self.now();
        let loaded = start < now - hours(1);
        let mut draft = Draft {
            state: self,
            rng: DotnetRandom::new(seed ^ date_hash(start)),
            start,
            entries: Vec::new(),
            conflicts: Vec::new(),
            at: 0,
            short: start.hour() % 9 == 4,
        };
        draft.jingle(1, 0);
        // Les deux emplacements de l'horloge STD : deja remplis dans les heures passees, et le premier dans une heure sur trois a venir (preparee la veille).
        if voiced {
            draft.title();
            draft.title();
            draft.voice_slot(VT_OPENING, 20_000, loaded || local % 3 == 0, 18_400);
        }
        draft.fill(14 * MINUTE);
        // Une voix posee pendant le deuxieme titre : badge « 🎙 voix 0:12 à 1:30 · −12 dB » sous la ligne.
        if let Some(host) = draft.entries.get_mut(2).filter(|e| e.kind == ItemKind::Music) {
            host.overlay = Some(VoiceOverlayDto {
                media_item_id: Some(9900),
                file_path: "/vt/demo-voix.wav".to_owned(),
                title: format!("VT : pendant {}", host.title),
                duration_ms: 12_400,
                cue_in_ms: 150,
                cue_out_ms: 12_150,
                offset_ms: 90_000,
                ..Default::default()
            });
        }
        let garage = ("Garage du centre — révision", "PUB · Garage du centre", 30);
        let festival = ("Festival de l'été", "PUB · Festival de l'été", 25);
        let medley = |seconds| ("Medley comblage", "MEDLEYS COMBLAGES", seconds);
        draft.screen(
            1,
            "Écran pub H15",
            &[garage, festival, ("Promo de la station", "PROMO", 20), medley(14)],
        );
        draft.fill(20 * MINUTE);
        draft.jingle(2, 20 * MINUTE);
        draft.fill(40 * MINUTE);
        draft.jingle(2, 40 * MINUTE);
        draft.fill(44 * MINUTE);
        draft.screen(2, "Écran pub H45", &[festival, garage, medley(19)]);
        if voiced {
            draft.voice_slot(VT_AFTER_SCREEN, 15_000, loaded, 13_900);
        }
        draft.fill(60 * MINUTE);
        let hour = LogHourDto {
            station_id,
            hour_start_utc: start,
            clock_id: Some(1),
            clock_name: owned("Standard musique + habillage"),
            generated_at_utc: Some(now),
            state: i32::from(loaded),
            entries: draft.entries,
            conflicts: draft.conflicts,
            ..Default::default()
        };
        retime(hour, zone)
    }

    /// Tire l'heure, la garde et la compte.
    fn draw_into(&mut self, report: &mut GenerationReportDto, at: DateTime, seed: i32) {
        let hour = self.draw_hour(report.station_id, at, seed.wrapping_add(report.hours_generated));
        report.hours_generated += 1;
        report.entries += count(hour.entries.len());
        report.conflicts.extend(hour.conflicts.iter().cloned());
        self.store(hour);
    }

    pub(super) fn generate_main(&mut self, station_id: i32, from: DateTime, to: DateTime, overwrite: bool) -> GenerationReportDto {
        let seed = any_seed();
        let mut report = GenerationReportDto {
            station_id,
            from_utc: from,
            to_utc: to,
            elapsed_seconds: 0.4,
            ..Default::default()
        };
        for at in slots_of_hours(from, to) {
            let existing = self.hours.get(&at.ticks());
            if existing.is_some_and(|h| h.state == 1 || !overwrite) {
                report.hours_skipped += 1;
            } else if let Some(lock) = existing.and_then(voice_lock) {
                report.hours_skipped += 1;
                report.conflicts.push(lock);
            } else {
                self.draw_into(&mut report, at, seed);
            }
        }
        report
    }

    pub(super) fn generate_with(&mut self, station_id: i32, request: &GenerationRequestDto) -> Result<GenerationReportDto> {
        // Toutes les listes (complement ADR-0020 du 2026-09-30) : les ecrans d'abord, puis la principale, comme le serveur.
        if request.all_lists != Some(true) || !self.has_screens() {
            return self.generate_one(station_id, request);
        }
        let mut parts = Vec::new();
        for list in self.screens_then_main(station_id) {
            let one = GenerationRequestDto {
                log_list_id: list.id,
                all_lists: Some(false),
                ..request.clone()
            };
            let report = self.generate_one(station_id, &one)?;
            parts.push((list, report));
        }
        parts.rotate_right(1); // la principale d'abord dans le rapport
        let total = GenerationReportDto {
            station_id,
            from_utc: request.from_utc,
            to_utc: request.to_utc,
            ..Default::default()
        };
        Ok(all_lists(total, &parts))
    }

    fn has_screens(&self) -> bool {
        self.lists.iter().any(|l| l.id != LogListDto::MAIN_ID)
    }

    fn screens_then_main(&self, station_id: i32) -> Vec<LogListDto> {
        let screens = self.lists.iter().filter(|l| l.id != LogListDto::MAIN_ID).cloned();
        screens.chain([LogListDto::main(station_id)]).collect()
    }

    fn generate_one(&mut self, station_id: i32, request: &GenerationRequestDto) -> Result<GenerationReportDto> {
        let (from, to) = (request.from_utc, request.to_utc);
        if request.log_list_id != LogListDto::MAIN_ID {
            return self.generate_screen(station_id, request);
        }
        if !request.keep_manual {
            return Ok(self.generate_main(station_id, from, to, request.overwrite));
        }
        let seed = request.seed.unwrap_or_else(any_seed);
        let mut report = GenerationReportDto {
            station_id,
            from_utc: from,
            to_utc: to,
            elapsed_seconds: 0.3,
            ..Default::default()
        };
        for at in slots_of_hours(from, to) {
            let existing = self.hours.get(&at.ticks());
            if let Some(lock) = existing.filter(|h| h.state == 0).and_then(voice_lock) {
                report.hours_skipped += 1;
                report.conflicts.push(lock);
                continue;
            }
            let Some(hour) = existing.filter(|h| h.state == 1 || !request.overwrite || h.is_manually_edited) else {
                self.draw_into(&mut report, at, seed);
                continue;
            };
            report.hours_skipped += 1;
            if hour.is_manually_edited && hour.state == 0 {
                report.conflicts.push(locked(
                    at,
                    "Cette heure a été modifiée à la main : elle a été conservée telle quelle.".to_owned(),
                    schedule_conflict_text::default_advice(ScheduleConflictKind::HourLocked, Some(ConflictSeverity::Info)),
                ));
            }
        }
        Ok(report)
    }

    /// Liste separee : un ecran pub de 3 spots par heure couverte par la grille de la liste.
    fn generate_screen(&mut self, station_id: i32, request: &GenerationRequestDto) -> Result<GenerationReportDto> {
        let id = request.log_list_id;
        let mut report = GenerationReportDto {
            station_id,
            from_utc: request.from_utc,
            to_utc: request.to_utc,
            elapsed_seconds: 0.2,
            ..Default::default()
        };
        for hour in slots_of_hours(request.from_utc, request.to_utc) {
            if self.resolve_clock(id, hour) == 0 {
                continue;
            }
            if self.hour_of(id, hour).is_some_and(|h| h.state == 1 || !request.overwrite) {
                report.hours_skipped += 1;
                continue;
            }
            let Some(list) = self.lists.iter().find(|l| l.id == id) else {
                return conflict(format!("Liste n° {id} inconnue."));
            };
            let start = hour.add_ms(i64::from(list.insert_offset_min.unwrap_or(15)) * MINUTE);
            let spot = |i: i32| {
                let advertiser = (hour.hour() as i32 + i) % 9 + 1;
                LogEntryDto {
                    id: self.new_id(),
                    hour_start_utc: hour,
                    position: i,
                    media_item_id: Some(8000 + i64::from(i)),
                    kind: ItemKind::Ad,
                    title: format!("Spot {} · annonceur {advertiser}", i + 1),
                    file_path: format!("/pub/spot{}.wav", i + 1),
                    duration_ms: 30_000,
                    cues: whole(30_000),
                    timing: i32::from(i == 0),
                    fixed_time_utc: (i == 0).then_some(start),
                    scheduled_at_utc: start.add_ms(30_000 * i64::from(i)),
                    air_length_ms: 30_000,
                    source_label: Some(format!("PUB · Annonceur {advertiser}")), // comme la generation du serveur : la campagne
                    ..Default::default()
                }
            };
            let entries: Vec<_> = (0..3).map(spot).collect();
            report.hours_generated += 1;
            report.entries += count(entries.len());
            self.put(
                id,
                LogHourDto {
                    station_id,
                    hour_start_utc: hour,
                    clock_id: Some(5),
                    clock_name: owned("Écran pub"),
                    generated_at_utc: Some(self.now()),
                    planned_ms: 90_000,
                    entries,
                    log_list_id: id,
                    ..Default::default()
                },
            );
        }
        Ok(report)
    }

    /// La generation en cours, ou la derniere finie depuis moins d'une heure.
    pub(super) fn current_generation(&self) -> Option<GenerationJobDto> {
        let recent = self.now() - hours(1);
        let known = |j: &&GenerationJobDto| j.state == GenerationJobState::Running || j.finished_utc.is_some_and(|at| at > recent);
        self.last_job.as_ref().filter(known).cloned()
    }
}

/// Generation suivie en cours : jamais « en cours » pour toujours, la suivante doit pouvoir partir. Abandonnee (futur lache), elle est rendue en echec.
struct Running<'a> {
    state: &'a Mutex<State>,
    job: Option<GenerationJobDto>,
}

impl Running<'_> {
    /// Etat suivant, garde puis annonce.
    fn advance(&mut self, progress: Option<&Progress<GenerationProgress>>, change: impl FnOnce(&mut GenerationJobDto)) {
        if let Some(job) = &mut self.job {
            change(job);
            lock(self.state).last_job = Some(job.clone());
            report(
                progress,
                GenerationProgress {
                    job: job.clone(),
                    reconnecting: false,
                },
            );
        }
    }

    fn end(&mut self, error: &str) {
        if let Some(mut job) = self.job.take() {
            job.state = GenerationJobState::Failed;
            let mut state = lock(self.state);
            job.finished_utc = Some(state.now());
            job.error = owned(error);
            state.last_job = Some(job);
        }
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.end("génération de démonstration abandonnée");
    }
}

impl DemoLogStore {
    pub(super) async fn run(
        &self,
        station_id: i32,
        request: &GenerationRequestDto,
        progress: Option<&Progress<GenerationProgress>>,
    ) -> Result<GenerationReportDto> {
        let clock = Instant::now();
        let (mut running, order, slots, all) = {
            let mut state = lock(&self.state);
            let zone = state.options.time_zone;
            if let Some(job) = state.last_job.as_ref().filter(|j| j.state == GenerationJobState::Running) {
                let message = tracked_generation::busy(job, zone, state.now());
                return Err(Error::GenerationInProgress(Box::new(GenerationRunning {
                    message,
                    running: Some(job.clone()),
                })));
            }
            let all = request.generates_all_lists() && state.has_screens();
            let order = if all {
                state.screens_then_main(station_id)
            } else {
                let asked = state.lists.iter().find(|l| l.id == request.log_list_id).cloned();
                vec![asked.unwrap_or_else(|| LogListDto::main(station_id))]
            };
            // Plage d'heures de chaque jour, dans le fuseau de la demonstration.
            let window = tracked_generation::window(request).map_err(|e| Error::InvalidArgument(e.to_string()))?;
            let slots: Vec<_> = slots_of_hours(request.from_utc, request.to_utc)
                .filter(|at| tracked_generation::in_window(*at, zone, window))
                .collect();
            let job = GenerationJobDto {
                id: format!("demo-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]),
                station_id,
                state: GenerationJobState::Running,
                requested_by: state.options.current_user.clone(),
                started_utc: state.now(),
                request: GenerationRequestDto {
                    all_lists: Some(all),
                    ..request.clone()
                },
                step: GenerationStep::Preparing,
                hours_total: count(slots.len() * order.len()),
                list_name: order.first().map(|l| l.name.clone()),
                list_index: 1,
                list_count: count(order.len()),
                ..Default::default()
            };
            state.last_job = Some(job.clone());
            (
                Running {
                    state: &self.state,
                    job: Some(job),
                },
                order,
                slots,
                all,
            )
        };
        running.advance(progress, |_| ());

        let mut parts = Vec::new();
        for (i, list) in order.into_iter().enumerate() {
            let mut part = GenerationReportDto {
                station_id,
                from_utc: request.from_utc,
                to_utc: request.to_utc,
                ..Default::default()
            };
            for at in &slots {
                let one = GenerationRequestDto {
                    from_utc: *at,
                    to_utc: at.add_ms(60 * MINUTE),
                    log_list_id: list.id,
                    all_lists: Some(false),
                    hour_from: None,
                    hour_to: None,
                    ..request.clone()
                };
                let (drawn, delay) = {
                    let mut state = lock(&self.state);
                    (state.generate_one(station_id, &one), state.options.generation_hour_delay)
                };
                match drawn {
                    Ok(report) => add(&mut part, &report),
                    Err(error) => {
                        running.end(&error.to_string());
                        return Err(error);
                    }
                }
                running.advance(progress, |job| {
                    job.step = GenerationStep::Generating;
                    job.hours_done += 1;
                    job.list_name = Some(list.name.clone());
                    job.list_index = count(i + 1);
                    job.hour_utc = Some(*at);
                });
                if !delay.is_zero() {
                    tokio::time::sleep(delay).await;
                }
            }
            parts.push((list, part));
        }
        // Le rapport comme celui du serveur : la principale d'abord dans le detail par liste.
        parts.sort_by_key(|(list, _)| !list.is_main());
        let total = GenerationReportDto {
            station_id,
            from_utc: request.from_utc,
            to_utc: request.to_utc,
            ..Default::default()
        };
        let mut done = all_lists(total, &parts);
        done.elapsed_seconds = clock.elapsed().as_secs_f64();
        if !all {
            done.lists = None;
        }
        let finished = lock(&self.state).now();
        running.advance(progress, |job| {
            job.state = GenerationJobState::Succeeded;
            job.finished_utc = Some(finished);
            job.step = GenerationStep::Done;
            job.hours_done = job.hours_total;
            job.report = Some(done.clone());
        });
        running.job = None;
        Ok(done)
    }

    pub(super) async fn follow(&self, job: GenerationJobDto, progress: Option<&Progress<GenerationProgress>>) -> GenerationJobDto {
        let job = loop {
            let last = lock(&self.state).last_job.clone().filter(|last| last.id == job.id);
            match last {
                Some(last) if last.state == GenerationJobState::Running => {
                    report(
                        progress,
                        GenerationProgress {
                            job: last,
                            reconnecting: false,
                        },
                    );
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                Some(last) => break last,
                None => break job,
            }
        };
        report(
            progress,
            GenerationProgress {
                job: job.clone(),
                reconnecting: false,
            },
        );
        job
    }
}
