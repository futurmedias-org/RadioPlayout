//! Lignes de playlist tirees au sort et leur ecriture en texte (`Common.cs` de l'outil). L'ordre des tirages fait partie de la reference.

use radio_audio::TimeSpan;
use radio_automation::*;
use radio_contracts::{CuePointsDto, DateTime, ItemKind, TimeZone};

use crate::common::{ms, sim_t0};
use crate::lines::{Rng, join, or_dash};

const TITLES: [&str; 5] = ["Été indien", "Titre 🎵 long", "A", "« Citation »", "News 12h"];

pub const ZONES: [TimeZone; 5] = [
    TimeZone::Europe__Paris,
    TimeZone::America__New_York,
    TimeZone::Australia__Lord_Howe,
    TimeZone::Asia__Kolkata,
    TimeZone::UTC,
];

pub fn after(t: DateTime, millis: i64) -> DateTime {
    t.plus(ms(millis))
}

pub fn near(r: &mut Rng, now: DateTime) -> DateTime {
    after(now, r.range(-900_000, 5_400_000).into())
}

pub fn cues(r: &mut Rng, dur: i32) -> CuePointsDto {
    CuePointsDto {
        cue_in_ms: if r.one(3) { r.range(0, 3000) } else { 0 },
        cue_out_ms: r.maybe(2, dur / 2, dur + 1000),
        intro_end_ms: r.maybe(3, 0, 20_000),
        outro_start_ms: r.maybe(4, 0, dur + 1),
        segue_ms: r.maybe(2, dur / 2, dur + 500),
        fade_in_ms: r.maybe(5, -5, 40_000),
        fade_out_ms: r.maybe(4, -5, 40_000),
        gain_db: r.range(-40, 40) as f32 / 4.0,
        loop_in_ms: r.maybe(5, 0, 2000),
        loop_out_ms: r.maybe(5, 0, 8000),
        anchor_ms: r.maybe(5, 0, 4000),
        ..Default::default()
    }
}

pub fn kind(r: &mut Rng) -> ItemKind {
    use ItemKind::*;
    r.pick(&[Music, Music, Music, Music, Jingle, Ad, News, Voicetrack, Bed, Command, Stream, Hook])
}

const STATUSES: [EntryStatus; 6] = [
    EntryStatus::Queued,
    EntryStatus::Loaded,
    EntryStatus::Playing,
    EntryStatus::Played,
    EntryStatus::Skipped,
    EntryStatus::Error,
];

pub fn status(r: &mut Rng) -> EntryStatus {
    r.pick(&STATUSES)
}

pub fn done(r: &mut Rng) -> EntryStatus {
    r.pick(&[EntryStatus::Played, EntryStatus::Played, EntryStatus::Skipped, EntryStatus::Error])
}

pub fn entry(r: &mut Rng, id: i64, now: DateTime, status: EntryStatus) -> PlaylistEntry {
    use EntryTiming::*;
    let kind = kind(r);
    let n = r.below(1000);
    let title = format!("{} {n}", r.pick(&TITLES));
    let duration_ms = if r.one(12) { 0 } else { r.range(300, 400_000) };
    let file_path = match kind {
        ItemKind::Command => "command:PlayNext".to_owned(),
        ItemKind::Hook => format!("hook:{}", r.range(0, 12)),
        ItemKind::Stream => format!("http://flux/{n}"),
        _ => format!("/m/{n}.wav"),
    };
    let cues = cues(r, duration_ms);
    let timing = r.pick(&[Normal, Normal, Normal, Normal, Normal, Hard, Hard, Soft]);
    let due = r.one(if timing == Normal { 20 } else { 1 }).then(|| near(r, now));
    let forgotten = timing != Normal && r.one(15);
    PlaylistEntry {
        id,
        kind,
        title,
        artist: "artiste".to_owned(),
        file_path,
        duration_ms,
        cues,
        timing,
        fixed_time_utc: due.filter(|_| !forgotten),
        fade_out_ms: r.range(0, 4) * 1000,
        status,
        origin: r.pick(&[EntryOrigin::Other, EntryOrigin::Log, EntryOrigin::Manual, EntryOrigin::Filler]),
        log_hour_utc: r.one(2).then(|| after(sim_t0(), i64::from(r.range(-1, 2)) * 3_600_000)),
        screen: r.one(4).then(|| r.pick(&["Écran pub H15", "Écran pub H45"]).to_owned()),
        scheduled_at_utc: r.one(2).then(|| near(r, now)),
        started_at_utc: r.one(3).then(|| near(r, now)),
        ended_at_utc: r.one(3).then(|| near(r, now)),
        note: r.one(4).then(|| r.pick(&["log", "", "à la main"]).to_owned()),
        ..Default::default()
    }
}

