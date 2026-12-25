//! Fichiers et messages JSON (`JsonSections.cs`), au caractere pres.

use radio_automation::cartwall::{CartCell, CartwallLayout, CartwallMode};
use radio_automation::playlist_dto_mapping::{from_dto, to_dto};
use radio_automation::remote::{ConsoleDriver, ConsoleFraming, ConsoleMapping, ConsoleMappingFile};
use radio_contracts::{VoiceDuckDto, VoiceOverlayDto, json};

use crate::common::sim_t0;
use crate::console::{mapping_of, rule};
use crate::draws::{cues, entry, kind, status};
use crate::lines::{Lines, Rng, esc, esc_file, or_dash, unesc};

const LABELS: [&str; 8] = [
    "",
    "Météo",
    "Jingle \"été\"",
    "<b>&'</b>",
    "C:\\son\\a.wav",
    "🎵",
    "ligne\nsuite",
    "\u{2028}é\u{7f}\0",
];

fn label(r: &mut Rng) -> String {
    r.pick(&LABELS).to_owned()
}

fn layout(r: &mut Rng) -> CartwallLayout {
    let (pages, columns, rows) = (r.below(4), r.range(1, 6), r.range(1, 4));
    let mut l = CartwallLayout::with_pages(pages as usize, columns, rows);
    l.mode = CartwallMode::from_value(r.below(2));
    l.default_fade_out_ms = r.range(0, 2000);
    for (i, page) in l.pages.iter_mut().enumerate() {
        page.id = format!("p{i}");
        if r.one(3) {
            page.name = label(r);
        }
        for _ in 0..r.below(5) {
            let (index, duration_ms) = (r.below(page.capacity() + 2), r.range(0, 5000));
            let text = label(r);
            let file_path = (!r.one(4)).then(|| label(r) + ".wav");
            let media_item_id = (!r.one(2)).then(|| r.range(1, 100_000).into());
            let cues = cues(r, duration_ms);
            page.set(CartCell {
                index,
                label: text,
                color: r.pick(&["#7A8A99", "red"]).to_owned(),
                file_path,
                media_item_id,
                duration_ms,
                cues,
                fade_out_ms: r.range(0, 900),
                r#loop: r.one(2),
                kind: kind(r),
                media_title: (!r.one(2)).then(|| label(r)),
            });
        }
    }
    l
}

fn mapping(r: &mut Rng) -> ConsoleMapping {
    let mut m = mapping_of(ConsoleMappingFile {
        driver: ConsoleDriver::from_value(r.below(2)),
        host: r.pick(&["192.168.1.50", "", " console.lan ", "é"]).to_owned(),
        port: r.range(0, 70_000),
        framing: ConsoleFraming::from_value(r.below(3)),
        capture_enabled: r.one(2),
        ..Default::default()
    });
    for _ in 0..r.below(5) {
        let id = format!("r{}", r.below(4));
        m.rules.push(rule(r, id));
    }
    m
}

/// Un identifiant cree a la lecture est tire au sort.
fn hide_new_id(json: &str, id: &mut String) {
    if !json.contains(&format!("\"{id}\"")) {
        *id = "NOUVEAU".to_owned();
    }
}

#[test]
fn json_files() {
    let mut o = Lines::open("json");
    let r = &mut Rng::new(21);
    for _ in 0..40 {
        o.add(format!("cartwall\t{}", esc_file(&layout(r).to_json())));
    }
    for _ in 0..40 {
        o.add(format!("console\t{}", esc_file(&mapping(r).to_json())));
    }
    for json in o.inputs("lire cartwall\t", "\t") {
        let json = unesc(&json);
        let back = match CartwallLayout::from_json(&json) {
            Ok(mut l) => {
                for page in &mut l.pages {
                    hide_new_id(&json, &mut page.id);
                }
                l.to_json()
            }
            Err(e) if e.0.starts_with("cartwall : ") => e.0,
            Err(_) => "ERREUR".to_owned(), // texte de la bibliotheque JSON : seul le refus compte
        };
        o.add(format!("lire cartwall\t{}\t{}", esc(&json), esc_file(&back)));
    }
    for json in o.inputs("lire console\t", "\t") {
        let json = unesc(&json);
        let back = ConsoleMapping::parse(&json).map(|mut m| {
            for rule in &mut m.rules {
                hide_new_id(&json, &mut rule.id);
            }
            m.to_json()
        });
        o.add(format!(
            "lire console\t{}\t{}",
            esc(&json),
            esc_file(&back.unwrap_or("ERREUR".to_owned()))
        ));
    }
    for i in -2..27 {
        o.add(format!("touche\t{i}\t{}", or_dash(CartwallLayout::hotkey_for(i))));
    }
    o.finish();
}

/// Ligne de playlist : ecrite pour le reseau, relue, reecrite.
#[test]
fn playlist_messages() {
    let mut o = Lines::open("dto");
    let r = &mut Rng::new(22);
    for _ in 0..120 {
        let id = r.range(1, 1000).into();
        let status = status(r);
        let mut e = entry(r, id, sim_t0(), status);
        if r.one(3) {
            e.overlay = Some(VoiceOverlayDto {
                media_item_id: (!r.one(2)).then_some(7),
                file_path: "/v.wav".to_owned(),
                title: "voix".to_owned(),
                duration_ms: 5000,
                cue_in_ms: 100,
                cue_out_ms: 4000,
                offset_ms: r.range(0, 50_000),
                duck_db: f64::from(r.range(-60, 0)) / 4.0,
                duck_down_ms: 200,
                duck_up_ms: 300,
                gain_db: 1.5,
            });
        }
        if r.one(3) {
            e.duck = Some(VoiceDuckDto {
                duck_db: f64::from(r.range(-60, 0)) / 4.0,
                down_ms: 100,
                up_ms: 400,
            });
        }
        let dto = to_dto(&e);
        let text = json::WEB.to_string(&dto).unwrap();
        let read = json::WEB.from_str(&text).unwrap();
        assert_eq!(dto, read, "relecture");
        let back = to_dto(&from_dto(&read));
        o.add(text);
        o.add(if back == dto {
            "identique".to_owned()
        } else {
            json::WEB.to_string(&back).unwrap()
        });
    }
    o.finish();
}
