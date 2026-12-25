//! Porte de `VoiceTrackScheduleService.cs`.

use std::collections::{HashMap, HashSet};
use std::fmt;

use chrono::{Days, NaiveDate, TimeDelta};
use radio_automation::air_time;
use radio_contracts::{
    CuePointsDto, DateTime, DateTimeKind, VoiceOverlayDto, VoiceTrackContextDto, VoiceTrackScheduleDayDto, VoiceTrackScheduleDto,
    VoiceTrackScheduleHourDto, VoiceTrackScheduleItemDto, VoiceTrackScheduleKind, VoiceTrackScheduleState, voice_slot_rules,
    voice_track_conventions,
};
use radio_server_data::{LogEntryRow, LogHourRow, MediaItem, RadioDb, Station, VoiceOverlayColumns, list, params};

use crate::error::{CoreError, Result};
use crate::grid_time::find_time_zone;
use crate::scheduling::grid_resolver::local_hour_to_utc;
use crate::scheduling::log_generator::{VoiceSlotRevision, row_cues};

/// Voix a preparer d'une station (complement ADR-0014 du 2026-11-02, contrat 1.13) : pour une periode de jours locaux (14 au plus), heure par heure, les emplacements
/// voice track (vides ou remplis), les voix libres deja posees avant / apres une ligne et les voix posees pendant une ligne, avec leur position, leur depart prevu, leur
/// etat, leur auteur, leur duree et le contexte que le poste joue autour de la prise (fin du precedent, debut du suivant). Lecture seule, liste principale seulement ; une
/// heure deja chargee ou commencee est marquee non modifiable. Partage par l'API, l'administration web et la CLI.
#[derive(Clone)]
pub struct VoiceTrackScheduleService {
    db: RadioDb,
}

impl fmt::Debug for VoiceTrackScheduleService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VoiceTrackScheduleService").finish_non_exhaustive()
    }
}

/// Auteur et date d'enregistrement d'une voix.
type Recorded = (String, DateTime);

/// Ce que lit une periode.
struct Reading {
    now: DateTime,
    /// Heures de la periode et une de part et d'autre, dans l'ordre ; leurs lignes aussi.
    hours: Vec<LogHourRow>,
    /// Fil des lignes qui s'entendent, dans l'ordre d'antenne (rang de l'heure, rang de la ligne) : les voisins d'une voix s'y cherchent, a travers les heures contigues.
    audible: Vec<(usize, usize)>,
    /// Auteur et date des voix : ceux du voice track (« VT par … », date d'ajout).
    media: HashMap<i64, Recorded>,
}

impl VoiceTrackScheduleService {
    pub fn new(db: RadioDb) -> Self {
        VoiceTrackScheduleService { db }
    }

