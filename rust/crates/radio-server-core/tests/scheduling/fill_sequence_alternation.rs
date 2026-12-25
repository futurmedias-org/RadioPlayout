//! Fin de remplissage et alternance de la sequence (complement ADR-0011 du 2026-11-17) : une sequence qui alterne musique et jingle de flux (pop, jingle, rock, jingle,
//! electro, jingle) garde son alternance jusqu'au bout de chaque bloc. Pres de la fin, le generateur ajustait l'heure en prenant « la source du tour puis les autres
//! sources du bloc » : un titre d'une autre source musicale prenait la place du jingle prevu, et deux titres se suivaient (constat : bloc fini par pop puis rock, ou pop,
//! electro, pop). Une sequence sans habillage et un remplissage a source unique tirent exactement comme avant (empreinte epinglee, calculee sur le code d'avant).

use std::collections::HashMap;
use std::fmt::{Display, Write as _};
use std::sync::Arc;

use chrono::TimeDelta;
use radio_automation::{EntryRef, EntryTiming};
use radio_contracts::{CuePointsDto, DateTime, ItemKind, ScheduleConflictKind};
use radio_server_core::scheduling::DotnetRandom;
use radio_server_core::scheduling::catalog::Candidate;
use radio_server_core::scheduling::log_generator::{
    FILL_LATE_MS, GenerationContext, HourPlan, HourRequest, LogGenerator, PlannedEntry, STAND_IN_NOTE,
};
use radio_server_core::scheduling::screen_reservation::{ScreenBreak, ScreenHour};
use radio_server_data::{Clock, ClockSlot, MusicTemplate, MusicTemplateSlot};

use super::air::AirSimulation;
use super::data::*;
use super::scenario::{clock_by_name, h0, make, scenario_context, screen_lines, screen_slot, template_fill, to_playlist};

const POP: i32 = 1;
const ROCK: i32 = 2;
const ELECTRO: i32 = 3;
const MIXED: i32 = 4;
const FLUX: i32 = 10;
const TOPS: i32 = 11;
const VOICE: i32 = 13;
const PUB15: i32 = 21;
const PUB45: i32 = 22;
const PUB00: i32 = 23;

const SEEDS: [i32; 5] = [11, 23, 37, 53, 71];
const HOURS: usize = 48;

fn hour(h: usize) -> DateTime {
    h0() + TimeDelta::hours(h as i64)
}

// ------------------------------------------------------------------ station

struct Station {
    rng: DotnetRandom,
    list: Vec<Candidate>,
}

impl Station {
    fn next(&mut self, max: usize) -> i32 {
        self.rng.next(max) as i32
    }

    fn songs(&mut self, count: usize, category: i32) {
        for _ in 0..count {
            let ms = 150_000 + self.next(150_000);
            let profile = self.next(100);
            let mut cues = CuePointsDto::default();
            let cue_out = ms - self.next(2_000);
            if profile < 50 {
                cues.cue_in_ms = self.next(800);
                cues.cue_out_ms = Some(cue_out);
                cues.segue_ms = Some(cue_out - 3_000 - self.next(6_000));
                cues.fade_out_ms = Some(2_000 + self.next(4_000));
            } else if profile < 80 {
                cues.cue_out_ms = Some(ms - self.next(3_000));
            }
            let id = self.list.len() as i64 + 1;
            let artist = format!("Artiste {:02}", id % 89);
            self.list
                .push(make(id, ItemKind::Music, category, &artist, format!("Titre {id:04}"), ms, cues));
        }
    }

    /// Elements courts de `from` a `from + spread` ms, un sur deux avec un segue en fin.
    fn shorts(&mut self, count: usize, kind: ItemKind, category: i32, name: &str, (from, spread): (i32, usize)) {
        for i in 1..=count {
            let ms = from + self.next(spread);
            let segue = if self.next(2) == 0 { Some(ms - 300 - self.next(600)) } else { None };
            let cues = CuePointsDto {
                cue_out_ms: Some(ms),
                segue_ms: segue,
                fade_out_ms: segue.map(|_| 300),
                ..Default::default()
            };
            let id = self.list.len() as i64 + 1;
            self.list.push(make(id, kind, category, "", format!("{name} {i}"), ms, cues));
        }
    }
}

