//! Compteur de temps d'une horloge : durees planifiees, reperes, trous, debordements, cible, formats.

use radio_client_presentation::{
    services::wording,
    view_models::clock_planner::{
        self, ClockFacts, DEFAULT_ITEM_MS, DEFAULT_PICK_MS, DEFAULT_TEMPLATE_ITEMS, HOOK_MS, HOUR_MS, NoFacts, SPOT_MS, SegmentType,
        SlotPlan, TIMINGS, clock, compute, info, kinds, parse_clock, signed, target_for, time,
    },
};
use radio_contracts::{ClockSlotDto, ClockSlotKind, LogListDto};

use crate::support::{MINUTE, ProgrammingStore, cat, clock_slot, screen};

fn slot(position: i32, kind: ClockSlotKind) -> ClockSlotDto {
    clock_slot(position + 1, position, kind, "")
}

fn pick(position: i32) -> ClockSlotDto {
    ClockSlotDto {
        source: cat(1),
        ..slot(position, ClockSlotKind::Pick)
    }
}

fn marker(position: i32, offset_ms: i32, timing: i32) -> ClockSlotDto {
    ClockSlotDto {
        offset_ms,
        timing,
        ..slot(position, ClockSlotKind::Marker)
    }
}

fn plan(start_ms: i32, end_ms: i32, is_estimated: bool, gap_ms: i32) -> SlotPlan {
    SlotPlan {
        start_ms,
        end_ms,
        is_estimated,
        gap_ms,
    }
}

struct Known;

impl ClockFacts for Known {
    fn item_duration(&self, id: i64) -> Option<i32> {
        (id == 900).then_some(8_000)
    }

    fn category_average(&self, id: i32) -> Option<i32> {
        (id == 1).then_some(190_000)
    }

    fn category_code(&self, _id: i32) -> Option<String> {
        Some("HIT".to_owned())
    }

    fn category_color(&self, _id: i32) -> Option<String> {
        Some("#E8A33D".to_owned())
    }
}

#[test]
fn fixed_items_picks_and_fills_add_up_to_the_hour_and_markers_move_the_cursor() {
    let slots = [
        marker(0, 0, 1),
        ClockSlotDto {
            media_item_id: Some(900),
            ..slot(1, ClockSlotKind::Item)
        },
        pick(2),
        ClockSlotDto {
            fill_until_ms: Some(30 * MINUTE),
            ..slot(3, ClockSlotKind::Fill)
        },
        marker(4, 30 * MINUTE, 1),
        slot(5, ClockSlotKind::Fill),
    ];
    let hour = compute(&slots, HOUR_MS, &Known);
    assert_eq!(hour.slots[1], plan(0, 8_000, false, 0));
    assert_eq!(hour.slots[2], plan(8_000, 198_000, true, 0));
    assert_eq!(
        hour.slots[3].length_ms(),
        30 * MINUTE - 198_000,
        "le remplissage va jusqu'a sa borne"
    );
    assert_eq!(hour.slots[4], plan(30 * MINUTE, 30 * MINUTE, false, 0), "repere atteint pile");
    assert_eq!(hour.slots[5].end_ms, HOUR_MS, "le dernier remplissage va jusqu'a la fin de l'heure");
    assert_eq!(hour.planned_ms, HOUR_MS);
    assert!(hour.is_on_time());
    assert_eq!((hour.state_label(), hour.state_text().as_str()), ("À L'HEURE", "À L'HEURE"));
    assert_eq!(hour.balance_text(), "1:00:00 · écart +0:00");
    let count = |kind| hour.segments.iter().filter(|s| s.type_ == kind).count();
    assert_eq!(count(SegmentType::Slot), 4);
    assert_eq!(count(SegmentType::Marker), 2);
    let segment = |index| hour.segments.iter().find(|s| s.slot_index == index).unwrap();
    assert_eq!(
        segment(2).color_hex.as_deref(),
        Some("#E8A33D"),
        "un tirage prend la couleur de sa categorie"
    );
    assert_eq!(segment(1).brush_key, "Brush.Type.Jingle");
}