    /// Jours locaux `from` a `to` inclus. [`CoreError::Argument`] : periode inversee, plus de 14 jours, station inconnue. `now_utc` : maintenant si `None`.
    pub async fn get(&self, station_id: i32, from: NaiveDate, to: NaiveDate, now_utc: Option<DateTime>) -> Result<VoiceTrackScheduleDto> {
        if to < from {
            return Err(CoreError::argument("La fin de la période précède son début."));
        }
        let days = (to - from).num_days() + 1;
        if days > voice_slot_rules::MAX_DAYS.into() {
            return Err(CoreError::argument(format!(
                "{days} jours demandés : {} au plus par lecture.",
                voice_slot_rules::MAX_DAYS
            )));
        }
        let mut db = self.db.context();
        let station = db.query::<Station>().filter("`Id` = ?", params![station_id]).first().await?;
        let station = station.ok_or_else(|| CoreError::argument(format!("Station #{station_id} inconnue")))?;
        let tz = find_time_zone(Some(&station.time_zone));
        let day_start = |date: NaiveDate| local_hour_to_utc(date, 0, tz);
        // Une heure de part et d'autre de la periode : precedent d'une voix en tete d'heure, suivant d'une voix en fin d'heure.
        let (first, last) = (day_start(from) - TimeDelta::hours(1), day_start(next_day(to)) + TimeDelta::hours(1));
        let of_period = "`StationId` = ? AND `LogListId` = 0 AND `HourStartUtc` >= ? AND `HourStartUtc` < ?";
        let of_period = db.query::<LogHourRow>().filter(of_period, params![station_id, first, last]);
        let mut hours = of_period.order_by("`HourStartUtc`").include().to_list().await?;
        for h in &mut hours {
            h.hour_start_utc = h.hour_start_utc.with_kind(DateTimeKind::Utc);
            h.entries.sort_by_key(|e| e.position);
            for e in &mut h.entries {
                e.scheduled_at_utc = e.scheduled_at_utc.with_kind(DateTimeKind::Utc);
            }
        }

        let audible = |r: &LogEntryRow| !r.is_empty_voice_slot() && !air_time::is_command(r.kind, Some(&r.file_path));
        let audible = hours.iter().enumerate().flat_map(|(h, hour)| {
            let rows = hour.entries.iter().enumerate();
            rows.filter(|(_, r)| audible(r)).map(move |(r, _)| (h, r))
        });
        let audible = audible.collect();
        let rows = hours.iter().flat_map(|h| &h.entries);
        let voices: HashSet<i64> = rows
            .flat_map(|r| {
                let own = r.media_item_id.filter(|_| r.is_voice_slot() || r.is_free_voice());
                [own, r.read_overlay().and_then(|o| o.media_item_id)]
            })
            .flatten()
            .collect();
        let mut media = HashMap::new();
        if !voices.is_empty() {
            let voices = db.query::<MediaItem>().filter("`Id` IN ?", params![list(voices)]);
            for (id, comment, added_at) in voices
                .columns::<(i64, Option<String>, DateTime)>("`Id`, `Comment`, `AddedAt`")
                .await?
            {
                let by = voice_track_conventions::recorded_by_from_comment(comment.as_deref()).to_owned();
                media.insert(id, (by, added_at.with_kind(DateTimeKind::Utc)));
            }
        }
        let reading = Reading {
            now: now_utc.unwrap_or_else(DateTime::utc_now),
            hours,
            audible,
            media,
        };

        let mut day_views = Vec::new();
        for date in from.iter_days().take_while(|d| *d <= to) {
            let (start, end) = (day_start(date), day_start(next_day(date)));
            let of_day = |h: &&usize| (start..end).contains(&reading.hours[**h].hour_start_utc);
            let all: Vec<usize> = (0..reading.hours.len()).collect();
            let of_day: Vec<usize> = all.iter().filter(of_day).copied().collect();
            let mut views: Vec<VoiceTrackScheduleHourDto> = Vec::new();
            for h in &of_day {
                views.extend(reading.hour(*h).map(|view| {
                    let local = view.hour_start_utc.in_zone(tz);
                    VoiceTrackScheduleHourDto {
                        date: local.date(),
                        hour: local.hour() as i32,
                        ..view
                    }
                }));
            }
            day_views.push(VoiceTrackScheduleDayDto {
                date,
                generated_hours: of_day.len() as i32,
                to_record: views.iter().map(|h| h.to_record).sum(),
                recorded: views.iter().map(|h| h.recorded).sum(),
                to_record_ms: views.iter().map(|h| h.to_record_ms).sum(),
                recorded_ms: views.iter().map(|h| h.recorded_ms).sum(),
                hours: views,
            });
        }
        Ok(VoiceTrackScheduleDto {
            station_id,
            station_code: station.code,
            time_zone: tz.name().to_owned(),
            from,
            to,
            generated_at_utc: reading.now,
            to_record: day_views.iter().map(|d| d.to_record).sum(),
            recorded: day_views.iter().map(|d| d.recorded).sum(),
            to_record_ms: day_views.iter().map(|d| d.to_record_ms).sum(),
            recorded_ms: day_views.iter().map(|d| d.recorded_ms).sum(),
            days: day_views,
        })
    }
}

fn next_day(date: NaiveDate) -> NaiveDate {
    date.checked_add_days(Days::new(1)).unwrap_or(date)
}

/// Meme heure, ou heures qui se suivent (une heure absente du log coupe le fil : pas de voisin au-dela).
fn contiguous(first: &LogHourRow, second: &LogHourRow) -> bool {
    first.id == second.id || second.hour_start_utc == first.hour_start_utc + TimeDelta::hours(1)
}

fn offset(hour: &LogHourRow, at_utc: DateTime) -> i32 {
    (at_utc - hour.hour_start_utc)
        .num_milliseconds()
        .clamp(i32::MIN.into(), i32::MAX.into()) as i32
}

impl Reading {
    /// Les voix d'une heure, jour et heure locale a poser par l'appelant ; `None` si elle n'en a pas.
    fn hour(&self, index: usize) -> Option<VoiceTrackScheduleHourDto> {
        let h = &self.hours[index];
        let read_only_reason = if h.state != 0 {
            Some("heure chargée dans la playlist d'antenne")
        } else if h.hour_start_utc + TimeDelta::hours(1) <= self.now {
            Some("heure passée")
        } else if h.hour_start_utc <= self.now {
            Some("heure commencée")
        } else {
            None
        };
        let editable = read_only_reason.is_none();
        let mut items = Vec::new();
        for (row, r) in h.entries.iter().enumerate() {
            if r.is_voice_slot() || r.is_free_voice() {
                items.push(self.voice(index, row, editable));
            }
            if let Some(overlay) = r.read_overlay() {
                items.push(self.overlay(index, row, overlay, editable));
            }
        }
        if items.is_empty() {
            return None;
        }
        let of_state = |state| items.iter().filter(move |i| i.state == state);
        let (to_record, recorded) = (VoiceTrackScheduleState::ToRecord, VoiceTrackScheduleState::Recorded);
        Some(VoiceTrackScheduleHourDto {
            hour_start_utc: h.hour_start_utc,
            state: h.state,
            editable,
            read_only_reason: read_only_reason.map(str::to_owned),
            to_record: of_state(to_record).count() as i32,
            recorded: of_state(recorded).count() as i32,
            to_record_ms: of_state(to_record).map(|i| i.duration_ms).sum(),
            recorded_ms: of_state(recorded).map(|i| i.duration_ms).sum(),
            items,
            ..Default::default()
        })
    }

