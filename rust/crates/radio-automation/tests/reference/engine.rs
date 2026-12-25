//! Decisions du moteur d'antenne, tour par tour sur l'horloge manuelle d'`OverlaySimulation` : playlists et gestes tires au sort (`EngineSections.cs`). Aucune ligne « extraits à
//! venir », ni tapis en boucle avec une reprise, ni manque de donnees : la version Rust y corrige le C#.

use std::sync::{Arc, Mutex};

use radio_audio::TimeSpan;
use radio_automation::playlist_edit_rules::{self, PlaylistEdit};
use radio_automation::*;
use radio_contracts::{CuePointsDto, DateTime, ItemKind, TimeZone, VoiceDuckDto, VoiceOverlayDto};

use crate::common::{OverlaySimulation, ms, options, sim_t0, sleep_ms};
use crate::draws::{after, cues_text, span, states};
use crate::lines::{Lines, Rng, bit, join, or_dash};

type Log = Arc<Mutex<Vec<String>>>;

fn millis(t: TimeSpan) -> String {
    format!("@{:.1}", t.total_milliseconds())
}

fn at(t: Option<DateTime>) -> String {
    or_dash(t.map(|t| millis(t.since(sim_t0()))))
}

struct Air {
    sim: OverlaySimulation,
    start: DateTime,
    log: Log,
    commands: Arc<Mutex<Vec<String>>>,
    commands_before: usize,
    current: Option<i64>,
    states: String,
}

impl Air {
    fn new(log: &Log, playlist: Arc<Playlist>, start: DateTime, mode: PlayoutMode, options: AutomationOptions) -> Self {
        let commands_before = commands_played(&playlist);
        let sim = OverlaySimulation::on(playlist, start, mode, options);
        let commands = Arc::new(Mutex::new(Vec::new()));
        let ran = commands.clone();
        sim.engine.set_command_runner(Some(Arc::new(move |text: &str| {
            ran.lock().unwrap().push(text.to_owned());
            Ok(())
        })));
        observe(&sim.engine, log);
        Air {
            sim,
            start,
            log: log.clone(),
            commands,
            commands_before,
            current: None,
            states: String::new(),
        }
    }

    fn say(&self, line: String) {
        self.log.lock().unwrap().push(line);
    }

    fn now(&self) -> DateTime {
        self.start.plus(self.sim.elapsed())
    }

    fn run(&mut self, steps: i32, mut before: impl FnMut(&OverlaySimulation, i32)) {
        for step in 0..steps {
            self.sim.run_from(self.start, ms(20), |sim| before(sim, step));
            self.trace(step);
        }
    }

    fn trace(&mut self, step: i32) {
        let engine = &self.sim.engine;
        let (current, snapshot) = (engine.current_id(), self.sim.playlist.snapshot());
        let states = states(&snapshot);
        if current != self.current || states != self.states {
            self.say(format!(" {step} antenne={} {states}", or_dash(current)));
            (self.current, self.states) = (current, states);
        }
        if step % 50 != 49 {
            return;
        }
        let engine = &self.sim.engine;
        let ctx = engine.edit_context();
        let committed = snapshot.iter().map(|e| e.id).filter(|id| engine.is_committed(*id));
        let level = self.sim.output[self.sim.output.len() - 80];
        self.say(format!(
            " {step} niveau ~{level:.5} position {} reste {} suite {} {}{} pause={} engagees={}",
            millis(engine.current_position()),
            millis(engine.current_remaining()),
            or_dash(ctx.on_air_remaining.map(millis)),
            bit(ctx.auto_chain),
            bit(ctx.hard_times_fire),
            bit(engine.is_paused()),
            join(committed, ",")
        ));
        let timing = engine.last_backtiming();
        let conflicts = timing.conflicts.iter().map(|c| format!("{}:{}", c.kind as i32, c.entry_id));
        self.say(format!(
            "   decalage {} fin {} {}",
            millis(timing.offset_from_schedule),
            at(timing.end_of_playlist_utc),
            join(conflicts, " ")
        ));
    }