/// Trois categories musicales de 2:30 a 5:00 (marqueurs varies), un jingle de flux de 13 elements de 2 a 4 s, des tops.
fn library(extras: bool) -> Vec<Candidate> {
    let mut station = Station {
        rng: DotnetRandom::new(3),
        list: Vec::new(),
    };
    for category in [POP, ROCK, ELECTRO] {
        station.songs(150, category);
    }
    station.shorts(13, ItemKind::Jingle, FLUX, "Jingle flux", (2_000, 2_000));
    station.shorts(6, ItemKind::Id, TOPS, "Top", (4_000, 4_000));
    if extras {
        // Chroniques (voice tracks de 1 a 3 min) et source mixte (3 titres et 12 jingles de 2 a 8 s), tirees apres : le reste de la bibliotheque ne change pas.
        station.shorts(8, ItemKind::Voicetrack, VOICE, "Chronique", (60_000, 120_000));
        station.songs(3, MIXED);
        station.shorts(12, ItemKind::Jingle, MIXED, "Jingle mixte", (2_000, 6_000));
    }
    station.list
}

/// Sequence en trois blocs ; chaque creneau a sa propre source (comme en base : une source par creneau de sequence).
fn sequence(id: i32, order: &[i32]) -> Arc<MusicTemplate> {
    let slots = (1..=3)
        .flat_map(|block| order.iter().map(move |category| (block, *category)))
        .zip(0..);
    let slot = |((block, category), position)| MusicTemplateSlot {
        position,
        block,
        source: src(category),
        label: Some(format!("cat {category}")),
        ..Default::default()
    };
    let template = music_template(id, &format!("SEQ{id}"), []);
    Arc::new(MusicTemplate {
        slots: slots.map(slot).collect(),
        ..(*template).clone()
    })
}

const ALTERNATING: i32 = 1;
const MUSIC_ONLY: i32 = 2;
const CHRONICLE: i32 = 3;
const MIXED_FLUX: i32 = 4;

fn station_context(seed: i32, extras: bool) -> GenerationContext {
    with(context(library(extras), rules_of(30, 120, 0)), |c| {
        c.rng = DotnetRandom::new(seed);
        c.category_rules = [FLUX, TOPS, MIXED].map(|category| category_rule(category, 10)).into();
        c.templates = templates([
            sequence(ALTERNATING, &[POP, FLUX, ROCK, FLUX, ELECTRO, FLUX]),
            sequence(MUSIC_ONLY, &[POP, ROCK, ELECTRO]),
            sequence(CHRONICLE, &[POP, ROCK, VOICE]),
            sequence(MIXED_FLUX, &[MIXED, FLUX, ROCK, FLUX]),
        ]);
    })
}

/// Horloge du constat : top, bloc 1 jusqu'a 14:30, ecran de :15 a heure fixe, bloc 2 jusqu'a 44:20, ecran de :45 a heure fixe, bloc 3, ecran de fin d'heure (enchaine),
/// repere de l'heure suivante.
fn flux_clock(template_id: i32) -> Arc<Clock> {
    let block = |pos, block, until| ClockSlot {
        block,
        ..template_fill(pos, template_id, until)
    };
    let slots = vec![
        marker(0, 0, 1),
        pick(1, src(TOPS), Some("Top")),
        block(2, 1, Some(870_000)),
        timed(screen_slot(3, PUB15, "Ecran :15"), 1, 900_000),
        block(4, 2, Some(2_660_000)),
        timed(screen_slot(5, PUB45, "Ecran :45"), 1, 2_700_000),
        block(6, 3, None),
        screen_slot(7, PUB00, "Ecran de fin d'heure"),
        marker(8, 3_600_000, 1),
    ];
    clock("FLUX", slots)
}

fn screen_hours(hours: usize) -> HashMap<(i32, DateTime), Arc<ScreenHour>> {
    let one = |list_id, code: &str, name: &str, lengths: &[i32]| ScreenHour {
        list_id,
        code: code.into(),
        name: name.into(),
        entries: screen_lines(code, lengths),
        ..Default::default()
    };
    let of_hour = |h| {
        [
            one(PUB15, "PUB15", "Ecran :15", &[1_000, 30_000, 31_000, 2_000]),
            one(PUB45, "PUB45", "Ecran :45", &[1_000, 24_000, 30_000, 2_000]),
            one(PUB00, "PUB00", "Ecran de fin", &[1_000, 20_000, 2_000]),
        ]
        .map(|s| ((s.list_id, hour(h)), Arc::new(s)))
    };
    (0..hours).flat_map(of_hour).collect()
}