    fn recorded(&self, id: Option<i64>) -> (Option<String>, Option<DateTime>) {
        id.and_then(|id| self.media.get(&id)).cloned().unzip()
    }

    fn voice(&self, hour: usize, row: usize, editable: bool) -> VoiceTrackScheduleItemDto {
        let (h, r) = (&self.hours[hour], &self.hours[hour].entries[row]);
        let (slot, empty) = (r.is_voice_slot(), r.is_empty_voice_slot());
        let (recorded_by, recorded_at_utc) = self.recorded(r.media_item_id);
        let (mut previous, next) = self.around(hour, row);
        // Precedent revise par la prise de cet emplacement : le poste cale une nouvelle prise sur ses marqueurs d'avant.
        if let (Some(p), Some(revision)) = (&mut previous, VoiceSlotRevision::read(r))
            && revision.entry_id == p.log_entry_id
        {
            p.cues = CuePointsDto {
                segue_ms: revision.segue_ms,
                fade_out_ms: revision.fade_out_ms.or(p.cues.fade_out_ms),
                intro_end_ms: revision.intro_end_ms,
                ..p.cues.clone()
            };
            p.air_length_ms = air_time::line_ms(p.kind, None, &p.cues, p.duration_ms);
        }
        let voice_ms = r.cue_out_ms.unwrap_or(r.duration_ms).saturating_sub(r.cue_in_ms).max(0);
        VoiceTrackScheduleItemDto {
            log_entry_id: r.id,
            kind: if slot {
                VoiceTrackScheduleKind::Slot
            } else {
                VoiceTrackScheduleKind::Free
            },
            state: if empty {
                VoiceTrackScheduleState::ToRecord
            } else {
                VoiceTrackScheduleState::Recorded
            },
            hour_start_utc: h.hour_start_utc,
            position: r.position,
            offset_ms: offset(h, r.scheduled_at_utc),
            scheduled_at_utc: r.scheduled_at_utc,
            label: r.source_label.clone().filter(|_| slot),
            duration_ms: if empty {
                voice_slot_rules::nominal(r.voice_slot_ms)
            } else {
                voice_ms
            },
            nominal_ms: r.voice_slot_ms,
            media_item_id: r.media_item_id,
            title: (!empty).then(|| r.title.clone()),
            recorded_by,
            recorded_at_utc,
            editable,
            previous,
            next,
            ..Default::default()
        }
    }

    fn overlay(&self, hour: usize, row: usize, overlay: VoiceOverlayDto, editable: bool) -> VoiceTrackScheduleItemDto {
        let (h, host) = (&self.hours[hour], &self.hours[hour].entries[row]);
        let (recorded_by, recorded_at_utc) = self.recorded(overlay.media_item_id);
        let (previous, next) = self.around(hour, row);
        let start = host.scheduled_at_utc.add_ms(overlay.offset_ms.into());
        VoiceTrackScheduleItemDto {
            log_entry_id: host.id,
            kind: VoiceTrackScheduleKind::Overlay,
            state: VoiceTrackScheduleState::Recorded,
            hour_start_utc: h.hour_start_utc,
            position: host.position,
            offset_ms: offset(h, start),
            scheduled_at_utc: start,
            duration_ms: overlay.voice_ms(),
            media_item_id: overlay.media_item_id,
            title: Some(overlay.title),
            recorded_by,
            recorded_at_utc,
            editable,
            previous,
            next,
            host: Some(self.context(hour, row)),
            overlay_offset_ms: Some(overlay.offset_ms),
            ..Default::default()
        }
    }

    /// Lignes audibles qui precedent et suivent une ligne, elle-meme exclue.
    fn around(&self, hour: usize, row: usize) -> (Option<VoiceTrackContextDto>, Option<VoiceTrackContextDto>) {
        let next = self.audible.partition_point(|at| *at < (hour, row));
        let previous = next.checked_sub(1).map(|i| self.audible[i]);
        let next = self.audible[next..].iter().copied().find(|at| *at != (hour, row));
        let h = &self.hours[hour];
        let previous = previous.filter(|(other, _)| contiguous(&self.hours[*other], h));
        let next = next.filter(|(other, _)| contiguous(h, &self.hours[*other]));
        (previous.map(|(h, r)| self.context(h, r)), next.map(|(h, r)| self.context(h, r)))
    }

    fn context(&self, hour: usize, row: usize) -> VoiceTrackContextDto {
        let r = &self.hours[hour].entries[row];
        VoiceTrackContextDto {
            log_entry_id: r.id,
            media_item_id: r.media_item_id,
            kind: r.kind,
            title: r.title.clone(),
            artist: r.artist.clone(),
            duration_ms: r.duration_ms,
            cues: row_cues(r),
            air_length_ms: r.air_length_ms,
            scheduled_at_utc: r.scheduled_at_utc,
            hour_start_utc: self.hours[hour].hour_start_utc,
        }
    }
}
