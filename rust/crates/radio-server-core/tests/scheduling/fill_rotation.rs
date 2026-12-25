//! Finir un bloc ne fait pas revenir les memes titres (complement ADR-0011 du 2026-11-05) : une station aux blocs de 14:30 ou la quatrieme place tombe vers la
//! 9e minute, et dont la categorie de cette place n'a que quelques titres assez longs pour finir le bloc d'un coup. Sur 14 jours, aucun d'eux ne passe hors de son tour.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use chrono::TimeDelta;
use radio_contracts::ItemKind;
use radio_server_core::scheduling::DotnetRandom;
use radio_server_core::scheduling::catalog::Candidate;
use radio_server_core::scheduling::log_generator::LogGenerator;
use radio_server_data::{CategoryRule, MusicTemplate, MusicTemplateSlot};

use super::data::*;
use super::scenario::{h0, template_fill};

const HOT: i32 = 1;
const CURRENT: i32 = 2;
const RECURRENT: i32 = 3;
const GOLD: i32 = 4;
const JINGLES: i32 = 10;

/// Titres de 2:40 a 3:40 ; la categorie Recurrent a en plus six titres de 5 minutes et quelques, les seuls qui finissent le bloc depuis la 9e minute.
fn station() -> Vec<Candidate> {
    let mut rng = DotnetRandom::new(5);
    let mut list: Vec<Candidate> = Vec::new();
    let mut add = |item: ItemKind, category: i32, ms: i32| {
        let id = list.len() as i64 + 1;
        let artist = if item == ItemKind::Music {
            format!("Artiste {id:04}")
        } else {
            String::new()
        };
        list.push(with(cand(id, &artist, &format!("Element {id:04}"), 1), |c| {
            (c.duration_ms, c.cues.cue_out_ms) = (ms, Some(ms));
            c.category_id = Some(category);
            c.energy = Some(5);
            kind(c, item);
        }));
    };
    for (category, count) in [(HOT, 56), (CURRENT, 110), (RECURRENT, 255), (GOLD, 280)] {
        for _ in 0..count {
            add(ItemKind::Music, category, 160_000 + rng.next(60_000) as i32);
        }
    }
    for i in 0..6 {
        add(ItemKind::Music, RECURRENT, 300_000 + i * 8_000);
    }
    for _ in 0..60 {
        add(ItemKind::Jingle, JINGLES, 3_000 + rng.next(5_000) as i32);
    }
    list
}

fn sequence() -> Arc<MusicTemplate> {
    let order = [HOT, JINGLES, CURRENT, JINGLES, HOT, JINGLES, RECURRENT, JINGLES, GOLD, JINGLES];
    let slots = (1..=3).flat_map(|block| order.map(|category| (block, category))).zip(0..);
    let slot = |((block, category), position)| MusicTemplateSlot {
        position,
        block,
        source: src(category),
        label: Some(format!("cat {category}")),
        ..Default::default()
    };
    let template = music_template(1, "SEQ", []);
    Arc::new(MusicTemplate {
        slots: slots.map(slot).collect(),
        ..(*template).clone()
    })
}

#[test]
fn a_title_that_fits_the_end_of_a_block_does_not_come_back_out_of_turn() {
    let library = station();
    let recurrent: HashSet<i64> = library.iter().filter(|c| c.category_id == Some(RECURRENT)).map(|c| c.id).collect();
    let jingles = CategoryRule {
        category_id: JINGLES,
        title_separation_min: Some(0),
        artist_separation_min: Some(0),
        ..Default::default()
    };
    let mut generator = LogGenerator::new(with(context(library, rules_of(120, 180, 0)), |c| {
        c.rng = DotnetRandom::new(11);
        c.templates = templates([sequence()]);
        c.category_rules = HashMap::from([(JINGLES, jingles)]);
    }));
    let block = |pos: i32, until| with(template_fill(pos, 1, until), |s| s.block = pos + 1);
    let clock = clock("BLOCS", vec![block(0, Some(870_000)), block(1, Some(2_660_000)), block(2, None)]);

    let mut plays: HashMap<i64, i32> = HashMap::new();
    let mut late = 0;
    for h in 0..14 * 24 {
        let plan = generate(&mut generator, h0() + TimeDelta::hours(h), &clock);
        late += i32::from(plan.delta_ms.abs() > 30_000);
        for id in plan
            .entries
            .iter()
            .filter_map(|e| e.media_item_id)
            .filter(|id| recurrent.contains(id))
        {
            *plays.entry(id).or_default() += 1;
        }
    }
    let mean = f64::from(plays.values().sum::<i32>()) / plays.len() as f64;
    let max = *plays.values().max().unwrap();
    println!(
        "Recurrent : {} titres, moyenne {mean:.1}, maximum {max}, heures hors tolerance {late}",
        plays.len()
    );
    assert_eq!(late, 0, "la precision de l'heure ne change pas");
    assert!(plays.len() > 200, "toute la categorie tourne : {}", plays.len());
    assert!(
        max <= (mean * 3.0).ceil() as i32 + 2,
        "aucun titre ne passe hors de son tour, meme quand sa duree tombe juste : {max} pour une moyenne de {mean:.1}"
    );
}