/// `hours` heures d'affilee de la station, ecrans integres.
fn flux_hours(seed: i32, hours: usize, template_id: i32, extras: bool) -> Vec<HourPlan> {
    let ctx = with(station_context(seed, extras), |c| c.screen_hours = screen_hours(hours));
    run(ctx, &flux_clock(template_id), hours, &[])
}

fn run(ctx: GenerationContext, clock: &Arc<Clock>, hours: usize, screens: &[ScreenBreak]) -> Vec<HourPlan> {
    let mut generator = LogGenerator::new(ctx);
    let one = |h| {
        generator.generate_hour(HourRequest {
            hour_start_utc: hour(h),
            clock: Some(clock.clone()),
            screens,
            ..Default::default()
        })
    };
    (0..hours).map(one).collect()
}

/// Deux titres de suite.
fn music_pairs(kinds: impl IntoIterator<Item = ItemKind>) -> usize {
    let kinds: Vec<ItemKind> = kinds.into_iter().collect();
    kinds.windows(2).filter(|p| **p == [ItemKind::Music; 2]).count()
}

/// Fin d'une ligne, en ms depuis le debut de l'heure.
fn end_ms(start: DateTime, e: &PlannedEntry) -> i32 {
    (e.scheduled_at_utc - start).num_milliseconds() as i32 + e.air_length_ms
}

// ------------------------------------------------------------------ alternance

#[test]
fn two_music_titles_never_follow_each_other_when_the_sequence_puts_a_jingle_between_them() {
    for seed in SEEDS {
        let plans = flux_hours(seed, HOURS, ALTERNATING, false);
        let all = || plans.iter().flat_map(|p| &p.entries);
        assert_eq!(
            music_pairs(all().map(|e| e.kind)),
            0,
            "graine {seed} : la sequence met un jingle de flux entre deux titres : l'ajustement de fin ne le saute jamais"
        );
        let jingles = all().filter(|e| e.kind == ItemKind::Jingle && e.screen_list_id.is_none()).count();
        assert!(
            jingles > HOURS * 10,
            "graine {seed} : le jingle de flux passe a chaque tour : {jingles}"
        );
    }
}

#[test]
fn each_block_and_each_hour_still_end_in_their_window_or_the_gap_is_written() {
    use ScheduleConflictKind::{HourOverrun, HourUnderrun, MarkerGap, MarkerOverrun};
    for seed in SEEDS {
        let plans = flux_hours(seed, HOURS, ALTERNATING, false);
        for plan in &plans {
            let written = |kinds: &[ScheduleConflictKind]| plan.conflicts.iter().any(|c| kinds.contains(&c.kind));
            assert!(
                in_window(plan.delta_ms) || written(&[HourOverrun, HourUnderrun, MarkerGap, MarkerOverrun]),
                "graine {seed} : l'heure {} finit a {} ms de son top : l'ecart est ecrit",
                plan.hour_start_utc,
                plan.delta_ms
            );
            // Devant chaque ecran a heure fixe : le bloc finit dans la fenetre, ou c'est ecrit.
            for (list, at) in [(PUB15, 900_000), (PUB45, 2_700_000)] {
                let first = plan.entries.iter().position(|e| e.screen_list_id == Some(list)).unwrap();
                let gap = end_ms(plan.hour_start_utc, &plan.entries[first - 1]) - at;
                assert!(
                    in_window(gap) || written(&[MarkerGap, MarkerOverrun]),
                    "graine {seed} : le bloc devant l'ecran de {} min finit a {gap} ms : c'est ecrit",
                    at / 60_000
                );
            }
        }
        let outside = plans.iter().filter(|p| !in_window(p.delta_ms)).count();
        println!("graine {seed} : {outside} heure(s) hors fenetre sur {HOURS}");
        assert!(
            outside <= HOURS / 24,
            "graine {seed} : l'heure finit dans sa fenetre, sauf rare dernier recours ecrit : {outside}"
        );
    }
}

