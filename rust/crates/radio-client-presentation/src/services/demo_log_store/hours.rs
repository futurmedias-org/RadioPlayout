//! Heures de la liste principale : lecture, duree et conflits, lignes remplacees, retirees, deplacees ou ajoutees, import et export.

use chrono::{Days, NaiveDate, NaiveTime};
use radio_automation::air_time;
use radio_client_core::Result;
use radio_contracts::{
    ConflictSeverity, CuePointsDto, DateTime, DateTimeKind, ItemKind, LogEntryDto, LogHourDto, LogListDto, MediaDetailDto,
    ScheduleConflictDto, ScheduleConflictKind, TimeZone, VoiceDuckDto, VoiceOverlayDto, VoiceTrackDto, free_hour_rules,
    schedule_conflict_text, screen_blocks, text, voice_overlay_rules, voice_track_conventions,
};

use super::seed::{POOL, Title};
use super::{State, conflict, invalid, slots_of_hours};
use crate::dotnet_random::DotnetRandom;
use crate::local_time::zone_to_utc;
use crate::support::{count, hours, ms_between, owned};

const HOUR_MS: i64 = 3_600_000;
const TOLERANCE_MS: i64 = 30_000;
/// Auteur des gestes que la demonstration ne rapporte pas au compte de la session.
const DEMO_USER: &str = "démo";

pub(super) fn midnight_utc(day: NaiveDate, zone: TimeZone) -> DateTime {
    zone_to_utc(day.and_time(NaiveTime::MIN), zone)
}