#[test]
fn gap_before_a_hard_marker_overrun_and_soft_marker_are_written_and_the_total_compares_to_the_target() {
    // Deux titres (7:00) puis repere fixe a 10:00 : trou de 3:00. Puis 4 titres (14:00) et repere fixe a 20:00 : deborde de 4:00.
    let mut slots = vec![pick(0), pick(1), marker(2, 10 * MINUTE, 1)];
    slots.extend((3..7).map(pick));
    slots.push(marker(7, 20 * MINUTE, 1));
    let hour = compute(&slots, HOUR_MS, &NoFacts);
    assert_eq!(hour.slots[2].gap_ms, 3 * MINUTE);
    let gap = hour.segments.iter().find(|s| s.type_ == SegmentType::Gap).unwrap();
    assert_eq!(
        (gap.start_ms, gap.end_ms, gap.label.as_str()),
        (7 * MINUTE, 10 * MINUTE, "TROU 3:00")
    );
    assert_eq!(hour.slots[7].gap_ms, -4 * MINUTE);
    let over = hour.segments.iter().find(|s| s.type_ == SegmentType::Overrun).unwrap();
    assert_eq!((over.start_ms, over.end_ms), (20 * MINUTE, 24 * MINUTE));
    assert_eq!(hour.planned_ms, 20 * MINUTE, "l'heure fixe coupe : le curseur revient a 20:00");
    assert!(hour.is_under());
    assert_eq!(hour.balance_text(), "20:00 · écart −40:00");
    assert_eq!(hour.state_text(), "MANQUE 40:00");

    // Repere souple en retard : rien n'est coupe, le curseur ne recule pas.
    let soft = compute(&[pick(0), marker(1, MINUTE, 2)], HOUR_MS, &NoFacts);
    assert_eq!(soft.slots[1].gap_ms, -150_000);
    assert!(soft.segments.iter().all(|s| s.type_ != SegmentType::Overrun));
    assert_eq!(soft.planned_ms, 210_000);

    // Depassement de la cible : 18 titres de 3:30 = 63:00.
    let over = compute(&(0..18).map(pick).collect::<Vec<_>>(), HOUR_MS, &NoFacts);
    assert!(over.is_over());
    assert_eq!(over.balance_text(), "1:03:00 · écart +3:00");
    assert_eq!((over.state_text().as_str(), over.state_label()), ("DÉBORDE 3:00", "DÉBORDE"));
}

struct Sequences;

impl ClockFacts for Sequences {
    fn template_code(&self, id: i32) -> Option<String> {
        (id == 11).then(|| "JOURNEE".to_owned())
    }

    fn template_block_count(&self, id: i32, block: i32) -> Option<i32> {
        (id == 11).then_some(if block == 1 { 2 } else { 0 })
    }
}

#[test]
fn fill_stops_at_the_next_timed_slot_and_respects_max_items_templates_ad_breaks_and_hooks_are_estimated() {
    let template = |position, id, block| ClockSlotDto {
        music_template_id: Some(id),
        block,
        ..slot(position, ClockSlotKind::Template)
    };
    let slots = [
        ClockSlotDto {
            max_items: Some(2),
            source: cat(1),
            ..slot(0, ClockSlotKind::Fill)
        },
        ClockSlotDto {
            offset_ms: 15 * MINUTE,
            timing: 1,
            ..pick(1)
        },
        template(2, 11, 1),
        template(3, 99, 2),
        ClockSlotDto {
            max_items: Some(6),
            ..slot(4, ClockSlotKind::AdBreak)
        },
        slot(5, ClockSlotKind::AutoHook),
        ClockSlotDto {
            source: cat(1),
            ..slot(6, ClockSlotKind::Fill)
        },
    ];
    let hour = compute(&slots, HOUR_MS, &Sequences);
    let lengths: Vec<_> = hour.slots.iter().map(SlotPlan::length_ms).collect();
    assert_eq!(
        lengths[0],
        2 * DEFAULT_PICK_MS,
        "2 titres max, meme si l'heure fixe du titre suivant est plus loin"
    );
    assert_eq!(hour.slots[1].start_ms, 15 * MINUTE, "le titre a heure fixe part a son offset");
    assert_eq!(hour.slots[1].gap_ms, 15 * MINUTE - 2 * DEFAULT_PICK_MS);
    assert_eq!(lengths[2], 2 * DEFAULT_PICK_MS, "bloc 1 de JOURNEE = 2 categories");
    assert_eq!(lengths[3], DEFAULT_TEMPLATE_ITEMS * DEFAULT_PICK_MS, "sequence inconnue : 3 titres");
    assert_eq!(lengths[4], 6 * SPOT_MS);
    assert_eq!(lengths[5], 3 * HOOK_MS);
    assert_eq!(hour.slots[6].end_ms, HOUR_MS);
    let block = hour.segments.iter().find(|s| s.slot_index == 2).unwrap();
    assert_eq!(block.label, "JOURNEE · bloc 1 (2 titres)");
    assert!(hour.has_estimates());

    // Ecran sans duree cible : total ecrit, pas d'ecart.
    let slots = [
        ClockSlotDto {
            media_item_id: Some(5),
            ..slot(0, ClockSlotKind::Item)
        },
        ClockSlotDto {
            max_items: Some(4),
            ..slot(1, ClockSlotKind::AdBreak)
        },
        slot(2, ClockSlotKind::Fill),
    ];
    let break_ = compute(&slots, 0, &NoFacts);
    assert!(!break_.has_target());
    assert_eq!(
        break_.planned_ms,
        DEFAULT_ITEM_MS + 4 * SPOT_MS,
        "sans borne ni cible, le remplissage ne compte rien"
    );
    assert_eq!(break_.balance_text(), "2:30 planifié (écran sans durée cible)");
    assert_eq!(target_for(Some(&LogListDto::main(1))), HOUR_MS);
    assert_eq!(target_for(Some(&screen(7, "PUB15", "Écran", 15, 1, None))), 0);
    assert_eq!(target_for(Some(&screen(7, "PUB15", "Écran", 15, 1, Some(180_000)))), 180_000);
}