/// Bloc pop / jingle jusqu'a 16:39, titres de 3:20 et jingles de 3 s : apres quatre titres et trois jingles, au tour du jingle, il reste 3:10. Un titre de 3:20 finirait
/// le bloc a +10 s a la place du jingle (ce que faisait le code d'avant : deux titres de suite). Avec un titre de 3:07 au catalogue, garder chaque jingle laisse une fin
/// dans la fenetre : l'alternance tient jusqu'au bout (le code d'avant collait deux titres). Sans lui, garder le jingle deborderait de 13 s : le bloc finit comme avant
/// (dans sa fenetre), et le titre qui prend la place du jingle le dit sur sa ligne.
#[test]
fn the_jingle_is_kept_only_when_a_title_can_still_end_the_block_in_its_window() {
    const UNTIL: i32 = 999_000;
    for with_short_title in [true, false] {
        let mut list: Vec<Candidate> = (0..40)
            .map(|i| cand(i + 1, &format!("Artiste {i}"), &format!("Titre {i}"), 200))
            .collect();
        if with_short_title {
            list.push(cand(100, "Artiste court", "Titre court", 187));
        }
        list.extend((0..13).map(|i| with(jingle(500 + i, &format!("Jingle {i}"), 3), |c| c.category_id = Some(FLUX))));
        let ctx = with(context(list, rules_of(0, 30, 0)), |c| {
            c.rng = DotnetRandom::new(7);
            c.templates = templates([music_template(1, "S", [src(POP), src(FLUX)])]);
            c.category_rules = [category_rule(FLUX, 0)].into();
        });
        let slots = vec![
            marker(0, 0, 1),
            template_fill(1, 1, Some(UNTIL)),
            marker(2, UNTIL, 1),
            pick(3, src(POP), None),
            fill(4, src(POP)),
        ];
        let plan = generate(&mut LogGenerator::new(ctx), h0(), &clock("C", slots));
        let block: Vec<_> = plan.entries.iter().filter(|e| e.clock_slot_id == Some(101)).collect();
        let (last, before) = block.split_last().unwrap();
        let gap = end_ms(h0(), last) - UNTIL;
        assert!(in_window(gap), "le bloc finit dans sa fenetre dans les deux cas : {gap}");
        assert!(before.iter().all(|e| e.note.is_none()), "aucun autre ajustement");
        if with_short_title {
            assert_eq!(last.note, None);
            assert_eq!(music_pairs(block.iter().map(|e| e.kind)), 0, "le jingle du tour est garde");
        } else {
            let kinds = [before.last().unwrap().kind, last.kind];
            assert_eq!(
                kinds,
                [ItemKind::Music; 2],
                "garder le jingle ne laissait aucune fin possible : comme avant"
            );
            assert_eq!(last.note.as_deref(), Some(STAND_IN_NOTE), "le titre a la place du jingle est ecrit");
        }
    }
}

/// Une chronique (voice track de 1 a 3 min) n'est pas de l'habillage : la sequence pop, rock, chronique tire exactement comme avant (empreintes du code d'avant), et une
/// source mixte (titres et jingles) au tour d'un titre aussi. Le premier correctif gardait la chronique et faisait deborder le titre suivant de plus de 2 minutes sur
/// l'ecran a heure fixe.
#[test]
fn long_non_music_elements_and_mixed_sources_draw_as_before() {
    let rows = [
        (CHRONICLE, 1, "3EEDC0D7602FBBDD"),
        (CHRONICLE, 2, "EDF3C3C4956B9009"),
        (CHRONICLE, 3, "91EA68B7D476A5FA"),
        (MIXED_FLUX, 1, "CACA75FBD154F1E5"),
        (MIXED_FLUX, 2, "7D20104CCE525853"),
        (MIXED_FLUX, 3, "F8CB8872295BFEE0"),
    ];
    for (template_id, seed, expected) in rows {
        let plans = flux_hours(seed, 24, template_id, true);
        assert_eq!(
            print(&plans),
            expected,
            "sequence {template_id} graine {seed} : meme graine, meme LOG qu'avant le correctif"
        );
    }
}

