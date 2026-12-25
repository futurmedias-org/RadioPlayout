//! Station realiste pour les rejeux d'antenne (`AirHourScenario`).
#![allow(dead_code)]

use std::sync::Arc;

use radio_automation::{PlaylistEntry, air_time};
use radio_contracts::{ClockSlotKind, CuePointsDto, DateTime, ItemKind};
use radio_server_core::scheduling::catalog::{Candidate, CandidateKeys, keys};
use radio_server_core::scheduling::log_generator::{GenerationContext, HourPlan, PlannedEntry, Templates};
use radio_server_core::scheduling::{DotnetRandom, scheduling_mapping as mapping};
use radio_server_data::{CategoryRule, Clock, ClockSlot, MusicTemplate, MusicTemplateSlot};

use super::data::{clock, context, marker, pick, rules_of, src, with};

pub const CURRENT: i32 = 1;
pub const RECURRENT: i32 = 2;
pub const CLASSIQUES: i32 = 3;
pub const JINGLES: i32 = 10;
pub const TOPS: i32 = 11;
pub const ELECTRO: i32 = 20;

/// Lundi 28/09/2026 08:00 heure de Paris.
pub fn h0() -> DateTime {
    DateTime::utc(2026, 9, 28, 6, 0, 0)
}

fn next(rng: &mut DotnetRandom, max: usize) -> i32 {
    rng.next(max) as i32
}

/// Trois categories musicales aux marqueurs varies (segue et fondu, sans segue, sans cue-out, cue-in decale, segue colle au cue-out), des jingles courts (segue en fin,
/// « sur intro » : le suivant part sous le jingle, sans segue), des tops horaires et des titres electro longs.
pub fn library(seed: i32) -> Vec<Candidate> {
    let rng = &mut DotnetRandom::new(seed);
    let mut list = Vec::new();
    let mut id = 0;
    let mut new_id = || {
        id += 1;
        id
    };
    for category in [CURRENT, RECURRENT, CLASSIQUES] {
        for _ in 0..120 {
            let ms = 150_000 + next(rng, 150_000);
            list.push(song(new_id(), category, rng, ms));
        }
    }
    for _ in 0..100 {
        let ms = 360_000 + next(rng, 240_000);
        list.push(song(new_id(), ELECTRO, rng, ms));
    }
    for _ in 0..40 {
        let ms = 2_000 + next(rng, 10_000);
        list.push(jingle(new_id(), JINGLES, rng, ms));
    }
    for _ in 0..10 {
        let ms = 4_000 + next(rng, 6_000);
        list.push(jingle(new_id(), TOPS, rng, ms));
    }
    list
}

fn song(id: i64, category: i32, rng: &mut DotnetRandom, ms: i32) -> Candidate {
    let profile = next(rng, 100);
    let mut cues = CuePointsDto::default();
    let mut cue_out = ms - next(rng, 2_000);
    cues.cue_out_ms = Some(cue_out);
    if category == ELECTRO {
        cues.segue_ms = Some(cue_out - 8_000 - next(rng, 12_000));
        cues.fade_out_ms = Some(6_000 + next(rng, 6_000));
    } else if profile < 45 {
        cues.cue_in_ms = next(rng, 800);
        let segue = cue_out - 3_000 - next(rng, 6_000);
        cues.segue_ms = Some(segue);
        cues.outro_start_ms = Some(segue - 5_000 - next(rng, 10_000));
        cues.fade_out_ms = (next(rng, 3) != 0).then(|| 2_000 + next(rng, 4_000));
    } else if profile < 65 {
        cue_out = ms - next(rng, 3_000); // sans segue : le suivant part au cue-out
        cues.cue_out_ms = Some(cue_out);
    } else if profile < 80 {
        cues.cue_out_ms = None; // sans marqueur : fin de fichier
    } else if profile < 90 {
        cues.cue_out_ms = None;
        cues.segue_ms = Some(ms - 2_000 - next(rng, 5_000)); // segue sans cue-out
    } else {
        cues.cue_in_ms = 300 + next(rng, 1_500); // segue colle au cue-out
        cues.segue_ms = Some(cue_out - 500);
        cues.fade_out_ms = Some(1_000);
    }
    let artist = format!("Artiste {:02}", id % 97);
    make(id, ItemKind::Music, category, &artist, format!("Titre {id:04}"), ms, cues)
}

fn jingle(id: i64, category: i32, rng: &mut DotnetRandom, ms: i32) -> Candidate {
    let top = category == TOPS;
    let profile = next(rng, 100);
    let segue = if profile < 40 {
        Some(ms - 300 - next(rng, 1_200)) // segue en fin de jingle
    } else if profile < 70 && !top {
        Some(200 + next(rng, 800)) // « sur intro » : le titre suivant part sous le jingle
    } else {
        None
    };
    let cues = CuePointsDto {
        cue_out_ms: Some(ms),
        segue_ms: segue,
        fade_out_ms: segue.map(|_| 500),
        ..Default::default()
    };
    let (kind, name) = if top { (ItemKind::Id, "Top") } else { (ItemKind::Jingle, "Jingle") };
    make(id, kind, category, "", format!("{name} {id}"), ms, cues)
}