/// « 3:05 », « 1:02:05 » au-dela d'une heure, comme le serveur.
fn length(ms: i64) -> String {
    let s = ms.unsigned_abs() / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// Recalcule positions, heures projetees et conflits de duree (meme regle que le serveur, simplifiee).
pub(super) fn retime(mut hour: LogHourDto, zone: TimeZone) -> LogHourDto {
    use ConflictSeverity as Severity;
    use ScheduleConflictKind as Kind;

    let start = hour.hour_start_utc;
    let mut conflicts = std::mem::take(&mut hour.conflicts);
    conflicts.retain(|c| {
        !matches!(
            c.kind,
            Kind::HourOverrun | Kind::HourUnderrun | Kind::MarkerGap | Kind::MarkerOverrun
        )
    });
    let mut add = |kind, severity, position: Option<usize>, message: String, advice: String, detail: String| {
        conflicts.push(ScheduleConflictDto {
            kind,
            severity,
            hour_start_utc: start,
            position: position.map(count),
            message,
            advice: Some(advice),
            detail: Some(detail),
        });
    };
    let mut at = 0i64;
    let mut previous = "Le titre avant le repère".to_owned();
    for (i, e) in hour.entries.iter_mut().enumerate() {
        e.position = count(i);
        // Heure libre (contrat 1.29) : aucune heure fixe ou souple interne, quelle que soit l'edition ; elle part a son top.
        if hour.is_free && i > 0 && e.timing != 0 {
            e.timing = 0;
            e.fixed_time_utc = None;
        }
        if let Some(imposed) = e.fixed_time_utc.filter(|_| e.timing != 0) {
            let offset = ms_between(imposed, start);
            let clock = imposed.in_zone(zone).naive().format("%H:%M:%S");
            let fixed = e.timing == 1;
            let kind = if fixed { "fixe" } else { "souple" };
            if at > offset + TOLERANCE_MS {
                let over = length(at - offset);
                add(
                    Kind::MarkerOverrun,
                    if fixed { Severity::Warning } else { Severity::Info },
                    Some(i),
                    if fixed {
                        format!("{previous} déborde de {over} sur le repère fixe de {clock} : il sera coupé en fondu.")
                    } else {
                        format!("{previous} déborde de {over} sur le repère souple de {clock} : le repère sera décalé de {over}.")
                    },
                    schedule_conflict_text::default_advice(Kind::MarkerOverrun, None),
                    format!(
                        "repère {kind} à +{} · fin du précédent à +{} · débordement {over} · tolérance 30 s",
                        length(offset),
                        length(at)
                    ),
                );
            } else if at < offset - TOLERANCE_MS {
                let gap = length(offset - at);
                add(
                    Kind::MarkerGap,
                    Severity::Error,
                    Some(i),
                    format!(
                        "Rien n'est prévu pendant {gap} avant le repère {kind} de {clock} : silence à l'antenne si le repère attend son heure."
                    ),
                    schedule_conflict_text::default_advice(Kind::MarkerGap, None),
                    format!(
                        "repère {kind} à +{} · fin du précédent à +{} · trou {gap} · tolérance 30 s",
                        length(offset),
                        length(at)
                    ),
                );
            }
            at = if fixed { offset } else { at.max(offset) };
        }
        e.scheduled_at_utc = start.add_ms(at);
        at += i64::from(e.air_length_ms);
        previous = if e.artist.is_empty() {
            e.title.clone()
        } else {
            format!("{} - {}", e.artist, e.title)
        };
    }
    let delta = at - HOUR_MS;
    let last = hour.entries.len().checked_sub(1);
    let measured = || {
        format!(
            "planifié {} · cible 60:00 · écart {}{} · tolérance 30 s",
            length(at),
            if delta >= 0 { "+" } else { "−" },
            length(delta)
        )
    };
    if hour.is_free && delta > 0 {
        // Comme le serveur : au-dela de 60:00, une heure libre passe en entier ; c'est une information, pas un defaut.
        let resume = start.add_ms(at).in_zone(zone).naive().format("%H:%M:%S").to_string();
        let span = chrono::TimeDelta::milliseconds(at);
        add(
            Kind::HourOverrun,
            Severity::Info,
            None,
            free_hour_rules::overrun(span, &resume),
            free_hour_rules::OVERRUN_ADVICE.to_owned(),
            format!(
                "heure libre · planifié {} · cible 60:00 · fin prévue à {resume}",
                free_hour_rules::length(span)
            ),
        );
    } else if delta > TOLERANCE_MS {
        add(
            Kind::HourOverrun,
            if delta > 180_000 { Severity::Warning } else { Severity::Info },
            last,
            format!(
                "L'heure planifiée dépasse 60:00 de {} : le dernier titre sera coupé par le repère de l'heure suivante ou la décalera.",
                length(delta)
            ),
            schedule_conflict_text::default_advice(Kind::HourOverrun, None),
            measured(),
        );
    } else if delta < -TOLERANCE_MS {
        add(
            Kind::HourUnderrun,
            Severity::Error,
            last,
            format!(
                "Il manque {} pour arriver à 60:00 : l'heure suivante partira en avance, ou un silence apparaîtra si un repère attend son heure.",
                length(delta)
            ),
            schedule_conflict_text::default_advice(Kind::HourUnderrun, Some(Severity::Error)),
            measured(),
        );
    }
    hour.conflicts = conflicts;
    hour.planned_ms = at as i32;
    hour.delta_ms = delta as i32;
    hour
}

/// Un titre du pool, chaine a sa place.
pub(super) fn music(id: i64, hour_start: DateTime, p: Title, position: i32, source: Option<&str>, note: Option<String>) -> LogEntryDto {
    let duration = p.seconds * 1000;
    LogEntryDto {
        id,
        hour_start_utc: hour_start,
        position,
        media_item_id: Some(id),
        kind: ItemKind::Music,
        title: p.title.to_owned(),
        artist: p.artist.to_owned(),
        file_path: format!("/m/{}/{}.flac", p.artist, p.title),
        duration_ms: duration,
        cues: CuePointsDto {
            cue_out_ms: Some(duration),
            intro_end_ms: Some(12_000),
            outro_start_ms: Some(duration - 15_000),
            segue_ms: Some(duration - 4_000),
            gain_db: -1.5,
            ..Default::default()
        },
        scheduled_at_utc: hour_start,
        air_length_ms: duration - 4_000,
        source_label: source.map(str::to_owned),
        note,
        ..Default::default()
    }
}

/// Retire une ligne ; si elle portait un repere, la suivante en herite.
pub(super) fn take_line(entries: &mut Vec<LogEntryDto>, index: usize) -> LogEntryDto {
    let gone = entries.remove(index);
    if gone.timing != 0
        && let Some(heir) = entries.get_mut(index).filter(|e| e.timing == 0)
    {
        heir.timing = gone.timing;
        heir.fixed_time_utc = gone.fixed_time_utc;
    }
    gone
}

pub(super) fn line_ms(kind: ItemKind, file: &str, cues: &CuePointsDto, duration_ms: i32) -> i32 {
    air_time::line_ms(kind, Some(file), cues, duration_ms)
}

/// `SecurityElement.Escape`.
fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

impl State {
    /// Compte une edition de plus, a la main.
    pub(super) fn edited(&self, mut hour: LogHourDto) -> LogHourDto {
        hour.is_manually_edited = true;
        hour.version += 1;
        hour.edited_by = owned(&self.options.current_user);
        hour.edited_at_utc = Some(self.now());
        hour
    }

    /// Edition de demonstration, sans nouvelle version.
    fn touched(&self, mut hour: LogHourDto) -> LogHourDto {
        hour.is_manually_edited = true;
        hour.edited_by = owned(DEMO_USER);
        hour.edited_at_utc = Some(self.now());
        hour
    }

    pub(super) fn new_id(&mut self) -> i64 {
        self.next_id += 1;
        self.next_id - 1
    }

    pub(super) fn hour_of(&self, list: i32, hour: DateTime) -> Option<&LogHourDto> {
        if list == LogListDto::MAIN_ID {
            self.hours.get(&hour.ticks())
        } else {
            self.list_hours.get(&(list, hour.ticks()))
        }
    }

    pub(super) fn put(&mut self, list: i32, hour: LogHourDto) {
        let at = hour.hour_start_utc.ticks();
        if list == LogListDto::MAIN_ID {
            self.hours.insert(at, hour);
        } else {
            self.list_hours.insert((list, at), hour);
        }
    }

    pub(super) fn store(&mut self, hour: LogHourDto) -> LogHourDto {
        self.hours.insert(hour.hour_start_utc.ticks(), hour.clone());
        hour
    }

    /// Recalcule l'heure et la garde.
    pub(super) fn store_timed(&mut self, hour: LogHourDto) -> LogHourDto {
        self.store(retime(hour, self.options.time_zone))
    }

    /// Edition enregistree : une heure chargee change de version, la version jouee reste (puce « LOG MODIFIÉ »).
    fn store_edit(&mut self, mut hour: LogHourDto) -> LogHourDto {
        if hour.state == 1 {
            hour.loaded_version.get_or_insert(hour.version);
            hour.version += 1;
        }
        self.store_timed(hour)
    }

    /// Heures de la periode, generees a la premiere lecture : la journee courante et le lendemain (en entier, ses voix se preparent la veille). Au-dela, rien, pour montrer
    /// les heures non generees.
    pub(super) fn hours_in(&mut self, station_id: i32, from: DateTime, to: DateTime) -> Vec<LogHourDto> {
        let now = self.now();
        let today = now.in_zone(self.options.time_zone).date();
        let generated = (now - hours(30))..midnight_utc(today + Days::new(2), self.options.time_zone);
        let mut found = Vec::new();
        for at in slots_of_hours(from, to) {
            if let Some(hour) = self.hours.get(&at.ticks()) {
                found.push(hour.clone());
            } else if generated.contains(&at) {
                let hour = self.draw_hour(station_id, at, self.seed);
                found.push(self.store(hour));
            }
        }
        found
    }

    /// L'heure, generee au besoin.
    pub(super) fn ensured(&mut self, hour_start: DateTime) -> Option<LogHourDto> {
        self.hours_in(1, hour_start, hour_start.add_ms(HOUR_MS)).pop()
    }

    pub(super) fn mark_loaded(&mut self, hour_start: DateTime) {
        self.ensured(hour_start);
        if let Some(hour) = self.hours.get_mut(&hour_start.ticks()) {
            hour.state = 1;
            hour.loaded_version = Some(hour.version);
        }
    }

    /// Ligne de log et son heure. `loaded_edit` : remplacer, retirer, deplacer, qu'un serveur 1.34 accepte sur une heure chargee.
    fn find(&self, entry_id: i64, loaded_edit: bool) -> Result<(LogHourDto, usize)> {
        for hour in self.hours.values() {
            let Some(index) = hour.entries.iter().position(|e| e.id == entry_id) else {
                continue;
            };
            if hour.state == 1 && !(loaded_edit && self.options.edits_loaded) {
                return conflict(format!(
                    "L'heure {} UTC est déjà chargée dans la playlist : modifiez la playlist.",
                    hour.hour_start_utc.naive().format("%H:%M")
                ));
            }
            let entry = &hour.entries[index];
            if entry.screen_list_id.is_some() {
                return conflict(format!(
                    "Cette ligne fait partie de l'écran « {} » intégré à l'heure : modifiez-la dans la liste de l'écran (sélecteur LISTE), l'heure principale suivra.",
                    entry.screen_name.as_deref().unwrap_or_default()
                ));
            }
            return Ok((hour.clone(), index));
        }
        invalid(format!("Ligne de log #{entry_id} inconnue"))
    }

    /// Heure qui accepte un ajout.
    pub(super) fn hour_to_fill(&self, hour_start: DateTime) -> Result<LogHourDto> {
        match self.hours.get(&hour_start.ticks()) {
            Some(h) if h.state == 0 || (h.state == 1 && self.options.edits_loaded) => Ok(h.clone()),
            _ => invalid("Heure non planifiée ou déjà chargée"),
        }
    }

    /// `detail` : la fiche de la mediatheque de demonstration ; sans elle, un titre du pool.
    pub(super) fn insert_entry(
        &mut self,
        hour_start: DateTime,
        position: i32,
        media_id: i64,
        detail: Option<MediaDetailDto>,
    ) -> Result<LogHourDto> {
        let mut hour = self.hour_to_fill(hour_start)?;
        let start = hour.hour_start_utc;
        let at = usize::try_from(position).unwrap_or(0).min(hour.entries.len());
        let Some(d) = detail else {
            let title = POOL[(media_id.unsigned_abs() % POOL.len() as u64) as usize];
            let line = music(self.new_id(), start, title, count(at), Some("manuel"), owned("ajouté à la main"));
            hour.entries.insert(at, line);
            return Ok(self.store_edit(hour));
        };
        if d.is_missing {
            return invalid("Fichier manquant : cet élément ne se programme pas");
        }
        let line = LogEntryDto {
            id: self.new_id(),
            hour_start_utc: start,
            position: count(at),
            media_item_id: Some(d.id),
            kind: d.kind,
            air_length_ms: line_ms(d.kind, &d.file_path, &d.cues, d.duration_ms),
            title: d.title,
            artist: d.artist,
            file_path: d.file_path,
            duration_ms: d.duration_ms,
            cues: d.cues,
            scheduled_at_utc: start,
            source_label: owned("manuel"),
            note: owned("ajouté à la main"),
            ..Default::default()
        };
        hour.entries.insert(at, line);
        // Comme le serveur, l'heure modifiee a la main le dit dans sa ligne d'audit.
        let hour = self.touched(hour);
        Ok(self.store_edit(hour))
    }

    pub(super) fn replace_entry(&mut self, entry_id: i64) -> Result<LogHourDto> {
        let (mut hour, index) = self.find(entry_id, true)?;
        let mut rng = DotnetRandom::new((entry_id as i32).wrapping_mul(31).wrapping_add(5));
        let title = POOL[rng.index(POOL.len())];
        let id = self.new_id();
        let old = &hour.entries[index];
        hour.entries[index] = LogEntryDto {
            timing: old.timing,
            fixed_time_utc: old.fixed_time_utc,
            ..music(
                id,
                hour.hour_start_utc,
                title,
                old.position,
                old.source_label.as_deref(),
                owned("remplacé"),
            )
        };
        Ok(self.store_edit(hour))
    }

    pub(super) fn remove_entry(&mut self, entry_id: i64) -> Result<LogHourDto> {
        let (mut hour, index) = self.find(entry_id, true)?;
        take_line(&mut hour.entries, index);
        Ok(self.store_edit(hour))
    }

    pub(super) fn move_entry(&mut self, entry_id: i64, new_position: i32) -> Result<LogHourDto> {
        let (mut hour, index) = self.find(entry_id, true)?;
        let mut line = take_line(&mut hour.entries, index);
        line.timing = 0;
        if hour.entries.is_empty() || line.fixed_time_utc.is_some() {
            line.fixed_time_utc = None;
        }
        // Comme le serveur 1.34 : jamais au milieu d'un ecran, avant lui en remontant, apres lui en descendant.
        let position = usize::try_from(new_position).unwrap_or(0);
        let at = screen_blocks::snap(&hour.entries, position, |e| e.screen_list_id, position < index);
        hour.entries.insert(at, line);
        Ok(self.store_edit(hour))
    }

    // ------------------------------------------------------------------ voice track libre (complement ADR-0014 du 2026-10-01)

    /// Pose, deplace ou retire la voix posee pendant une ligne : memes refus que le serveur (commande, voice track, decalage hors de l'element).
    pub(super) fn set_overlay(&mut self, entry_id: i64, overlay: Option<&VoiceOverlayDto>) -> Result<LogHourDto> {
        let (mut hour, index) = self.find(entry_id, false)?;
        let line = &mut hour.entries[index];
        line.overlay = match overlay {
            None => None,
            Some(_) if !voice_overlay_rules::can_host(line.kind, Some(&line.file_path)) => {
                return invalid("Cette ligne ne peut pas porter de voix (commande ou voice track).");
            }
            Some(overlay) => {
                let placed = voice_overlay_rules::normalize(overlay);
                let errors = voice_overlay_rules::validate(Some(&placed), line.air_length_ms);
                if !errors.is_empty() {
                    return invalid(errors.join(" "));
                }
                Some(placed)
            }
        };
        let hour = self.touched(hour);
        Ok(self.store(hour))
    }

    /// Ligne voice track deposee, inseree avant (elle reprend l'heure de la ligne) ou apres une ligne (marqueurs revises du precedent).
    pub(super) fn insert_voice_track(
        &mut self,
        anchor_id: i64,
        before: bool,
        track: &VoiceTrackDto,
        previous_cues: Option<&CuePointsDto>,
        duck: Option<&VoiceDuckDto>,
    ) -> Result<LogHourDto> {
        let (mut hour, index) = self.find(anchor_id, false)?;
        let mut line = LogEntryDto {
            id: self.new_id(),
            hour_start_utc: hour.hour_start_utc,
            media_item_id: Some(track.media_item_id),
            kind: ItemKind::Voicetrack,
            title: track.title.clone(),
            artist: voice_track_conventions::ARTIST.to_owned(),
            file_path: track.file_path.clone(),
            duration_ms: track.duration_ms,
            cues: track.cues.clone(),
            scheduled_at_utc: hour.hour_start_utc,
            air_length_ms: line_ms(ItemKind::Voicetrack, &track.file_path, &track.cues, track.duration_ms),
            source_label: owned("VT"),
            note: owned("voice track inséré à la main"),
            duck: duck.cloned(),
            ..Default::default()
        };
        let anchor = &mut hour.entries[index];
        if before {
            if anchor.timing != 0 {
                line.timing = std::mem::take(&mut anchor.timing);
                line.fixed_time_utc = anchor.fixed_time_utc.take();
            }
            hour.entries.insert(index, line);
        } else {
            if let Some(revised) = previous_cues {
                anchor.cues.segue_ms = revised.segue_ms.or(anchor.cues.segue_ms);
                anchor.cues.fade_out_ms = revised.fade_out_ms.or(anchor.cues.fade_out_ms);
                anchor.air_length_ms = line_ms(anchor.kind, &anchor.file_path, &anchor.cues, anchor.duration_ms);
            }
            hour.entries.insert(index + 1, line);
        }
        let hour = self.touched(hour);
        Ok(self.store_timed(hour))
    }

    // ------------------------------------------------------------------ import / export

    pub(super) fn export_hour(&self, station_id: i32, hour_start: DateTime, format: &str, list: i32) -> Result<String> {
        let Some(hour) = self.hour_of(list, hour_start) else {
            return invalid("Heure non générée");
        };
        if text::eq_ignore_case(format, "m3u") {
            let lines = hour
                .entries
                .iter()
                .map(|e| format!("#EXTINF:{},{} - {}\n{}\n", e.duration_ms / 1000, e.artist, e.title, e.file_path));
            return Ok(format!("#EXTM3U\n{}", lines.collect::<String>()));
        }
        let start = hour_start.naive();
        let zulu = if hour_start.kind() == DateTimeKind::Utc { "Z" } else { "" };
        let ticks = hour_start.ticks() % 10_000_000;
        let lines = hour.entries.iter().map(|e| {
            format!(
                "  <Entry kind=\"{}\" title=\"{}\" artist=\"{}\" filePath=\"{}\" durationMs=\"{}\" timing=\"{}\" />\n",
                e.kind,
                escape(&e.title),
                escape(&e.artist),
                escape(&e.file_path),
                e.duration_ms,
                e.timing
            )
        });
        Ok(format!(
            "<LogHour version=\"1\" stationId=\"{station_id}\" hourStartUtc=\"{}.{ticks:07}{zulu}\" logListId=\"{list}\">\n{}</LogHour>\n",
            start.format("%Y-%m-%dT%H:%M:%S"),
            lines.collect::<String>()
        ))
    }

    /// Les lignes importees remplacent l'heure par des titres du pool (le serveur fait la vraie resolution).
    pub(super) fn import_hour(&mut self, station_id: i32, hour_start: DateTime, content: &str, list: i32) -> Result<LogHourDto> {
        let lines = if content.trim_start().starts_with('<') {
            content.matches("<Entry ").count()
        } else {
            content
                .split('\n')
                .filter(|l| !l.is_empty() && !l.starts_with('#') && !l.trim_start().starts_with('<'))
                .count()
        };
        if lines == 0 {
            return invalid("Fichier vide ou non reconnu");
        }
        let entries = (0..lines)
            .map(|i| {
                music(
                    self.new_id(),
                    hour_start,
                    POOL[i % POOL.len()],
                    count(i),
                    Some("import"),
                    owned("importé"),
                )
            })
            .collect();
        let hour = LogHourDto {
            station_id,
            hour_start_utc: hour_start,
            clock_name: owned("import"),
            generated_at_utc: Some(self.now()),
            entries,
            log_list_id: list,
            is_manually_edited: true,
            ..Default::default()
        };
        let hour = retime(hour, self.options.time_zone);
        self.put(list, hour.clone());
        Ok(hour)
    }
}
