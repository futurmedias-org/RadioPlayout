//! Fonctions pures : enchainements, temps d'antenne, projection, retention, gardes de l'edition, playlist, pose des voix (`PureSections.cs`).

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use radio_audio::AudioFormat;
use radio_automation::backtiming::BacktimingOptions;
use radio_automation::mix_transition::MixTransition;
use radio_automation::playlist_edit_rules::{PlaylistEdit, PlaylistEditContext, PlaylistEditVerdict};
use radio_automation::voice_tracking::*;
use radio_automation::*;
use radio_contracts::{TimeZone, VoiceDuckDto, VoiceOverlayDto};

use crate::common::{ms, sim_t0};
use crate::draws::*;
use crate::lines::{Lines, Rng, bit, join, or_dash};

fn mix_text(m: &MixTransition) -> String {
    let numbers = [
        m.prev_cue_in_ms.to_string(),
        m.prev_cue_out_ms.to_string(),
        m.prev_segue_ms.to_string(),
        m.prev_fade_out_ms.to_string(),
        m.prev_duration_ms.to_string(),
        m.next_cue_in_ms.to_string(),
        or_dash(m.next_cue_out_ms),
        m.next_fade_in_ms.to_string(),
        m.next_duration_ms.to_string(),
        m.overlap_ms().to_string(),
        m.prev_air_length_ms().to_string(),
        bit(m.fade_ends_before_cue_out()).to_string(),
        m.preview_start_ms(MixTransition::PREVIEW_LEAD_MS).to_string(),
    ];
    format!("{} {} {}", numbers.join(","), m.describe(), m.validate().join(" / "))
}

#[test]
fn mix() {
    let mut o = Lines::open("mix");
    let r = &mut Rng::new(11);
    for _ in 0..400 {
        let (d1, d2) = (r.range(0, 60_000), r.range(0, 60_000));
        let prev = cues(r, d1);
        let next = cues(r, d2);
        let mut m = MixTransition::from_cues(&prev, d1, r.range(-10, 35_000), &next, d2);
        o.add(mix_text(&m));
        for _ in 0..3 {
            let (mut op, ms) = (r.below(8), r.range(-5000, 65_000));
            if matches!(op, 0 | 6) && m.prev_cue_in_ms > m.prev_cue_out_ms {
                op = 2;
            }
            m = match op {
                0 => m.with_segue(ms),
                1 => m.with_prev_cue_out(ms),
                2 => m.with_prev_fade_out(ms),
                3 => m.with_prev_fade_end(ms),
                4 => m.with_next_cue_in(ms),
                5 => m.with_next_fade_in(ms),
                6 => m.shift(ms / 10),
                _ => m.with_next_fade_end(ms),
            };
        }
        o.add(mix_text(&m));
        o.add(format!(
            "{} {}",
            cues_text(&m.apply_to_previous(&prev)),
            cues_text(&m.apply_to_next(&next))
        ));
    }
    o.finish();
}

