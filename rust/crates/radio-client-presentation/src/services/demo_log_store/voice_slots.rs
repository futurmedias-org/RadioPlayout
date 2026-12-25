//! Voix preparees a l'avance (contrat 1.13) : liste des voix d'une periode, emplacement rempli puis vide.

use chrono::{Days, NaiveDate};
use radio_client_core::Result;
use radio_contracts::{
    CuePointsDto, DateTime, ItemKind, LogEntryDto, LogHourDto, TimeZone, VoiceSlotFillRequest, VoiceTrackContextDto, VoiceTrackDto,
    VoiceTrackScheduleDayDto, VoiceTrackScheduleDto, VoiceTrackScheduleHourDto, VoiceTrackScheduleItemDto, VoiceTrackScheduleKind,
    VoiceTrackScheduleState, voice_slot_rules, voice_track_conventions,
};

use super::hours::{line_ms, midnight_utc};
use super::{DemoVoice, State, conflict, invalid};
use crate::support::{count, days, hours, ms_between, owned};

/// Marqueurs d'un emplacement a enregistrer.
pub(super) fn empty_cues(ms: i32) -> CuePointsDto {
    CuePointsDto {
        cue_out_ms: Some(ms),
        segue_ms: Some(ms),
        fade_out_ms: Some(0),
        ..Default::default()
    }
}

pub(super) fn recorded_note(at: DateTime, zone: TimeZone) -> String {
    format!("voice track enregistré le {}", at.in_zone(zone).naive().format("%d/%m à %H:%M"))
}

fn audible(e: &LogEntryDto) -> bool {
    e.kind != ItemKind::Command && !e.is_empty_voice_slot() && e.state != 3
}

fn context(e: &LogEntryDto) -> VoiceTrackContextDto {
    VoiceTrackContextDto {
        log_entry_id: e.id,
        media_item_id: e.media_item_id,
        kind: e.kind,
        title: e.title.clone(),
        artist: e.artist.clone(),
        duration_ms: e.duration_ms,
        cues: e.cues.clone(),
        air_length_ms: e.air_length_ms,
        scheduled_at_utc: e.scheduled_at_utc,
        hour_start_utc: e.hour_start_utc,
    }
}

fn ordered(hour: &LogHourDto) -> Vec<LogEntryDto> {
    let mut lines = hour.entries.clone();
    lines.sort_by_key(|e| e.position);
    lines
}

/// Voix a enregistrer et enregistrees, puis leurs durees.
fn totals<'a>(items: impl IntoIterator<Item = &'a VoiceTrackScheduleItemDto>) -> [i32; 4] {
    items.into_iter().fold([0; 4], |mut sums, item| {
        let i = usize::from(item.state == VoiceTrackScheduleState::Recorded);
        sums[i] += 1;
        sums[i + 2] = sums[i + 2].wrapping_add(item.duration_ms);
        sums
    })
}

impl State {
    /// Voix a preparer, comme le serveur : jours locaux, heures qui portent une voix (emplacements, voix libres, voix posees), precedent et suivant qui s'entendent a travers
    /// les heures contigues (pour le precedent d'un emplacement rempli, ses marqueurs d'avant la prise), heures chargees, commencees ou passees non modifiables, totaux.
    pub(super) fn voice_schedule(&mut self, station_id: i32, from: NaiveDate, days_count: i32) -> Result<VoiceTrackScheduleDto> {
        if !(1..=voice_slot_rules::MAX_DAYS).contains(&days_count) {
            return invalid(format!("période invalide : de 1 à {} jours", voice_slot_rules::MAX_DAYS));
        }
        let zone = self.options.time_zone;
        let now = DateTime::utc_now();
        let day = |n: i32| from.checked_add_days(Days::new(n.unsigned_abs().into())).unwrap_or(NaiveDate::MAX);
        let mut result = Vec::new();
        for date in (0..days_count).map(day) {
            let next = date.succ_opt().unwrap_or(NaiveDate::MAX);
            let hours = self.hours_in(station_id, midnight_utc(date, zone), midnight_utc(next, zone));
            let voiced: Vec<_> = hours.iter().filter_map(|h| self.voices_of(h, now)).collect();
            let [to_record, recorded, to_record_ms, recorded_ms] = totals(voiced.iter().flat_map(|h| &h.items));
            result.push(VoiceTrackScheduleDayDto {
                date,
                generated_hours: count(hours.len()),
                to_record,
                recorded,
                to_record_ms,
                recorded_ms,
                hours: voiced,
            });
        }
        let [to_record, recorded, to_record_ms, recorded_ms] = totals(
            result
                .iter()
                .flat_map(|d| &d.hours)
                .flat_map(|h: &VoiceTrackScheduleHourDto| &h.items),
        );
        Ok(VoiceTrackScheduleDto {
            station_id,
            station_code: "DEMO".to_owned(),
            time_zone: zone.name().to_owned(),
            from,
            to: day(days_count - 1),
            generated_at_utc: now,
            to_record,
            recorded,
            to_record_ms,
            recorded_ms,
            days: result,
        })
    }

