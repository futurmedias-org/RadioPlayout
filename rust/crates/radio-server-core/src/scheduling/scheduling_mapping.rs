//! Porte de `SchedulingMapping.cs` : conversions entites <-> DTO du contrat et lignes de log.

use radio_automation::{EntryOrigin, EntryTiming, PlaylistEntry};
use radio_contracts::{
    ClockDto, ClockSlotBranchDto, ClockSlotDto, ClockSlotKind, DateTime, LogEntryDto, LogHourDto, LogListDto, MusicTemplateDto,
    MusicTemplateSlotDto, PickSourceDto, ScheduleConflictDto, clock_conditions, json, text,
};
use radio_server_data::{
    Clock, ClockSlot, ClockSlotBranch, LogEntryRow, LogHourRow, MusicTemplate, MusicTemplateSlot, PickSource, VoiceOverlayColumns,
};

use super::log_generator::{PlannedEntry, VoiceSlotRevision, row_cues};

fn sorted<T, K: Ord>(items: &[T], key: impl Fn(&T) -> K) -> Vec<&T> {
    let mut items: Vec<&T> = items.iter().collect();
    items.sort_by_key(|i| key(i));
    items
}

pub fn clock_dto(c: &Clock) -> ClockDto {
    ClockDto {
        id: c.id,
        station_id: c.station_id,
        code: c.code.clone(),
        name: c.name.clone(),
        color: c.color.clone(),
        notes: c.notes.clone(),
        slots: sorted(&c.slots, |s| s.position).into_iter().map(clock_slot_dto).collect(),
        log_list_id: c.log_list_id,
    }
}

/// Un creneau d'horloge. Les cas ([`ClockSlotDto::branches`]) ne sont rendus que pour un creneau Condition, dans l'ordre de leur position : `None` pour les autres
/// natures (comme avant le contrat 1.30).
pub fn clock_slot_dto(s: &ClockSlot) -> ClockSlotDto {
    ClockSlotDto {
        id: s.id,
        position: s.position,
        kind: s.kind,
        label: s.label.clone(),
        offset_ms: s.offset_ms,
        timing: s.timing,
        media_item_id: s.media_item_id,
        music_template_id: s.music_template_id,
        source: s.source.to_dto(),
        fill_until_ms: s.fill_until_ms,
        max_items: s.max_items,
        block: s.block,
        log_list_id: s.log_list_id,
        duration_ms: s.duration_ms,
        branches: (s.kind == ClockSlotKind::Condition).then(|| sorted(&s.branches, |b| b.position).into_iter().map(branch_dto).collect()),
    }
}

/// Un cas d'un creneau Condition, tel qu'il est en base (une source sans aucun critere se rend `None`).
pub fn branch_dto(b: &ClockSlotBranch) -> ClockSlotBranchDto {
    ClockSlotBranchDto {
        days_mask: b.days_mask,
        from_minute: b.from_minute,
        to_minute: b.to_minute,
        kind: b.kind,
        media_item_id: b.media_item_id,
        source: (!b.source.is_empty()).then(|| b.source.to_dto()),
        label: b.label.clone(),
    }
}

/// Les creneaux d'une horloge recue, dans l'ordre, numerotes et ramenes a leur forme enregistree.
pub fn clock_slots(d: &ClockDto) -> Vec<ClockSlot> {
    let slot = |(position, s): (usize, &ClockSlotDto)| {
        let placed = ClockSlot {
            position: position as i32,
            kind: s.kind,
            label: s.label.clone(),
            offset_ms: s.offset_ms,
            timing: s.timing,
            block: 1,
            ..ClockSlot::default()
        };
        if s.kind == ClockSlotKind::Condition {
            // Creneau Condition (complement ADR-0011 du 2026-11-11) : il garde sa place, son heure et son libelle ; son contenu est dans ses cas, sous leur forme
            // enregistree (« Sinon » ajoute s'il manque). Ses autres champs sont vides : un controle de reference ne doit rien y trouver.
            let branch = |(position, b): (usize, ClockSlotBranchDto)| ClockSlotBranch {
                position: position as i32,
                label: b.label,
                days_mask: b.days_mask,
                from_minute: b.from_minute,
                to_minute: b.to_minute,
                kind: b.kind,
                media_item_id: b.media_item_id,
                source: b.source.into(),
                ..ClockSlotBranch::default()
            };
            return ClockSlot {
                branches: clock_conditions::normalize(s.branches.as_deref())
                    .into_iter()
                    .enumerate()
                    .map(branch)
                    .collect(),
                ..placed
            };
        }
        ClockSlot {
            media_item_id: s.media_item_id,
            music_template_id: s.music_template_id,
            source: source(&s.source),
            fill_until_ms: s.fill_until_ms,
            max_items: s.max_items,
            block: s.block.max(1),
            log_list_id: s.log_list_id.filter(|_| s.kind == ClockSlotKind::ListInsert),
            duration_ms: s.duration_ms.filter(|_| s.kind == ClockSlotKind::VoiceTrack),
            ..placed
        }
    };
    sorted(&d.slots, |s| s.position).into_iter().enumerate().map(slot).collect()
}