#[test]
fn airtime() {
    let mut o = Lines::open("airtime");
    let r = &mut Rng::new(12);
    for _ in 0..300 {
        let e = entry(r, 1, sim_t0(), EntryStatus::Queued);
        let next = entry(r, 2, sim_t0(), EntryStatus::Queued);
        let (at, len) = (r.range(0, 100_000).into(), r.range(0, 100_000).into());
        let due = if r.one(3) { None } else { Some(r.range(0, 200_000).into()) };
        let start = near(r, sim_t0());
        let path = Some(e.file_path.as_str());
        let fields = [
            air_time::next_start_ms(&e.cues, e.duration_ms).to_string(),
            air_time::line_ms(e.kind, path, &e.cues, e.duration_ms).to_string(),
            air_time::next_start_at_ms(at, len, next.timing, due).to_string(),
            ticks(Some(air_time::next_start_at(start, ms(len), next.timing, next.fixed_time_utc))),
            air_time::effective(&e, start, Some(&next)).ticks().to_string(),
            air_time::effective(&e, start, None).ticks().to_string(),
            e.air_length().ticks().to_string(),
            e.full_length().ticks().to_string(),
            e.anchor_offset().ticks().to_string(),
            ticks(e.hard_start_utc()),
            or_dash(e.intro_ms()),
            bit(e.has_loop()).to_string(),
            bit(e.is_command()).to_string(),
            bit(e.is_stream()).to_string(),
            bit(e.is_hook_placeholder()).to_string(),
            e.hook_count().to_string(),
        ];
        o.add(format!("{} {e}", fields.join(" ")));
    }
    while let Some(line) = o.peek().filter(|l| *l != auto_transport_lock::REFUSAL).map(str::to_owned) {
        let kind = line.split(' ').next().unwrap();
        let blocks = |mode| bit(auto_transport_lock::blocks(mode, Some(kind).filter(|k| *k != "-")));
        let modes = [PlayoutMode::Auto, PlayoutMode::Assist, PlayoutMode::Live];
        o.add(format!("{kind} {}", join(modes.map(blocks), " ")));
    }
    o.add(auto_transport_lock::REFUSAL);
    let paths = [
        "http://a",
        "HTTPS://a",
        "icecast://x",
        "srt://x",
        "rtmp://x",
        "rtsp://x",
        "udp://x",
        "ftp://x",
        "/m/http://",
        "",
        "command:x",
        "hook:3",
        "hook:",
        "hook:x",
        "hook: 4",
        "hook:99",
        "hook:-2",
    ];
    for path in paths {
        let e = PlaylistEntry {
            file_path: path.to_owned(),
            ..Default::default()
        };
        o.add(format!(
            "{path} {} {} {} {}",
            bit(e.is_stream()),
            bit(e.is_command()),
            e.hook_count(),
            e.command_text()
        ));
    }
    o.finish();
}

#[test]
fn backtimings() {
    let mut o = Lines::open("backtiming");
    let r = &mut Rng::new(13);
    for _ in 0..250 {
        let mut lines = list(r, sim_t0());
        let remaining = if r.one(4) { None } else { Some(span(r.range(0, 300_000))) };
        let options = BacktimingOptions {
            gap_tolerance: ms(r.pick(&[0, 1000, 30_000])),
            truncation_tolerance: ms(r.pick(&[0, 500, 10_000])),
            time_zone: if r.one(2) { TimeZone::Europe__Paris } else { TimeZone::UTC },
        };
        let result = backtiming::compute(&mut lines, sim_t0(), remaining, &options);
        o.add(format!(
            "{} {} {}",
            result.offset_from_schedule.ticks(),
            ticks(result.end_of_playlist_utc),
            join(lines.iter().map(|e| ticks(e.scheduled_at_utc)), " ")
        ));
        for c in result.conflicts {
            o.add(format!("  {} {} {} {}", c.kind as i32, c.entry_id, c.amount.ticks(), c.message));
        }
    }
    o.finish();
}

#[test]
fn retentions() {
    let mut o = Lines::open("retention");
    let r = &mut Rng::new(14);
    for _ in 0..150 {
        let now = around(r);
        let zone = r.pick(&ZONES);
        let p = playlist(&list(r, now));
        let max = r.pick(&[0, 1, 2, 40]);
        let hour = playlist_retention::hour_start_utc(now, zone);
        let removed = playlist_retention::apply_now(&p, now, zone, max);
        o.add(format!("{} {removed} {} {}", ticks(Some(hour)), p.version(), states(&p.snapshot())));
    }
    o.finish();
}

fn verdict_text(v: &PlaylistEditVerdict) -> String {
    let text = |t: &Option<String>| or_dash(t.as_deref());
    format!("{} {} {} {}", v.index, text(&v.snapped), text(&v.moved), text(&v.refusal))
}

const EDITS: [PlaylistEdit; 4] = [PlaylistEdit::Remove, PlaylistEdit::Move, PlaylistEdit::MakeNext, PlaylistEdit::Skip];