    /// Etat final des lignes et commandes executees (sur un autre thread : triees).
    fn finish(&self) {
        let expected = commands_played(&self.sim.playlist) - self.commands_before;
        for _ in 0..100 {
            if self.commands.lock().unwrap().len() >= expected {
                break;
            }
            sleep_ms(10);
        }
        let mut commands = self.commands.lock().unwrap().clone();
        commands.sort();
        self.say(format!(" commandes {}", commands.join(" / ")));
        for e in self.sim.playlist.snapshot() {
            self.say(format!(
                " {} {} depart={} fin={} ancre={} arret={} {} {} {}",
                e.id,
                e.status.value(),
                at(e.started_at_utc),
                at(e.ended_at_utc),
                at(e.air_anchor_utc),
                at(e.air_stopped_at_utc),
                or_dash(e.note.as_deref()),
                cues_text(&e.cues),
                e.fade_out_ms
            ));
        }
    }
}

fn commands_played(playlist: &Playlist) -> usize {
    let played = |e: &PlaylistEntry| e.is_command() && e.status == EntryStatus::Played;
    playlist.snapshot().iter().filter(|e| played(e)).count()
}

fn observe(engine: &AutomationEngine, log: &Log) {
    let into = log.clone();
    engine.entry_event().subscribe(move |e: &EntryEvent| {
        into.lock().unwrap().push(format!(
            "  {:?} {} {} {} depart={} etat={} {} / {}",
            e.kind,
            e.entry.id,
            at(Some(e.at_utc)),
            millis(e.played),
            at(e.entry.started_at_utc),
            e.entry.status.value(),
            or_dash(e.note.as_deref()),
            or_dash(e.entry.note.as_deref())
        ));
    });
    let into = log.clone();
    engine.overlay_event().subscribe(move |e: &OverlayEvent| {
        into.lock().unwrap().push(format!(
            "  voix {:?} {} {} {} {}",
            e.kind,
            e.host.id,
            at(Some(e.at_utc)),
            at(e.started_at_utc),
            millis(e.played)
        ));
    });
    let into = log.clone();
    engine.incident().subscribe(move |i: &AutomationIncident| {
        into.lock().unwrap().push(format!(
            "  incident {} {} {} {}",
            i.kind,
            or_dash(i.entry_id),
            at(Some(i.at_utc)),
            i.message
        ));
    });
    let into = log.clone();
    engine
        .mode_changed()
        .subscribe(move |m: &PlayoutMode| into.lock().unwrap().push(format!("  mode {m}")));
}

/// `faulty` : une ligne au plus finit en erreur au chargement, deux fichiers illisibles charges ensemble echouent dans un ordre quelconque.
fn item(r: &mut Rng, n: i32, loops: bool, faulty: &mut bool) -> PlaylistEntry {
    use EntryOrigin::{Log, Manual, Other};
    use EntryTiming::{Hard, Normal, Soft};
    use ItemKind::*;
    let ms = r.range(3, 60) * 100;
    let mut file_path = format!("const:0.{}:{}", r.range(1, 5), ms * 8);
    let kind = r.pick(&[Music, Music, Music, Music, Music, Jingle, Voicetrack, Bed, Command, Stream]);
    if r.one(9) && !*faulty {
        file_path = r.pick(&["bad", "absent"]).to_owned();
        *faulty = true;
    }
    if kind == Command {
        return PlaylistEntry::command_entry(&format!("Log message=c{n}"), Some(&format!("commande {n}")));
    }
    let cue_in_ms = if r.one(4) { r.range(1, 5) * 20 } else { 0 };
    let cue_out_ms = if r.one(3) { Some(ms) } else { r.one(4).then_some(ms - 100) };
    let before = if r.one(2) { r.range(1, 6) * 50 } else { 0 };
    let segue_ms = (before > 0 && ms - before > cue_in_ms).then_some(ms - before);
    let fade_out_ms = r.pick(&[0, 100, 300, 3000]);
    let anchor_ms = r.one(6).then_some(cue_in_ms + 60);
    let looped = kind == Bed && r.one(2) && ms > 900 && loops;
    let timing = r.pick(&[Normal, Normal, Normal, Normal, Hard, Soft]);
    let fixed_time_utc = (timing != Normal).then(|| after(sim_t0(), i64::from(r.range(1, 200)) * 100));
    let origin = r.pick(&[Log, Log, Manual, Other]);
    let overlay = (r.one(4) && matches!(kind, Music | Bed) && ms > 1500).then(|| voice(r, ms));
    let duck = (kind == Voicetrack && r.one(2)).then(|| VoiceDuckDto {
        duck_db: f64::from(-r.range(1, 5) * 6),
        down_ms: r.range(0, 3) * 100,
        up_ms: r.range(0, 3) * 100,
    });
    PlaylistEntry {
        kind,
        title: format!("n{n}"),
        artist: "test".to_owned(),
        file_path,
        duration_ms: ms,
        cues: CuePointsDto {
            cue_in_ms,
            cue_out_ms,
            segue_ms,
            loop_in_ms: looped.then_some(200),
            loop_out_ms: looped.then_some(800),
            anchor_ms,
            ..Default::default()
        },
        fade_out_ms,
        timing,
        fixed_time_utc,
        origin,
        overlay,
        duck,
        ..Default::default()
    }
}