fn source(dto: &PickSourceDto) -> PickSource {
    Some(dto.clone()).into()
}

pub fn music_template_dto(t: &MusicTemplate) -> MusicTemplateDto {
    let slot = |s: &MusicTemplateSlot| MusicTemplateSlotDto {
        id: s.id,
        position: s.position,
        label: s.label.clone(),
        source: s.source.to_dto(),
        block: s.block,
    };
    MusicTemplateDto {
        id: t.id,
        station_id: t.station_id,
        code: t.code.clone(),
        name: t.name.clone(),
        notes: t.notes.clone(),
        slots: sorted(&t.slots, |s| (s.block, s.position)).into_iter().map(slot).collect(),
        delete_blockers: None,
    }
}

/// Les creneaux d'une sequence recue, dans l'ordre des blocs puis des positions.
pub fn music_template_slots(d: &MusicTemplateDto) -> Vec<MusicTemplateSlot> {
    let slot = |(position, s): (usize, &MusicTemplateSlotDto)| MusicTemplateSlot {
        position: position as i32,
        label: s.label.clone(),
        source: source(&s.source),
        block: s.block.max(1),
        ..MusicTemplateSlot::default()
    };
    sorted(&d.slots, |s| (s.block, s.position))
        .into_iter()
        .enumerate()
        .map(slot)
        .collect()
}

pub fn conflicts_to_json(conflicts: &[ScheduleConflictDto]) -> String {
    json::STORED.to_string(conflicts).expect("conflits en JSON")
}

/// Colonne vide ou illisible : aucun conflit.
pub fn conflicts_from_json(text: &str) -> Vec<ScheduleConflictDto> {
    if text::is_blank(Some(text)) {
        return Vec::new();
    }
    json::STORED.from_str::<Option<Vec<_>>>(text).ok().flatten().unwrap_or_default()
}

pub fn to_row(e: &PlannedEntry, station_id: i32, hour_id: i64, position: i32) -> LogEntryRow {
    let mut row = LogEntryRow {
        station_id,
        log_hour_id: hour_id,
        ..LogEntryRow::default()
    };
    apply_to_row(&mut row, e, position);
    row
}

pub fn apply_to_row(r: &mut LogEntryRow, e: &PlannedEntry, position: i32) {
    r.position = position;
    r.media_item_id = e.media_item_id;
    r.kind = e.kind;
    r.title.clone_from(&e.title);
    r.artist.clone_from(&e.artist);
    r.file_path.clone_from(&e.file_path);
    r.duration_ms = e.duration_ms;
    r.cue_in_ms = e.cues.cue_in_ms;
    r.cue_out_ms = e.cues.cue_out_ms;
    r.segue_ms = e.cues.segue_ms;
    r.intro_end_ms = e.cues.intro_end_ms;
    r.outro_start_ms = e.cues.outro_start_ms;
    r.fade_out_ms = e.fade_out_ms;
    r.gain_db = e.cues.gain_db;
    r.timing = e.timing.value();
    r.fixed_time_utc = e.fixed_time_utc;
    r.scheduled_at_utc = e.scheduled_at_utc;
    r.air_length_ms = e.air_length_ms;
    r.clock_slot_id = e.clock_slot_id;
    r.source_label.clone_from(&e.source_label);
    r.note.clone_from(&e.note);
    r.screen_list_id = e.screen_list_id;
    r.screen_name.clone_from(&e.screen_name);
    r.write_overlay(e.overlay.as_ref());
    r.write_duck(e.duck.as_ref());
    r.voice_slot_ms = e.voice_slot_ms;
    VoiceSlotRevision::write(r, e.voice_slot_revision.as_ref().filter(|_| e.voice_slot_ms.is_some()));
}

pub fn log_entry_dto(r: &LogEntryRow, hour_start_utc: DateTime) -> LogEntryDto {
    LogEntryDto {
        id: r.id,
        hour_start_utc,
        position: r.position,
        media_item_id: r.media_item_id,
        kind: r.kind,
        title: r.title.clone(),
        artist: r.artist.clone(),
        file_path: r.file_path.clone(),
        duration_ms: r.duration_ms,
        cues: row_cues(r),
        timing: r.timing,
        fixed_time_utc: r.fixed_time_utc,
        scheduled_at_utc: r.scheduled_at_utc,
        air_length_ms: r.air_length_ms,
        source_label: r.source_label.clone(),
        note: r.note.clone(),
        state: r.state,
        screen_list_id: r.screen_list_id,
        screen_name: r.screen_name.clone(),
        overlay: r.read_overlay(),
        duck: r.read_duck(),
        voice_slot_ms: r.voice_slot_ms,
    }
}