    /// Les voix de l'heure ; `None` si elle n'en porte aucune.
    fn voices_of(&self, hour: &LogHourDto, now: DateTime) -> Option<VoiceTrackScheduleHourDto> {
        let lines = ordered(hour);
        let start = hour.hour_start_utc;
        let editable = hour.state == 0 && start > now;
        let reason = if hour.state != 0 {
            Some("heure chargée dans la playlist d'antenne")
        } else if start + hours(1) <= now {
            Some("heure passée")
        } else if start <= now {
            Some("heure commencée")
        } else {
            None
        };
        let mut items = Vec::new();
        for (i, e) in lines.iter().enumerate() {
            let voice = self.voices.get(&e.id);
            let item = |previous: Option<VoiceTrackContextDto>| VoiceTrackScheduleItemDto {
                log_entry_id: e.id,
                state: VoiceTrackScheduleState::Recorded,
                hour_start_utc: start,
                position: e.position,
                offset_ms: ms_between(e.scheduled_at_utc, start) as i32,
                scheduled_at_utc: e.scheduled_at_utc,
                duration_ms: e.air_length_ms,
                media_item_id: e.media_item_id,
                title: Some(e.title.clone()),
                recorded_by: voice.map(|v| v.recorded_by.clone()),
                recorded_at_utc: voice.map(|v| v.recorded_at_utc),
                editable,
                previous,
                next: self.next_audible(hour, &lines, i),
                ..Default::default()
            };
            if e.is_voice_slot() {
                let empty = e.is_empty_voice_slot();
                let mut previous = self.previous_audible(hour, &lines, i);
                if let (false, Some(p), Some((id, cues))) = (empty, &mut previous, self.revisions.get(&e.id))
                    && *id == p.log_entry_id
                {
                    p.cues = cues.clone();
                }
                let slot = VoiceTrackScheduleItemDto {
                    kind: VoiceTrackScheduleKind::Slot,
                    label: e.source_label.clone(),
                    nominal_ms: e.voice_slot_ms,
                    ..item(previous)
                };
                items.push(if empty {
                    let duration_ms = voice_slot_rules::nominal(e.voice_slot_ms);
                    VoiceTrackScheduleItemDto {
                        state: VoiceTrackScheduleState::ToRecord,
                        duration_ms,
                        title: None,
                        ..slot
                    }
                } else {
                    slot
                });
            } else if e.kind == ItemKind::Voicetrack {
                let mut free = item(self.previous_audible(hour, &lines, i));
                free.kind = VoiceTrackScheduleKind::Free;
                free.recorded_by.get_or_insert_with(|| self.options.current_user.clone());
                items.push(free);
            }
            if let Some(o) = &e.overlay {
                let midnight = DateTime::from_ticks(now.ticks() - now.time_of_day_ticks(), now.kind());
                let base = item(self.previous_audible(hour, &lines, i));
                items.push(VoiceTrackScheduleItemDto {
                    kind: VoiceTrackScheduleKind::Overlay,
                    offset_ms: base.offset_ms.wrapping_add(o.offset_ms),
                    scheduled_at_utc: e.scheduled_at_utc.add_ms(i64::from(o.offset_ms)),
                    duration_ms: o.voice_ms(),
                    media_item_id: o.media_item_id,
                    title: Some(o.title.clone()),
                    recorded_by: owned("julie"),
                    recorded_at_utc: Some(midnight - days(1) + hours(16)),
                    host: Some(context(e)),
                    overlay_offset_ms: Some(o.offset_ms),
                    ..base
                });
            }
        }
        if items.is_empty() {
            return None;
        }
        let local = start.in_zone(self.options.time_zone);
        let [to_record, recorded, to_record_ms, recorded_ms] = totals(&items);
        Some(VoiceTrackScheduleHourDto {
            hour_start_utc: start,
            date: local.date(),
            hour: local.hour() as i32,
            state: hour.state,
            editable,
            read_only_reason: reason.map(str::to_owned),
            to_record,
            recorded,
            to_record_ms,
            recorded_ms,
            items,
        })
    }