/// Lignes jouees, dans l'ordre de leur depart.
fn played<'a>(sim: &AirSimulation, lines: &'a [(EntryRef, PlannedEntry)]) -> Vec<(DateTime, &'a EntryRef, &'a PlannedEntry)> {
    let started = |(line, planned): &'a (EntryRef, PlannedEntry)| Some((sim.start_of(line.id())?, line, planned));
    let mut played: Vec<_> = lines.iter().filter_map(started).collect();
    played.sort_by_key(|(at, ..)| *at);
    played
}

/// Charge une heure dans la playlist : chaque ligne avec son plan.
fn load(sim: &AirSimulation, plan: &HourPlan) -> Vec<(EntryRef, PlannedEntry)> {
    let lines = sim.playlist.insert_hour(plan.hour_start_utc, to_playlist(plan));
    lines.into_iter().zip(plan.entries.iter().cloned()).collect()
}

#[test]
fn a_replayed_chronicle_sequence_never_cuts_a_title_before_a_fixed_screen() {
    // Graine 4, heures 17 et 18 (01:00 et 02:00 a Paris) : le premier correctif gardait deux fois une chronique avant un ecran a heure fixe, et le titre suivant debordait
    // de 1:41 puis 2:12 sur l'ecran (coupe en fondu a l'antenne). Le code d'avant, comme celui-ci, finit ces blocs dans la fenetre.
    let plans = flux_hours(4, 19, CHRONICLE, true);
    let mut sim = AirSimulation::new(hour(17));
    let lines = [load(&sim, &plans[17]), load(&sim, &plans[18])].concat();
    sim.engine.play_next();
    sim.run_until(hour(17) + TimeDelta::minutes(110));
    let played = played(&sim, &lines);
    assert!(played.iter().any(|(_, line, _)| line.kind() == ItemKind::Voicetrack));
    for pair in played.windows(2).filter(|p| p[0].1.kind() == ItemKind::Music) {
        let heard = (pair[1].0 - pair[0].0).num_milliseconds();
        assert!(
            heard >= i64::from(pair[0].2.air_length_ms) - FILL_LATE_MS - 50,
            "« {} » n'est coupe au plus que de la fenetre de fin (10 s) : {heard} ms",
            pair[0].1.title()
        );
    }
    assert_eq!(sim.silent_blocks, []);
}

// ------------------------------------------------------------------ antenne

#[test]
fn a_replayed_hour_keeps_the_alternation_on_air_without_silence_and_with_its_markers_on_time() {
    let plans = flux_hours(23, 3, ALTERNATING, false);
    let end = hour(2);
    let mut sim = AirSimulation::new(h0());
    let mut lines = load(&sim, &plans[0]);
    let mut waiting = plans[1..].iter().peekable();
    sim.engine.play_next();
    sim.run_with(end + TimeDelta::seconds(20), |s| {
        if let Some(plan) = waiting.next_if(|p| s.now() >= p.hour_start_utc - TimeDelta::minutes(15)) {
            lines.extend(load(s, plan));
        }
    });

    let on_air: Vec<ItemKind> = played(&sim, &lines)
        .into_iter()
        .filter(|(at, ..)| *at < end)
        .map(|(_, line, _)| line.kind())
        .collect();
    assert!(on_air.contains(&ItemKind::Jingle));
    assert_eq!(music_pairs(on_air), 0, "a l'antenne aussi, un jingle entre deux titres");

    // Silence : au plus le trou court qu'un bloc peut laisser devant une heure fixe (fenetre de fin, bouche-trou), jamais plus. Un trou = des blocs muets de 20 ms qui se
    // suivent.
    let gaps = sim.silent_blocks.chunk_by(|a, b| *b - *a <= TimeDelta::milliseconds(40));
    let longest = gaps.map(|g| (g[g.len() - 1] - g[0]).num_milliseconds() + 20).max();
    assert!(
        longest.is_none_or(|ms| ms <= FILL_LATE_MS),
        "aucun silence au-dela de la fenetre de fin d'un bloc : {longest:?}"
    );

    // Reperes : ecrans a :15 et :45 et tops partis a leur heure.
    let mut hard = 0;
    for (line, planned) in &lines {
        let Some(at) = planned.fixed_time_utc.filter(|at| planned.timing == EntryTiming::Hard && *at < end) else {
            continue;
        };
        super::air::assert_starts(&sim, line.id(), at, 60);
        hard += 1;
    }
    assert!(hard >= 6, "deux tops et quatre ecrans : {hard}");
}