pub fn make(id: i64, kind: ItemKind, category: i32, artist: &str, title: String, ms: i32, cues: CuePointsDto) -> Candidate {
    with(Candidate::default(), |c| {
        c.id = id;
        c.kind = kind;
        c.artist = artist.into();
        c.keys = CandidateKeys::new(id, &keys::title(Some(artist), Some(&title)), &keys::artist(Some(artist)), "");
        c.title = title;
        c.file_path = format!("sim:{ms}");
        c.duration_ms = ms;
        c.air_length_ms = air_time::line_ms(ItemKind::Music, Some(&c.file_path), &cues, ms);
        c.fade_out_ms = cues.fade_out_ms.unwrap_or(3000);
        c.cues = cues;
        c.category_id = Some(category);
        c.energy = Some(1 + (id % 10) as i32);
    })
}

pub fn templates() -> Templates {
    let one = |id: i32, code: &str, categories: &[i32]| {
        let slots = categories.iter().zip(0..).map(|(c, position)| MusicTemplateSlot {
            position,
            source: src(*c),
            label: Some(format!("cat {c}")),
            ..Default::default()
        });
        let template = MusicTemplate {
            id,
            station_id: 1,
            code: code.into(),
            name: code.into(),
            slots: slots.collect(),
            ..Default::default()
        };
        (id, Arc::new(template))
    };
    Templates::from([
        one(1, "MUSIQUE", &[CURRENT, RECURRENT, CLASSIQUES]),
        one(2, "JOURNEE", &[CURRENT, JINGLES, RECURRENT, JINGLES, CLASSIQUES, JINGLES]),
        one(3, "ELECTRO", &[ELECTRO, JINGLES]),
        one(4, "HABILLAGE", &[CURRENT, JINGLES, JINGLES, TOPS, JINGLES, RECURRENT]),
    ])
}

pub fn template_fill(pos: i32, template_id: i32, until_ms: Option<i32>) -> ClockSlot {
    ClockSlot {
        id: 100 + pos,
        position: pos,
        kind: ClockSlotKind::Fill,
        music_template_id: Some(template_id),
        fill_until_ms: until_ms,
        ..Default::default()
    }
}

/// Une horloge semblable a celles importees de mAirList : `MUSIQUE` (musique seule), `JOURNEE` (musique et jingles, bloc 1 jusqu'a 14:30, bloc 2 jusqu'a 44:20, bloc 3
/// jusqu'a la fin, un jingle entre les blocs), `ELECTRO` (titres de 6 a 10 minutes, un jingle entre deux titres), `HABILLAGE` (trois jingles et un top entre deux titres :
/// elements courts a la suite, players tous occupes par des fondus).
pub fn clock_by_name(name: &str) -> Arc<Clock> {
    let top = |rest: Vec<ClockSlot>| clock(name, [vec![marker(0, 0, 1), pick(1, src(TOPS), Some("Top"))], rest].concat());
    let jingle = |pos| pick(pos, src(JINGLES), Some("Jingle"));
    match name {
        "MUSIQUE" => top(vec![template_fill(2, 1, None)]),
        "JOURNEE" => top(vec![
            template_fill(2, 2, Some(870_000)),
            jingle(3),
            template_fill(4, 2, Some(2_660_000)),
            jingle(5),
            template_fill(6, 2, None),
        ]),
        "ELECTRO" => top(vec![template_fill(2, 3, None)]),
        "HABILLAGE" => top(vec![template_fill(2, 4, None)]),
        other => panic!("horloge inconnue : {other}"),
    }
}

/// Regles de la station (tolerance 30 s comme RADIO) ; habillage peu separe, comme les dossiers de jingles de mAirList.
pub fn scenario_context(seed: i32) -> GenerationContext {
    let rare = |category_id: i32| {
        let rule = CategoryRule {
            category_id,
            title_separation_min: Some(10),
            track_separation_min: Some(10),
            ..Default::default()
        };
        (category_id, rule)
    };
    with(context(library(7), rules_of(30, 120, 0)), |c| {
        c.rng = DotnetRandom::new(seed);
        c.templates = templates();
        c.category_rules = [rare(JINGLES), rare(TOPS)].into_iter().collect();
    })
}

/// Lignes de playlist d'une heure generee, par le chemin de l'antenne : ligne de log en base, puis ligne de playlist du chargeur.
pub fn to_playlist(plan: &HourPlan) -> Vec<PlaylistEntry> {
    let rows = plan.entries.iter().zip(0..).map(|(e, i)| mapping::to_row(e, 1, 1, i));
    rows.map(|r| mapping::to_hour_playlist_entry(&r, plan.hour_start_utc, 0)).collect()
}

/// Lignes d'un ecran telles que sa liste separee les a generees : ouverture, spots, comblage, fermeture (sans segue). La source de chaque ligne est le code.
pub fn screen_lines(code: &str, lengths: &[i32]) -> Vec<PlannedEntry> {
    let line = |(ms, i): (&i32, usize)| PlannedEntry {
        media_item_id: Some(9000 + i as i64),
        kind: if i == 0 || i == lengths.len() - 1 {
            ItemKind::Jingle
        } else {
            ItemKind::Ad
        },
        title: format!("{code} {}", i + 1),
        file_path: format!("sim:{ms}"),
        duration_ms: *ms,
        cues: CuePointsDto {
            cue_out_ms: Some(*ms),
            ..Default::default()
        },
        fade_out_ms: 0,
        air_length_ms: *ms,
        source_label: Some(code.into()),
        ..Default::default()
    };
    lengths.iter().zip(0..).map(line).collect()
}

/// Creneau Ecran : la liste separee recopiee dans l'heure.
pub fn screen_slot(pos: i32, log_list_id: i32, label: &str) -> ClockSlot {
    ClockSlot {
        id: 100 + pos,
        position: pos,
        kind: ClockSlotKind::ListInsert,
        log_list_id: Some(log_list_id),
        label: Some(label.into()),
        ..Default::default()
    }
}