#[test]
fn summary_formats_and_clock_parsing() {
    let store = ProgrammingStore::new();
    let (std, matin) = (store.clock_of("STD"), store.clock_of("MATIN"));
    assert_eq!(clock_planner::summary(&std, None, &NoFacts), "6 créneaux · à l'heure");
    assert_eq!(
        clock_planner::detail(&std, None, &NoFacts),
        "≈ 1:00:00 planifié pour 1:00:00 (écart +0:00)"
    );
    assert_eq!(clock_planner::summary(&matin, None, &NoFacts), "horloge vide : aucun créneau");
    assert_eq!(clock(0), "00:00");
    assert_eq!(clock(75 * MINUTE + 5_000), "75:05", "une horloge se lit en minutes");
    assert_eq!(clock(-90_000), "01:30");
    assert_eq!(signed(-90_000), "−01:30");
    assert_eq!(signed(1_500), "+00:02");
    for (text, ms) in [
        ("12:30", Some(750_000)),
        ("15", Some(15 * MINUTE)),
        ("1:02:30", Some(3_750_000)),
        ("45s", Some(45_000)),
        ("12'30", Some(750_000)),
        ("", None),
        ("abc", None),
        ("-5", None),
    ] {
        assert_eq!(parse_clock(text), ms, "{text}");
    }
    let kinds = kinds();
    assert_eq!(kinds.len(), 9);
    assert!(
        kinds
            .iter()
            .all(|k| k.help.chars().count() > 20 && k.brush_key.starts_with("Brush."))
    );
}

#[test]
fn natures_use_the_glossary_names_one_colour_each_and_no_code_word() {
    let kinds = kinds();
    let labels: Vec<_> = kinds.iter().map(|k| k.label).collect();
    assert_eq!(
        labels,
        [
            "Titre tiré",
            "Élément fixe",
            "Bloc de séquence",
            "Repère horaire",
            "Remplissage",
            "Spots (bloc pub)",
            "Extraits à venir",
            "Écran (liste séparée)",
            "Voice track"
        ]
    );
    let shorts: Vec<_> = kinds.iter().map(|k| k.short).collect();
    assert_eq!(
        shorts,
        [
            "Titre",
            "Fixe",
            "Séquence",
            "Repère",
            "Remplissage",
            "Spots",
            "Extraits",
            "Écran",
            "Voix"
        ]
    );
    let mut colours: Vec<_> = kinds.iter().map(|k| k.brush_key).collect();
    colours.sort_unstable();
    colours.dedup();
    assert_eq!(colours.len(), kinds.len(), "une couleur par nature");
    for taken in ["Brush.Ready", "Brush.OnAir", "Brush.Danger"] {
        assert!(!colours.contains(&taken), "{taken}");
    }
    assert_eq!(info(ClockSlotKind::ListInsert).brush_key, "Brush.Type.Ad");
    for kind in kinds {
        let text = format!("{} {} {}", kind.label, kind.short, kind.help);
        assert!(wording::find_banned(&text).is_empty(), "{text}");
    }
    assert_eq!(TIMINGS.each_ref().map(|t| t.label), ["Enchaîné", "Heure fixe", "Heure souple"]);
    assert_eq!(time(15 * MINUTE), "15:00");
    assert_eq!(time(0), "0:00");
    assert_eq!(time(HOUR_MS), "1:00:00");
}

/// Des durees absurdes s'arretent aux bornes : le C#, lui, tournait et donnait une fin negative.
#[test]
fn absurd_lengths_stop_at_the_bounds() {
    let slots: Vec<_> = (0..4)
        .map(|position| ClockSlotDto {
            max_items: Some(i32::MAX),
            ..slot(position, ClockSlotKind::AdBreak)
        })
        .collect();
    let hour = compute(&slots, HOUR_MS, &NoFacts);
    assert!(hour.slots.iter().all(|slot| slot.start_ms >= 0 && slot.end_ms >= slot.start_ms));
    assert!(hour.is_over());
    for text in ["99999999", "99999999999999999999", "NaN", "Infinity", "9e30"] {
        assert_eq!(parse_clock(text).filter(|ms| *ms <= 24 * HOUR_MS), None, "{text}");
    }
}