#[test]
fn edit_rules() {
    let mut o = Lines::open("editrules");
    let r = &mut Rng::new(15);
    for _ in 0..250 {
        let mut lines = list(r, sim_t0());
        // une fois sur deux, les heures sont resserrees autour de maintenant : c'est la que les gardes jouent
        if r.one(2) {
            for e in lines.iter_mut().filter(|e| e.fixed_time_utc.is_some()) {
                e.fixed_time_utc = Some(after(sim_t0(), r.range(-5000, 90_000).into()));
            }
        }
        let p = playlist(&lines);
        let on_air_remaining = if r.one(4) {
            None
        } else {
            let some = r.range(0, 60_000);
            Some(span(r.pick(&[0, some])))
        };
        let ctx = PlaylistEditContext {
            now_utc: sim_t0(),
            on_air_remaining,
            auto_chain: !r.one(3),
            hard_times_fire: !r.one(3),
            is_committed: if r.one(3) { Some(Arc::new(|id| id % 5 == 0)) } else { None },
        };
        let n = lines.len() as i32;
        for _ in 0..6 {
            let id = r.range(1, n + 1);
            let edit = r.pick(&EDITS);
            let to = r.range(-1, n + 1);
            let verdict = playlist_edit_rules::evaluate(&lines, id.into(), edit, &ctx, to);
            o.add(format!("{id} {} {to} {}", edit as i32, verdict_text(&verdict)));
            let insert = playlist_edit_rules::evaluate_insert(&lines, to, &ctx);
            let bound = playlist_edit_rules::bound_insert_refusal(&lines, to, &ctx);
            o.add(format!("{to} {} {}", verdict_text(&insert), or_dash(bound)));
        }
        let target = r.range(1, n + 1);
        let edit = r.pick(&EDITS);
        let verdict = playlist_edit_rules::apply(&p, target.into(), edit, &ctx, r.range(0, n + 1));
        o.add(format!("{} {} {}", verdict_text(&verdict), p.version(), states(&p.snapshot())));
        let slot = r.range(0, n + 1);
        let added = PlaylistEntry {
            id: 100,
            title: "ajout".to_owned(),
            ..Default::default()
        };
        let (verdict, inserted) = playlist_edit_rules::apply_insert(&p, added, |_| slot, &ctx);
        o.add(format!(
            "{} {} {} {}",
            verdict_text(&verdict),
            inserted.id(),
            p.version(),
            states(&p.snapshot())
        ));
    }
    o.finish();
}

fn new_line(r: &mut Rng) -> PlaylistEntry {
    entry(r, 0, sim_t0(), EntryStatus::Queued)
}

fn hour(p: &Playlist, r: &mut Rng, next: bool) -> String {
    let hour = after(sim_t0(), i64::from(r.range(0, 2)) * 3_600_000);
    let lines: Vec<_> = (0..r.below(4)).map(|_| new_line(r)).collect();
    ref_states(&if next {
        p.insert_hour_next(hour, lines)
    } else {
        p.insert_hour(hour, lines)
    })
}

/// L'antenne avance : la ligne en cours est finie, la suivante part.
fn advance(p: &Playlist, r: &mut Rng) {
    let done = done(r);
    p.mutate(|list| {
        for e in list.iter().filter(|e| e.status() == EntryStatus::Playing) {
            e.set_status(done);
        }
        if let Some(first) = list.iter().find(|e| e.is_pending()) {
            first.set_status(EntryStatus::Playing);
        }
    });
}

fn overlay_text(v: &VoiceOverlayDto) -> String {
    let fields = [
        or_dash(v.media_item_id),
        v.file_path.clone(),
        v.title.clone(),
        v.duration_ms.to_string(),
        v.cue_in_ms.to_string(),
        v.cue_out_ms.to_string(),
        v.offset_ms.to_string(),
        format!("{:.3}", v.duck_db),
        v.duck_down_ms.to_string(),
        v.duck_up_ms.to_string(),
        format!("{:.3}", v.gain_db),
    ];
    fields.join(",")
}