fn voice(r: &mut Rng, host_ms: i32) -> VoiceOverlayDto {
    let ms = r.range(2, 10) * 100;
    VoiceOverlayDto {
        media_item_id: None,
        file_path: format!("const:0.25:{}", ms * 8),
        title: "voix".to_owned(),
        duration_ms: ms,
        cue_in_ms: 0,
        cue_out_ms: ms,
        offset_ms: r.range(0, host_ms / 100) * 100,
        duck_db: f64::from(-r.range(0, 3) * 6),
        duck_down_ms: r.range(0, 3) * 100,
        duck_up_ms: r.range(0, 3) * 100,
        gain_db: 0.0,
    }
}

fn draw_options(r: &mut Rng) -> AutomationOptions {
    let players = r.range(2, 4) as usize;
    AutomationOptions {
        hard_fade: span(r.pick(&[0, 200, 1500])),
        hard_times_fire_in_assist: !r.one(3),
        hard_preload: TimeSpan::from_secs(r.pick(&[2, 30])),
        time_zone: TimeZone::Europe__Paris,
        ..options(players)
    }
}

fn fill(r: &mut Rng, loops: bool) -> Arc<Playlist> {
    let playlist = Arc::new(Playlist::new());
    let mut faulty = false;
    for n in 1..=r.range(3, 9) {
        playlist.append(item(r, n, loops, &mut faulty));
    }
    playlist
}