// ------------------------------------------------------------------ identite du tirage

fn text(value: Option<impl Display>) -> String {
    value.map(|v| v.to_string()).unwrap_or_default()
}

/// Empreinte d'une suite d'heures : chaque ligne (element, depart, heure fixe, note) et chaque conflit (nature, gravite, position, phrase).
fn print(plans: &[HourPlan]) -> String {
    let mut log = String::new();
    for p in plans {
        writeln!(log, "{}|{}", p.hour_start_utc.ticks(), p.planned_ms).unwrap();
        for e in &p.entries {
            let fields = [
                text(e.media_item_id),
                e.kind.to_string(),
                e.scheduled_at_utc.ticks().to_string(),
                e.timing.value().to_string(),
                text(e.fixed_time_utc.map(|t| t.ticks())),
                text(e.source_label.as_ref()),
                text(e.note.as_ref()),
                text(e.screen_list_id),
            ];
            writeln!(log, "{}", fields.join(";")).unwrap();
        }
        for c in &p.conflicts {
            writeln!(log, "{};{};{};{}", c.kind, c.severity, text(c.position), c.message).unwrap();
        }
    }
    fingerprint(&log)[..16].to_owned()
}

/// Sequences et remplissages sans habillage, remplissage a source unique : meme graine, meme LOG qu'avant le correctif. Empreintes calculees sur le code d'avant (graines
/// 11, 23, 37 ; 24 heures chacune ; horloges musique seule, blocs avec ecrans, remplissage sur une categorie).
#[test]
fn a_sequence_without_imaging_and_a_single_source_fill_draw_exactly_as_before() {
    let rows = [
        ("FLUX-MUSIQUE", ["393E3049287F6CFF", "06C92870391A604F", "DF4B5ED1B1779C0D"]),
        ("MUSIQUE", ["684931B55CB59313", "52A6A3A419E0BDF2", "026EC4067BE050D3"]),
        ("SOURCE-UNIQUE", ["FB183C22C4B53437", "17A033734B37BFC8", "9DDF84C729F9FC6B"]),
        ("STANDARD", ["D5CF4FBC5F7017CA", "D3072F636CECD7B0", "97502ABDD4AFB698"]),
    ];
    // Ecrans reserves par leurs evenements.
    let reserved = [
        screen_break(PUB15, "PUB15", "Ecran :15", 15, 95_000),
        screen_break(PUB45, "PUB45", "Ecran :45", 45, 80_000),
    ];
    // Remplissage sur sa propre source (une seule categorie), reperes souples et jingles fixes de l'horloge.
    let single_source = clock(
        "UNIQUE",
        vec![
            marker(0, 0, 1),
            pick(1, src(TOPS), Some("Top")),
            fill_until(2, src(POP), 870_000),
            pick(3, src(FLUX), Some("Jingle")),
            fill(4, src(ROCK)),
            marker(5, 2_700_000, 2),
            pick(6, src(FLUX), Some("Jingle")),
            fill(7, src(ELECTRO)),
        ],
    );
    for (name, expected) in rows {
        for (seed, expected) in [11, 23, 37].into_iter().zip(expected) {
            let plans = match name {
                // Horloge du constat, sequence sans jingle de flux (pop, rock, electro) : trois sources musicales, ecrans integres.
                "FLUX-MUSIQUE" => flux_hours(seed, 24, MUSIC_ONLY, false),
                // Station realiste des rejeux : sequence musicale a trois sources.
                "MUSIQUE" => run(scenario_context(seed), &clock_by_name("MUSIQUE"), 24, &reserved),
                "SOURCE-UNIQUE" => run(station_context(seed, false), &single_source, 24, &[]),
                _ => {
                    let station_jingle = with(jingle(9_999, "Jingle station", 5), |c| c.category_id = Some(99));
                    let list = super::data::library(140, 40).into_iter().chain([station_jingle]);
                    let ctx = with(context(list, rules()), |c| c.rng = DotnetRandom::new(seed));
                    run(ctx, &standard_clock(9_999, &src(1)), 12, &[])
                }
            };
            assert_eq!(
                print(&plans),
                expected,
                "{name} graine {seed} : une sequence sans habillage tire comme avant"
            );
        }
    }
}