    /// Ligne qui s'entend avant la ligne `index`, a travers les heures contigues.
    fn previous_audible(&self, hour: &LogHourDto, lines: &[LogEntryDto], index: usize) -> Option<VoiceTrackContextDto> {
        lines[..index].iter().rfind(|e| audible(e)).map(context).or_else(|| {
            let before = self.hours.get(&(hour.hour_start_utc - hours(1)).ticks())?;
            ordered(before).iter().rfind(|e| audible(e)).map(context)
        })
    }

    fn next_audible(&self, hour: &LogHourDto, lines: &[LogEntryDto], index: usize) -> Option<VoiceTrackContextDto> {
        lines[index + 1..].iter().find(|e| audible(e)).map(context).or_else(|| {
            let after = self.hours.get(&(hour.hour_start_utc + hours(1)).ticks())?;
            ordered(after).iter().find(|e| audible(e)).map(context)
        })
    }

    /// L'heure de l'emplacement, ou le refus du serveur : pas un emplacement, heure chargee, commencee ou passee.
    pub(super) fn find_slot(&self, entry_id: i64) -> Result<&LogHourDto> {
        let found = self
            .hours
            .values()
            .find_map(|h| h.entries.iter().find(|e| e.id == entry_id).map(|e| (h, e)));
        let Some((hour, e)) = found else {
            return invalid(format!("Ligne de log #{entry_id} inconnue"));
        };
        if !e.is_voice_slot() {
            return invalid(format!(
                "La ligne #{entry_id} (« {} ») n'est pas un emplacement voice track : posez une voix libre avant, après ou pendant elle.",
                e.title
            ));
        }
        let local = hour.hour_start_utc.in_zone(self.options.time_zone).naive().format("%d/%m %H:%M");
        if hour.state != 0 {
            return conflict(format!(
                "L'heure de {local} est déjà chargée dans la playlist d'antenne : sa voix ne se prépare plus ici (posez-la dans la playlist)."
            ));
        }
        if hour.hour_start_utc <= DateTime::utc_now() {
            return conflict(format!("L'heure de {local} est commencée ou passée : sa voix ne se prépare plus."));
        }
        Ok(hour)
    }