#[test]
fn playlists() {
    let mut o = Lines::open("playlist");
    let r = &mut Rng::new(16);
    let yes = |b: bool| if b { "oui" } else { "non" }.to_owned();
    for _ in 0..25 {
        let p = Playlist::new();
        let changed = Arc::new(AtomicUsize::new(0));
        let seen = changed.clone();
        p.changed.subscribe(move |()| {
            seen.fetch_add(1, Ordering::Relaxed);
        });
        for _ in 0..50 {
            let op = r.below(17);
            let id = i64::from(r.range(1, 40));
            let at = r.range(0, 20);
            let index = at as usize;
            let result = match op {
                0 | 1 => p.append(new_line(r)).id().to_string(),
                2 => p.insert(index, new_line(r)).id().to_string(),
                3 => or_dash(p.insert_before(id, new_line(r)).map(|e| e.id())),
                4 => hour(&p, r, false),
                5 => hour(&p, r, true),
                6 => yes(p.remove(id)),
                7 | 8 => yes(p.move_to(id, index)),
                9 => or_dash(p.recycle(id).map(|e| e.id())),
                10 => {
                    let cues = cues(r, 100_000);
                    yes(p.update_cues(id, &cues, r.one(2).then_some(at * 100)))
                }
                11 => {
                    let voice = (!r.one(3)).then(|| VoiceOverlayDto {
                        media_item_id: None,
                        file_path: "/v.wav".to_owned(),
                        title: "voix".to_owned(),
                        duration_ms: 5000,
                        cue_in_ms: 100,
                        cue_out_ms: 4000,
                        offset_ms: r.range(-10, 50_000),
                        duck_db: f64::from(r.range(-300, 10)) / 4.0,
                        duck_down_ms: r.range(-10, 9000),
                        duck_up_ms: 300,
                        gain_db: 1.5,
                    });
                    yes(p.set_overlay(id, voice.as_ref()))
                }
                12 => yes(p.make_next(id)),
                13 if r.one(4) => p.clear_pending().to_string(),
                13 => p.remove_pending(|e| e.id() % 4 == 0).to_string(),
                14 => p.remove_played(|e| e.id() % 3 == 0).to_string(),
                15 => {
                    let two = [new_line(r), new_line(r)];
                    ref_states(&p.append_range(two))
                }
                _ => {
                    advance(&p, r);
                    "avance".to_owned()
                }
            };
            o.add(format!(
                "{op} {id} {at} -> {result} | {} {} | {}",
                p.version(),
                changed.load(Ordering::Relaxed),
                states(&p.snapshot())
            ));
        }
        for e in p.snapshot() {
            o.add(format!("  {}|{}", entry_text(&e), or_dash(e.overlay.as_ref().map(overlay_text))));
        }
    }
    o.finish();
}

fn timeline(r: &mut Rng, recording_duration_ms: i32) -> VoiceTrackTimeline {
    VoiceTrackTimeline {
        previous_position_at_record_start_ms: if r.one(4) { None } else { Some(r.range(0, 200_000)) },
        next_start_offset_in_recording_ms: if r.one(4) { None } else { Some(r.range(-100, 60_000)) },
        recording_duration_ms,
    }
}

fn plan_text(plan: &VoiceTrackPlanResult, prev: Option<&PlaylistEntry>) -> String {
    let (min, max) = voice_track_planner::next_start_range(plan);
    let before = voice_track_planner::previous_position_range(plan, prev);
    format!(
        "{} {} {min} {max} {} {}",
        entry_text(&plan.voice_track),
        or_dash(plan.previous_cues.as_ref().map(cues_text)),
        or_dash(before.map(|(min, max)| format!("{min} {max}"))),
        plan.warnings.join(" / ")
    )
}