pub fn log_hour_dto(h: &LogHourRow) -> LogHourDto {
    LogHourDto {
        entries: sorted(&h.entries, |e| e.position)
            .into_iter()
            .map(|e| log_entry_dto(e, h.hour_start_utc))
            .collect(),
        ..log_hour_header_dto(h)
    }
}

/// L'heure sans ses lignes.
pub fn log_hour_header_dto(h: &LogHourRow) -> LogHourDto {
    LogHourDto {
        station_id: h.station_id,
        hour_start_utc: h.hour_start_utc,
        clock_id: h.clock_id,
        clock_name: h.clock_name.clone(),
        generated_at_utc: Some(h.generated_at_utc),
        planned_ms: h.planned_ms,
        delta_ms: h.delta_ms,
        state: h.state,
        entries: Vec::new(),
        conflicts: conflicts_from_json(&h.conflicts_json),
        log_list_id: h.log_list_id,
        is_manually_edited: h.is_manually_edited,
        music_template_name: h.music_template_name.clone(),
        version: h.version,
        edited_by: h.edited_by.clone(),
        edited_from: h.edited_from.clone(),
        edited_at_utc: h.edited_at_utc,
        screens_ms: h.screens_ms,
        is_free: h.is_free,
        loaded_version: h.loaded_version.filter(|_| h.state == 1 && h.log_list_id == LogListDto::MAIN_ID),
    }
}

/// Ligne de playlist a partir d'une ligne de log (insertion d'une liste separee par son evenement : timing fixe par l'action).
pub fn to_playlist_entry(r: &LogEntryRow) -> PlaylistEntry {
    PlaylistEntry {
        media_item_id: r.media_item_id,
        kind: r.kind,
        title: r.title.clone(),
        artist: r.artist.clone(),
        file_path: r.file_path.clone(),
        duration_ms: r.duration_ms,
        cues: row_cues(r),
        timing: EntryTiming::from_value(r.timing),
        fixed_time_utc: r.fixed_time_utc,
        fade_out_ms: r.fade_out_ms,
        note: r.source_label.clone(),
        screen: r.screen_name.clone(),
        scheduled_at_utc: Some(r.scheduled_at_utc),
        overlay: r.read_overlay(),
        duck: r.read_duck(), // la voix posee et la baisse sous un VT partent a l'antenne avec la ligne
        ..PlaylistEntry::default()
    }
}

/// Ligne de playlist a partir d'une ligne de l'heure de log principale `hour_start_utc` (chargeur d'antenne) : marquee « log » avec son heure (insertion a sa place,
/// restes sautes a l'heure fixe suivante). Un repere souple au debut de l'heure (horloges importees de mAirList : StartOfHour Timing="Soft") devient une heure fixe
/// dans la playlist : le top part a 00:00 pile au lieu d'attendre la fin du titre en cours (complement ADR-0011 du 2026-09-27). De meme, la premiere ligne d'une heure
/// sans repere de debut (horloge dont le repere « Start de l'heure » a ete retire) part a 00:00 en heure fixe : une heure commence toujours a son top, meme apres un
/// redemarrage (complement du 2026-09-30). Les horloges et le log en base ne changent pas ; les reperes souples en cours d'heure gardent leur sens (jamais avant leur
/// heure, apres le titre en cours).
///
/// `id` : identifiant deja pris a la playlist ([`Playlist::new_id`](radio_automation::Playlist::new_id)) quand la ligne y entre sans passer par ses insertions
/// (« Régénérer la suite ») ; 0 = attribue a l'insertion.
pub fn to_hour_playlist_entry(r: &LogEntryRow, hour_start_utc: DateTime, id: i64) -> PlaylistEntry {
    let mut e = PlaylistEntry {
        id,
        origin: EntryOrigin::Log,
        log_hour_utc: Some(hour_start_utc),
        ..to_playlist_entry(r)
    };
    if e.timing == EntryTiming::Soft && e.fixed_time_utc == Some(hour_start_utc) {
        e.timing = EntryTiming::Hard;
    } else if r.position == 0 && e.timing == EntryTiming::Normal {
        e.timing = EntryTiming::Hard;
        e.fixed_time_utc = Some(hour_start_utc);
    }
    e
}