    /// Remplit un emplacement avec un voice track deja depose : reprise depuis les marqueurs d'avant la prise, revision du precedent qui s'entend dans l'heure, auteur et
    /// date retenus.
    pub(super) fn fill_voice_slot(
        &mut self,
        slot_id: i64,
        request: &VoiceSlotFillRequest,
        voice: Option<VoiceTrackDto>,
    ) -> Result<LogHourDto> {
        let (hour, mut entries, index) = self.slot_lines(slot_id)?;
        self.restore_previous(&mut entries, slot_id);
        let (before, rest) = entries.split_at_mut(index);
        let slot = &mut rest[0];
        let duration = voice
            .as_ref()
            .map_or_else(|| voice_slot_rules::nominal(slot.voice_slot_ms), |v| v.duration_ms);
        let voice = voice.unwrap_or_else(|| VoiceTrackDto {
            cues: CuePointsDto {
                fade_out_ms: Some(1000),
                ..empty_cues(duration)
            },
            ..Default::default()
        });
        if let Some(wanted) = &request.previous_cues
            && let Some(p) = before.iter_mut().rfind(|e| audible(e))
        {
            self.revisions.insert(slot_id, (p.id, p.cues.clone()));
            p.cues.segue_ms = wanted.segue_ms.or(p.cues.segue_ms);
            p.cues.fade_out_ms = wanted.fade_out_ms.or(p.cues.fade_out_ms);
            if let (Some(intro), Some(segue)) = (p.cues.intro_end_ms, p.cues.segue_ms) {
                p.cues.intro_end_ms = Some(intro.min(segue));
            }
            p.air_length_ms = line_ms(p.kind, &p.file_path, &p.cues, p.duration_ms);
        }
        let at = DateTime::utc_now();
        slot.media_item_id = Some(request.media_item_id);
        slot.kind = ItemKind::Voicetrack;
        slot.title = if voice.title.is_empty() {
            "Voice track".to_owned()
        } else {
            voice.title
        };
        slot.artist = voice_track_conventions::ARTIST.to_owned();
        slot.air_length_ms = line_ms(ItemKind::Voicetrack, &voice.file_path, &voice.cues, duration);
        slot.file_path = voice.file_path;
        slot.duration_ms = duration;
        slot.cues = voice.cues;
        slot.duck = request.duck.clone();
        slot.overlay = None;
        slot.note = Some(recorded_note(at, self.options.time_zone));
        let user = self.options.current_user.clone();
        self.voices.insert(
            slot_id,
            DemoVoice {
                recorded_by: user.clone(),
                recorded_at_utc: at,
            },
        );
        Ok(self.store_timed(LogHourDto {
            entries,
            edited_by: Some(user),
            edited_at_utc: Some(at),
            ..hour
        }))
    }

    /// Vide un emplacement : il redevient « à enregistrer », le precedent retrouve ses marqueurs d'avant la prise.
    pub(super) fn clear_voice_slot(&mut self, slot_id: i64) -> Result<LogHourDto> {
        let (hour, mut entries, index) = self.slot_lines(slot_id)?;
        if entries[index].is_empty_voice_slot() {
            return Ok(hour);
        }
        self.restore_previous(&mut entries, slot_id);
        let slot = &mut entries[index];
        let ms = voice_slot_rules::nominal(slot.voice_slot_ms);
        slot.media_item_id = None;
        slot.kind = ItemKind::Voicetrack;
        slot.title = voice_slot_rules::title(slot.source_label.as_deref()).to_owned();
        slot.artist = voice_track_conventions::ARTIST.to_owned();
        slot.file_path = String::new();
        slot.duration_ms = ms;
        slot.cues = empty_cues(ms);
        slot.air_length_ms = ms;
        slot.duck = None;
        slot.overlay = None;
        slot.note = owned(voice_slot_rules::PENDING_NOTE);
        self.voices.remove(&slot_id);
        let edited_by = Some(self.options.current_user.clone());
        Ok(self.store_timed(LogHourDto {
            entries,
            edited_by,
            edited_at_utc: Some(DateTime::utc_now()),
            ..hour
        }))
    }

    /// L'heure d'un emplacement modifiable, ses lignes dans l'ordre et sa place.
    fn slot_lines(&self, slot_id: i64) -> Result<(LogHourDto, Vec<LogEntryDto>, usize)> {
        let hour = self.find_slot(slot_id)?;
        let entries = ordered(hour);
        let index = entries.iter().position(|e| e.id == slot_id).unwrap_or_default();
        Ok((hour.clone(), entries, index))
    }

    /// Le precedent revise par cet emplacement retrouve ses marqueurs d'avant la prise.
    fn restore_previous(&mut self, entries: &mut [LogEntryDto], slot_id: i64) {
        let Some((id, cues)) = self.revisions.remove(&slot_id) else {
            return;
        };
        if let Some(p) = entries.iter_mut().find(|e| e.id == id) {
            p.air_length_ms = line_ms(p.kind, &p.file_path, &cues, p.duration_ms);
            p.cues = cues;
        }
    }
}