/// Une playlist : lignes passees, parfois une a l'antenne, lignes a venir ; une fois sur six, des etats en desordre.
pub fn list(r: &mut Rng, now: DateTime) -> Vec<PlaylistEntry> {
    let mut list = Vec::new();
    let messy = r.one(6);
    let (passed, pending) = (r.below(4), r.below(9));
    let playing = !r.one(3);
    let next = |list: &[PlaylistEntry]| list.len() as i64 + 1;
    for _ in 0..passed {
        let status = done(r);
        list.push(entry(r, next(&list), now, status));
    }
    if playing {
        list.push(entry(r, next(&list), now, EntryStatus::Playing));
    }
    for i in 0..pending {
        let status = if messy {
            status(r)
        } else if i == 0 && r.one(2) {
            EntryStatus::Loaded
        } else {
            EntryStatus::Queued
        };
        list.push(entry(r, next(&list), now, status));
    }
    list
}

pub fn playlist(lines: &[PlaylistEntry]) -> Playlist {
    let p = Playlist::new();
    p.mutate(|list| list.extend(lines.iter().cloned().map(EntryRef::new)));
    p
}

/// Un instant proche d'un changement d'heure (Europe, Etats-Unis, Lord Howe), ou au milieu de l'annee.
pub fn around(r: &mut Rng) -> DateTime {
    let at = r.pick(&[
        DateTime::utc(2026, 3, 29, 1, 0, 0),
        DateTime::utc(2026, 10, 25, 1, 0, 0),
        DateTime::utc(2026, 3, 8, 7, 0, 0),
        DateTime::utc(2026, 11, 1, 6, 0, 0),
        DateTime::utc(2026, 10, 3, 15, 30, 0),
        DateTime::utc(2026, 4, 4, 15, 0, 0),
        sim_t0(),
    ]);
    after(at, i64::from(r.range(-100_000, 40_000)) * 1000)
}

pub fn ticks(t: Option<DateTime>) -> String {
    or_dash(t.map(|t| t.ticks()))
}

pub fn cues_text(c: &CuePointsDto) -> String {
    let fields = [
        Some(c.cue_in_ms),
        c.cue_out_ms,
        c.intro_end_ms,
        c.outro_start_ms,
        c.segue_ms,
        c.fade_in_ms,
        c.fade_out_ms,
        Some((c.gain_db * 100.0) as i32),
        c.loop_in_ms,
        c.loop_out_ms,
        c.anchor_ms,
    ];
    join(fields.map(or_dash), ",")
}

pub fn entry_text(e: &PlaylistEntry) -> String {
    let fields = [
        e.id.to_string(),
        e.kind.value().to_string(),
        e.title.clone(),
        e.file_path.clone(),
        e.duration_ms.to_string(),
        cues_text(&e.cues),
        e.timing.value().to_string(),
        ticks(e.fixed_time_utc),
        e.fade_out_ms.to_string(),
        e.status.value().to_string(),
        e.origin.value().to_string(),
        ticks(e.log_hour_utc),
        or_dash(e.screen.as_deref()),
        ticks(e.scheduled_at_utc),
        ticks(e.started_at_utc),
        ticks(e.ended_at_utc),
        or_dash(e.note.as_deref()),
    ];
    fields.join("|")
}

pub fn states(list: &[PlaylistEntry]) -> String {
    join(list.iter().map(|e| format!("{}:{}", e.id, e.status.value())), " ")
}

pub fn ref_states(list: &[EntryRef]) -> String {
    states(&list.iter().map(EntryRef::snapshot).collect::<Vec<_>>())
}

pub fn span(millis: i32) -> TimeSpan {
    ms(millis.into())
}