#[test]
fn voice() {
    let mut o = Lines::open("voice");
    let r = &mut Rng::new(17);
    for _ in 0..120 {
        let mut a = entry(r, 1, sim_t0(), EntryStatus::Queued);
        let b = entry(r, 2, sim_t0(), EntryStatus::Queued);
        let with_prev = !r.one(4);
        let with_next = !with_prev || !r.one(4);
        let prev = with_prev.then(|| a.clone());
        let next = with_next.then(|| b.clone());
        let (prev, next) = (prev.as_ref(), next.as_ref());
        let durations = [r.range(0, 700), r.range(0, 90_000)];
        let duration_ms = r.pick(&durations);
        let recording = RecordingResult {
            file_path: "/v/prise.wav".to_owned(),
            duration_ms,
            leading_silence_ms: r.range(-10, 9000),
            trailing_silence_ms: r.range(-10, 3000),
            peak_dbfs: -6.0,
            format: AudioFormat::STUDIO48,
        };
        let options = VoiceTrackOptions {
            preroll_ms: r.range(0, 9000),
            headroom_ms: r.range(-10, 500),
            tail_ms: r.range(-10, 500),
            long_track_warning_ms: r.pick(&[45_000, 1000]),
            previous_fade_out_ms: r.range(-10, 5000),
        };
        let plan = voice_track_planner::build(prev, next, &recording, timeline(r, duration_ms), &options).unwrap();
        o.add(plan_text(&plan, prev));
        let plan = voice_track_planner::revise(&plan, prev, next, timeline(r, duration_ms), &options).unwrap();
        let gain = f64::from(r.range(-100, 100)) / 4.0;
        let duck = (!r.one(3)).then(|| VoiceDuckDto {
            duck_db: f64::from(r.range(-300, 10)) / 4.0,
            down_ms: r.range(-10, 9000),
            up_ms: r.range(-10, 9000),
        });
        let plan = voice_track_planner::with_sound(&plan, gain, duck.as_ref());
        o.add(plan_text(&plan, prev));
        let duck = plan.voice_track.duck.as_ref();
        let duck = duck.map(|k| format!("{:.3} {} {}", k.duck_db, k.down_ms, k.up_ms));
        o.add(format!("  {}", or_dash(duck)));

        let sound = VoiceOverlaySound {
            duck_db: f64::from(r.range(-300, 10)) / 4.0,
            duck_down_ms: r.range(-10, 9000),
            duck_up_ms: r.range(-10, 9000),
            gain_db: f64::from(r.range(-100, 100)) / 4.0,
        };
        let over = if r.one(3) {
            let offset = r.range(-100, 300_000);
            let long = "é".repeat(200);
            let title = r.pick(&[None, Some(""), Some(" Météo "), Some(long.as_str())]);
            voice_overlay_planner::from_file(&a, "/v/import.wav", duration_ms, offset, &sound, title).unwrap()
        } else {
            let position = if r.one(3) { None } else { Some(r.range(0, 300_000)) };
            voice_overlay_planner::build(&a, &recording, position, r.range(0, 100_000), &sound, &options)
        };
        o.add(format!("  {} {}", overlay_text(&over.overlay), over.warnings.join(" / ")));
        let over = voice_overlay_planner::revise(&over, &a, r.range(-100, 300_000));
        let (min, max) = voice_overlay_planner::offset_range(&a);
        o.add(format!(
            "  {} {} {min} {max} {}",
            overlay_text(&over.overlay),
            over.warnings.join(" / "),
            voice_overlay_planner::overflow_ms(&over.overlay, &a)
        ));

        a.status = r.pick(&[EntryStatus::Queued, EntryStatus::Loaded, EntryStatus::Playing]);
        let p = playlist(&[a, b]);
        let placed = if r.one(2) {
            insert_voice_track(&p, 1, &plan)
        } else {
            insert_voice_track_before(&p, r.range(1, 3).into(), &plan)
        };
        o.add(format!("  {}", placed.map_or_else(|e| e.to_string(), |e| e.id().to_string())));
        for e in p.snapshot() {
            o.add(format!("    {}", entry_text(&e)));
        }
    }
    o.finish();
}