/// Un geste d'operateur au hasard, une fois sur `one_in`.
fn gesture(log: &Log, r: &mut Rng, sim: &OverlaySimulation, step: i32, one_in: i32, loops: bool) {
    if !r.one(one_in) {
        return;
    }
    let engine = &sim.engine;
    let mut op = r.below(20);
    if op == 11 && loops {
        op = 0;
    }
    let on_air = if r.one(2) { engine.current_id() } else { None };
    let id = on_air.unwrap_or_else(|| r.range(1, 10).into());
    let or_ok = |result: Result<(), String>| result.err().unwrap_or("ok".to_owned());
    let mut answer = String::new();
    match op {
        0 | 1 => engine.play_next(),
        2 => engine.fade_current((!r.one(2)).then(|| ms(400))),
        3 => engine.stop_all(),
        4 => engine.stop_entry(id),
        5 => engine.fade_entry(id, (!r.one(2)).then(|| ms(300))),
        6 | 7 => engine.pause(),
        8 | 9 => engine.resume_paused(),
        10 => engine.skip_next(),
        11 => {
            let fade_in = (!r.one(2)).then(|| ms(200));
            engine.resume_at_current_time(fade_in, r.one(2));
        }
        12 => engine.set_mode(r.pick(&[PlayoutMode::Auto, PlayoutMode::Assist, PlayoutMode::Live])),
        13 => engine.set_gain(id, r.range(0, 6) as f32 / 4.0),
        14 => {
            let voice = (!r.one(4)).then(|| voice(r, 3000));
            answer = or_ok(engine.update_overlay(id, voice.as_ref()));
        }
        15 => {
            let ms = r.range(3, 60) * 100;
            let cues = CuePointsDto {
                segue_ms: (!r.one(3)).then_some(ms),
                ..Default::default()
            };
            answer = or_ok(engine.update_cues(id, &cues, (!r.one(2)).then_some(200)));
        }
        16 | 17 => {
            let edit = r.pick(&[PlaylistEdit::Remove, PlaylistEdit::Move, PlaylistEdit::MakeNext]);
            let to = r.below(10);
            let verdict = playlist_edit_rules::apply(&sim.playlist, id, edit, &engine.edit_context(), to);
            answer = verdict.refusal.unwrap_or("ok".to_owned());
        }
        _ => {
            let entry = item(r, 100 + step, false, &mut true);
            let to = r.below(8);
            let (verdict, line) = playlist_edit_rules::apply_insert(&sim.playlist, entry, |_| to, &engine.edit_context());
            answer = format!("{} {} {}", line.id(), verdict.index, or_dash(verdict.moved));
        }
    }
    log.lock().unwrap().push(format!(" {step} geste {op} {id} {answer}"));
}

fn compare(name: &'static str, log: &Log) {
    let mut o = Lines::open(name);
    for line in log.lock().unwrap().drain(..) {
        o.add(line);
    }
    o.finish();
}

#[test]
fn on_air() {
    use PlayoutMode::{Assist, Auto, Live};
    let log = Log::default();
    for seed in 1..=90 {
        let r = &mut Rng::new(seed * 7919);
        let loops = r.one(2);
        let playlist = fill(r, loops);
        let mode = r.pick(&[Auto, Auto, Auto, Assist, Live]);
        let one_in = r.pick(&[40, 120, 100_000]);
        log.lock().unwrap().push(format!("scenario {seed} {mode}"));
        let mut air = Air::new(&log, playlist, sim_t0(), mode, draw_options(r));
        if r.one(3) && !loops {
            air.sim.engine.resume_at_current_time(None, false);
        } else {
            air.sim.engine.play_next();
        }
        air.run(1100, |sim, step| gesture(&log, r, sim, step, one_in, loops));
        air.finish();
    }
    compare("engine", &log);
}

#[test]
fn restart() {
    let log = Log::default();
    for seed in 1..=80 {
        let r = &mut Rng::new(seed * 104_729);
        let playlist = fill(r, false);
        let options = draw_options(r);
        let (clean, secours, alive) = (!r.one(3), r.one(2), r.one(2));
        let (before, downtime) = (r.range(20, 500), r.pick(&[200, 1500, 4000, 9000, 70_000]));
        log.lock().unwrap().push(format!(
            "scenario {seed} {} secours={} {before} {downtime}",
            if clean { "arret" } else { "coupure" },
            bit(secours)
        ));
        let mut air = Air::new(&log, playlist.clone(), sim_t0(), PlayoutMode::Auto, options.clone());
        air.sim.engine.play_next();
        air.run(before, |_, _| {});
        let stopped = air.now();
        if clean {
            air.sim.clock.set(stopped);
            air.sim.engine.stop();
        }
        let mut saved = playlist.snapshot();
        drop(air);
        for e in saved.iter_mut().filter(|e| e.status == EntryStatus::Loaded) {
            e.status = EntryStatus::Queued;
        }
        let reloaded = Arc::new(crate::draws::playlist(&saved));
        let mut back = Air::new(&log, reloaded, after(stopped, downtime), PlayoutMode::Auto, options);
        let last_alive = alive.then_some(stopped);
        back.sim.engine.resume_after_restart(last_alive, None, secours);
        back.run(700, |_, _| {});
        back.finish();
    }
    compare("restart", &log);
}
