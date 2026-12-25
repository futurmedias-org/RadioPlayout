//! Memes donnees que le C# : `golden/demo_stores.json` porte les valeurs et les empreintes ecrites par un petit programme .NET qui joue les memes gestes, dans le meme ordre,
//! sur `DemoMediaStore`, `DemoMediaCueStore`, `DemoCueStore` et `DemoLogStore`.

use std::fmt::Write as _;
use std::sync::Arc;

use chrono::{Datelike, NaiveDate, TimeDelta, Utc};
use radio_client_core::cue_store::CueStore;
use radio_client_core::log_store::LogStore;
use radio_client_core::media_store::MediaStore;
use radio_client_core::{Result, block_on};
use radio_client_presentation::dotnet_random::DotnetRandom;
use radio_client_presentation::services::demo_cue_store::synthesize_peaks;
use radio_client_presentation::services::demo_log_store::{DemoLogOptions, DemoLogStore};
use radio_client_presentation::services::demo_media_cue_store::DemoMediaCueStore;
use radio_client_presentation::services::demo_media_store::{DemoMediaStore, guess_tags};
use radio_client_presentation::text_order::TextKey;
use radio_contracts::json::WEB;
use radio_contracts::*;
use serde::Serialize;
use serde_json::{Map, Value, json};

/// Empreinte FNV-1a d'un arbre JSON : l'ordre des noms compte, l'ecriture des nombres non.
struct Fnv(u64);

impl Fnv {
    fn of(value: &Value) -> String {
        let mut hash = Fnv(14_695_981_039_346_656_037);
        hash.walk(value);
        format!("{:016x}", hash.0)
    }

    fn add(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 = (self.0 ^ u64::from(*b)).wrapping_mul(1_099_511_628_211);
        }
    }

    fn text(&mut self, text: &str) {
        self.add(text.as_bytes());
        self.add(&[0]);
    }

    fn walk(&mut self, value: &Value) {
        match value {
            Value::Null => self.add(b"n"),
            Value::Bool(b) => self.add(if *b { b"t" } else { b"f" }),
            Value::Number(n) => {
                self.add(b"#");
                self.add(&n.as_f64().unwrap().to_le_bytes());
            }
            Value::String(s) => {
                self.add(b"\"");
                self.text(s);
            }
            Value::Array(items) => {
                self.add(b"[");
                items.iter().for_each(|v| self.walk(v));
                self.add(b"]");
            }
            Value::Object(fields) => {
                self.add(b"{");
                for (name, v) in fields {
                    self.text(name);
                    self.walk(v);
                }
                self.add(b"}");
            }
        }
    }
}

const RELATIVE: [&str; 7] = [
    "analyzedAt",
    "addedAt",
    "updatedAt",
    "lastPlayedAt",
    "lastPlayedAtUtc",
    "startedAtUtc",
    "endedAtUtc",
];
const STAMPS: [&str; 5] = ["generatedAtUtc", "editedAtUtc", "recordedAtUtc", "timeZone", "elapsedSeconds"];

/// Retire ce qui depend de l'instant du calcul ; `now` : les dates de la mediatheque deviennent des minutes.
fn normalized(value: &mut Value, now: Option<DateTime>) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(|v| normalized(v, now)),
        Value::Object(fields) => {
            for (name, v) in fields {
                if STAMPS.contains(&name.as_str()) {
                    *v = Value::Null;
                } else if let (Some(now), true, Some(text)) = (now, RELATIVE.contains(&name.as_str()), v.as_str()) {
                    let seconds = (DateTime::parse(text).unwrap() - now).as_seconds_f64();
                    *v = json!((seconds / 60.0).round_ties_even());
                } else if let Some(text) = v.as_str() {
                    // Minutes au-dela de l'heure : corrigees ici, voir `demo_log_store.rs`.
                    *v = if name == "detail" && text.starts_with("planifié ") {
                        Value::Null
                    } else {
                        json!(undated(text))
                    };
                } else {
                    normalized(v, now);
                }
            }
        }
        _ => {}
    }
}

/// « enregistré le 03/03 à 10:20 » → « enregistré ».
fn undated(text: &str) -> String {
    let Some(at) = text.find("enregistré le ") else {
        return text.to_owned();
    };
    let start = at + "enregistré".len();
    format!("{}{}", &text[..start], &text[start + " le 03/03 à 10:20".len()..])
}

fn tree(value: &(impl Serialize + ?Sized)) -> Value {
    serde_json::from_str(&WEB.to_string(value).unwrap()).unwrap()
}

struct Golden {
    expected: Map<String, Value>,
    now: DateTime,
    differences: Vec<String>,
}

impl Golden {
    fn put(&mut self, name: impl Into<String>, value: Value) {
        self.compare(name.into(), value, None);
    }

    fn dto(&mut self, name: impl Into<String>, value: &(impl Serialize + ?Sized)) {
        self.put(name, tree(value));
    }

    fn dated(&mut self, name: impl Into<String>, value: &impl Serialize) {
        self.compare(name.into(), tree(value), Some(self.now));
    }

    fn tried(&mut self, name: impl Into<String>, result: Result<impl Serialize>) {
        self.put(name, result.map_or_else(|e| json!({ "error": e.to_string() }), |v| tree(&v)));
    }

    fn compare(&mut self, name: String, mut value: Value, now: Option<DateTime>) {
        normalized(&mut value, now);
        let expected = self.expected.remove(&name).unwrap_or_else(|| panic!("{name} : pas de reference"));
        let hash = Fnv::of(&value);
        let same = match expected.as_str() {
            Some(reference) if reference.len() == 16 => reference == hash,
            _ => Fnv::of(&expected) == hash,
        };
        if !same {
            self.differences.push(name);
        }
    }
}

fn ids(page: &MediaPageDto) -> Value {
    json!(page.items.iter().map(|i| i.id).collect::<Vec<_>>())
}

#[test]
fn the_stores_hold_and_answer_exactly_what_the_csharp_ones_do() {
    let expected: Map<String, Value> = serde_json::from_str(include_str!("golden/demo_stores.json")).unwrap();
    let mut golden = Golden {
        expected,
        now: DateTime::utc_now(),
        differences: Vec::new(),
    };
    numbers_and_texts(&mut golden);
    block_on(media(&mut golden));
    block_on(log(&mut golden));
    assert!(
        golden.differences.is_empty(),
        "{} differences : {:?}",
        golden.differences.len(),
        golden.differences
    );
    assert!(
        golden.expected.is_empty(),
        "references jamais jouees : {:?}",
        golden.expected.keys()
    );
}

fn numbers_and_texts(g: &mut Golden) {
    let seeds = [0, 1, 7, 11, 42, -1, -7919, 7919, 104_729, i32::MAX, i32::MIN, 161_803_398];
    let random = seeds.map(|seed| {
        let mut r = DotnetRandom::new(seed);
        json!({
            "seed": seed,
            "next": [r.next(), r.next(), r.next()],
            "max": [r.next_max(40), r.next_max(12), r.next_max(1), r.next_max(0), r.next_max(i32::MAX)],
            "range": [r.next_range(3, 10), r.next_range(-5, 5), r.next_range(4, 4), r.next_range(i32::MIN, i32::MAX), r.next_range(-2, i32::MAX)],
            "double": [r.next_double(), r.next_double(), r.next_double()],
            "after500": (0..500).map(|_| r.next()).last(),
        })
    });
    g.put("random", json!(random));

    let letters = "àâäçéèêëîïôöùûüÿœæÀÂÄÇÉÈÊËÎÏÔÖÙÛÜŸŒÆ’‘“”«»—–…·°\u{a0}\u{202f}€";
    let mut chars: Vec<String> = (' '..='~').chain(letters.chars()).map(String::from).collect();
    chars.sort_by_cached_key(|c| TextKey::new(c));
    g.put("order", json!(chars.concat()));

    let words: Vec<String> = serde_json::from_value(g.expected["words"]["words"].clone()).unwrap();
    let mut pairs = String::new();
    for a in &words {
        for b in &words {
            let sign = match TextKey::new(a).cmp(&TextKey::new(b)) {
                std::cmp::Ordering::Less => '<',
                std::cmp::Ordering::Equal => '=',
                std::cmp::Ordering::Greater => '>',
            };
            write!(pairs, "{sign}").unwrap();
        }
    }
    g.put("words", json!({ "words": words, "pairs": pairs }));

    let peaks = [(7919, 185_000), (42 * 7919, 200_000), (104_729, 8_000), (-7919, 10), (3, 60_019)].map(|(seed, ms)| {
        let peaks = synthesize_peaks(seed, ms);
        json!([seed, ms, peaks.len(), Fnv::of(&json!(peaks)), peaks[peaks.len() / 2]])
    });
    g.put("peaks", json!(peaks));
}

async fn media(g: &mut Golden) {
    let files = ["/demo/a.wav", "/demo/b.mp3", "/demo/c.flac"].map(String::from);
    let m = DemoMediaStore::new(&files, None);
    let page = |query: MediaQueryDto| {
        let m = &m;
        async move { m.page(&query).await.unwrap() }
    };
    let first = m.detail(1).await.unwrap().unwrap();
    g.now = first.analyzed_at.unwrap() + TimeDelta::days(30);
    g.dto("media.categories", &m.categories().await.unwrap());
    g.dto("media.tree", &m.tree().await.unwrap());
    for id in 1..=54 {
        g.dated(format!("media.detail.{id}"), &m.detail(id).await.unwrap());
    }
    for id in (1..=54).step_by(5) {
        g.dated(format!("media.history.{id}"), &m.history(id, 100).await.unwrap());
    }
    let plain = Arc::new(DemoMediaStore::default());
    g.dto("media.plainFile", &plain.detail(5).await.unwrap().unwrap().file_path);
    for order in ["", "title", "year", "added", "lastplayed", "duration", "album", "kind"] {
        for (descending, label) in [(false, "False"), (true, "True")] {
            let query = MediaQueryDto {
                order_by: Some(order.to_owned()),
                descending,
                take: 100,
                filter: Some("all".to_owned()),
                ..Default::default()
            };
            g.put(format!("media.page.{order}.{label}"), ids(&page(query).await));
        }
    }
    let search = MediaQueryDto {
        text: Some("ÉTÉ  a".to_owned()),
        take: 5,
        ..Default::default()
    };
    g.dated("media.page.search", &page(search).await);
    g.dated(
        "media.page.skip",
        &page(MediaQueryDto {
            skip: 20,
            take: 7,
            kind: Some(ItemKind::Music),
            ..Default::default()
        })
        .await,
    );
    g.put(
        "media.page.category",
        ids(&page(MediaQueryDto {
            category_id: Some(10),
            ..Default::default()
        })
        .await),
    );
    g.put(
        "media.page.folder",
        ids(&page(MediaQueryDto {
            folder_id: Some(1),
            ..Default::default()
        })
        .await),
    );
    g.put(
        "media.page.folder2",
        ids(&page(MediaQueryDto {
            folder_id: Some(2),
            ..Default::default()
        })
        .await),
    );

    // Gestes
    for (name, chosen, remove) in [
        ("media.secondary", vec![1, 2, 3, 40, 999, 2], false),
        ("media.secondary.again", vec![1, 2, 3], false),
        ("media.secondary.remove", vec![1, 2, 3], true),
        ("media.secondary.add", vec![1, 3, 9], false),
    ] {
        g.tried(
            name,
            m.set_secondary_category(&MediaCategoryMembershipRequest {
                ids: chosen,
                category_id: 2,
                remove,
            })
            .await,
        );
    }
    g.tried("media.categories.after", m.categories().await);
    g.tried("media.tree.after", m.tree().await);
    let to = |chosen: &[i64], category: i32, folder: Option<i32>, from: Option<i32>| MediaMoveRequest {
        ids: chosen.to_vec(),
        category_id: Some(category),
        folder_id: folder,
        from_folder_id: from,
        ..Default::default()
    };
    g.tried("media.move", m.move_media(&to(&[1, 3, 40, 5, 777], 2, Some(1), None)).await);
    g.tried("media.move.kind", m.move_media(&to(&[1, 3, 9], 5, None, None)).await);
    let moved = m.move_media(&to(&[9, 12, 4], 3, Some(2), Some(1))).await.unwrap();
    g.dto("media.move.folders", &moved);
    g.tried("media.undo", m.undo_move(&moved.undo.unwrap()).await);
    g.tried(
        "media.move.ask",
        m.move_media(&to(&(1..=54).collect::<Vec<_>>(), 2, None, None)).await,
    );
    g.tried("media.move.unknown", m.move_media(&to(&[1], 99, None, None)).await);
    let query = MediaQueryDto {
        category_id: Some(2),
        include_secondary: true,
        take: 100,
        ..Default::default()
    };
    g.put("media.page.after", ids(&page(query).await));
    g.tried("media.folder.create", m.create_folder(" Noël ", Some(1)).await);
    g.tried("media.folder.create2", m.create_folder("Cadeaux", Some(3)).await);
    g.tried("media.folder.dup", m.create_folder("noël", Some(1)).await);
    g.tried("media.folder.slash", m.create_folder("a/b", None).await);
    g.tried("media.folder.move", m.move_folder(3, Some(2), false).await);
    g.tried("media.folder.itself", m.move_folder(3, Some(4), false).await);
    g.tried("media.folder.unknown", m.move_folder(33, Some(4), false).await);
    g.tried("media.folder.root", m.move_folder(4, None, false).await);
    g.tried("media.folder.delete", m.delete_folder(2).await);
    g.dto("media.folders", &m.folders());
    g.tried(
        "media.delete.ask",
        m.delete(&MediaDeleteRequest {
            ids: vec![6, 7, 500],
            confirmed: false,
        })
        .await,
    );
    m.configure(|o| _ = o.delete_refusals.insert(7, "est à l'antenne".to_owned()));
    g.tried(
        "media.delete",
        m.delete(&MediaDeleteRequest {
            ids: vec![6, 7, 500, 6],
            confirmed: true,
        })
        .await,
    );
    let xmas = CategoryCreateRequest {
        code: "xmas".to_owned(),
        name: Some(" Noël ".to_owned()),
        kind: ItemKind::Jingle,
        color: Some("#aabbcc".to_owned()),
    };
    g.tried("media.category.create", m.create_category(&xmas).await);
    g.tried(
        "media.category.dup",
        m.create_category(&CategoryCreateRequest {
            code: "XMAS".to_owned(),
            ..Default::default()
        })
        .await,
    );
    g.tried("media.category.delete", m.delete_category(15).await);
    g.tried("media.category.blocked", m.delete_category(3).await);
    g.tried("media.category.unknown", m.delete_category(77).await);
    let names = [
        "Dua_Lipa - Houdini.mp3",
        "a.b - c.d.wav",
        "sansTiret.flac",
        " - x.mp3",
        "dossier/Artiste - Titre - Suite.mp3",
        ".wav",
        "a -  .mp3",
    ];
    g.put(
        "media.tags",
        json!(names.map(|name| {
            let (artist, title) = guess_tags(name);
            [name.to_owned(), artist, title]
        })),
    );

    let cues = DemoMediaCueStore::new(plain);
    g.dto("cues.1", &cues.get(1).await.unwrap());
    g.dto("cues.37", &cues.get(37).await.unwrap());
    let manual = ManualCuesDto {
        cue_in_ms: Some(500),
        no_intro: Some(true),
        ..Default::default()
    };
    g.tried("cues.save", cues.save(1, &manual).await);
    g.tried(
        "cues.save.bad",
        cues.save(
            1,
            &ManualCuesDto {
                cue_in_ms: Some(5000),
                cue_out_ms: Some(100),
                ..Default::default()
            },
        )
        .await,
    );
    g.tried("cues.save.unknown", cues.save(9999, &ManualCuesDto::default()).await);
}

/// Gestes sur une heure du log, les lignes designees par leur place.
struct Hours<'a> {
    store: &'a DemoLogStore,
    day: DateTime,
}

impl Hours<'_> {
    fn at(&self, hour: i64) -> DateTime {
        self.day + TimeDelta::hours(hour)
    }

    async fn get(&self, hour: i64) -> LogHourDto {
        self.store.get_hours(1, self.at(hour), self.at(hour + 1)).await.unwrap().remove(0)
    }

    async fn id(&self, hour: i64, index: usize) -> i64 {
        self.get(hour).await.entries[index].id
    }

    async fn first(&self, hour: i64, wanted: impl Fn(&LogEntryDto) -> bool) -> usize {
        self.get(hour).await.entries.iter().position(wanted).unwrap()
    }

    async fn first_id(&self, hour: i64, wanted: impl Fn(&LogEntryDto) -> bool) -> i64 {
        let index = self.first(hour, wanted).await;
        self.id(hour, index).await
    }
}

fn request(from: DateTime, to: DateTime, keep_manual: bool, seed: i32, log_list_id: i32) -> GenerationRequestDto {
    GenerationRequestDto {
        from_utc: from,
        to_utc: to,
        keep_manual,
        seed: Some(seed),
        log_list_id,
        all_lists: Some(false),
        ..Default::default()
    }
}

fn cues(segue_ms: i32, fade_out_ms: Option<i32>) -> CuePointsDto {
    CuePointsDto {
        segue_ms: Some(segue_ms),
        fade_out_ms,
        ..Default::default()
    }
}

fn template(id: i32, code: &str, name: &str, slots: &[(i32, i32, i32)]) -> MusicTemplateDto {
    let slot = |(position, category, block): &(i32, i32, i32)| MusicTemplateSlotDto {
        position: *position,
        source: PickSourceDto {
            category_id: Some(*category),
            ..Default::default()
        },
        block: *block,
        ..Default::default()
    };
    MusicTemplateDto {
        id,
        station_id: 1,
        code: code.to_owned(),
        name: name.to_owned(),
        slots: slots.iter().map(slot).collect(),
        ..Default::default()
    }
}

/// Dates de campagne en jours depuis le lundi de cette semaine.
fn campaigns(list: &[AdCampaignDto]) -> Value {
    let today = Utc::now().date_naive();
    let monday = today - TimeDelta::days(today.weekday().num_days_from_monday().into());
    let mut value = tree(list);
    for (c, dto) in value.as_array_mut().unwrap().iter_mut().zip(list) {
        c["startDate"] = json!((dto.start_date - monday).num_days());
        c["endDate"] = json!((dto.end_date - monday).num_days());
    }
    value
}

async fn log(g: &mut Golden) {
    let s = &DemoLogStore::with_options(
        7,
        DemoLogOptions {
            current_user: "alice".to_owned(),
            voice_file_path: Some("/vt/lisible.wav".to_owned()),
            time_zone: TimeZone::UTC,
            ..Default::default()
        },
    );
    g.tried("log.lists", s.get_lists(1).await);
    g.tried("log.clocks", s.get_clocks(1).await);
    g.tried("log.grid0", s.get_grid(1, 0).await);
    g.tried("log.grid1", s.get_grid(1, 1).await);
    g.tried("log.exceptions", s.get_exceptions(1, 0).await);
    g.tried("log.rules", s.get_rules(1).await);
    g.tried("log.categoryRules", s.get_category_rules(1).await);
    g.tried("log.templates", s.get_templates(1).await);
    g.tried("log.categories", s.get_categories(1).await);
    g.put("log.campaigns", campaigns(&s.get_campaigns(1, false).await.unwrap()));
    g.put("log.campaigns.ended", campaigns(&s.get_campaigns(1, true).await.unwrap()));

    let day = DateTime::utc(2031, 3, 3, 0, 0, 0);
    let past = Hours {
        store: s,
        day: DateTime::utc(2025, 1, 7, 0, 0, 0),
    };
    let hours = Hours { store: s, day };
    let at = |hour: i64| hours.at(hour);
    // Heures tirees avec une graine : tout un jour a venir, une demi-journee passee (chargee).
    g.tried("log.generate.future", s.generate_with(1, &request(day, at(24), true, 42, 0)).await);
    g.tried(
        "log.generate.past",
        s.generate_with(1, &request(past.at(6), past.at(13), true, 7, 0)).await,
    );
    for i in 0..24 {
        g.dto(format!("log.hour.{i}"), &hours.get(i).await);
    }
    for i in 6..13 {
        g.dto(format!("log.past.{i}"), &past.get(i).await);
    }
    g.tried("log.generate.again", s.generate_with(1, &request(day, at(24), true, 43, 0)).await);
    g.tried("log.screens", s.generate_with(1, &request(day, at(24), false, 42, 1)).await);
    g.tried("log.screens.hours", s.get_hours_of(1, day, at(24), 1).await);
    g.tried("log.preview", s.preview_generation(1, day, at(8 * 24), 0).await);
    g.tried("log.preview.1", s.preview_generation(1, at(-3), at(24), 1).await);
    g.tried("log.report", s.campaign_report(1, 1, day, at(48)).await);

    for i in (0..24).step_by(3) {
        edits(g, s, &hours, i).await;
    }

    // Voix preparees
    let monday = NaiveDate::from_ymd_opt(2031, 3, 3).unwrap();
    let old = NaiveDate::from_ymd_opt(2025, 1, 7).unwrap();
    g.tried("log.voices", s.get_voice_track_schedule(1, monday, 2).await);
    g.tried("log.voices.past", s.get_voice_track_schedule(1, old, 1).await);
    g.tried("log.voices.bad", s.get_voice_track_schedule(1, old, 15).await);
    let slot = hours.first_id(10, LogEntryDto::is_empty_voice_slot).await;
    let fill = |media_item_id, previous: CuePointsDto, duck| VoiceSlotFillRequest {
        media_item_id,
        previous_cues: Some(previous),
        duck,
    };
    let first = fill(88, cues(100_000, Some(1500)), Some(VoiceDuckDto::default()));
    g.tried("log.slot.fill", s.fill_voice_slot(1, slot, &first).await);
    g.tried(
        "log.slot.refill",
        s.fill_voice_slot(1, slot, &fill(89, cues(5_000, None), None)).await,
    );
    g.tried("log.voices.filled", s.get_voice_track_schedule(1, monday, 1).await);
    g.tried("log.slot.locked", s.generate_with(1, &request(at(10), at(11), true, 1, 0)).await);
    g.tried("log.slot.clear", s.clear_voice_slot(1, slot).await);
    g.tried("log.slot.none", s.clear_voice_slot(1, hours.id(10, 0).await).await);
    g.tried(
        "log.slot.past",
        s.clear_voice_slot(1, past.first_id(8, LogEntryDto::is_voice_slot).await).await,
    );

    // Heure chargee
    s.mark_loaded(at(13));
    g.tried("log.loaded.regen", s.regenerate_loaded_hour(1, at(13), false, None).await);
    g.tried(
        "log.loaded.regenBad",
        s.regenerate_loaded_hour(1, at(13), true, Some("autre")).await,
    );
    g.tried("log.loaded.regenPlanned", s.regenerate_loaded_hour(1, at(14), false, None).await);
    g.tried("log.loaded.regenNone", s.regenerate_loaded_hour(1, at(40), false, None).await);
    g.tried("log.loaded.regenPast", s.regenerate_loaded_hour(1, past.at(7), false, None).await);
    g.tried("log.loaded.reloadNothing", s.reload_loaded_hour(1, at(13), false, None).await);
    g.tried("log.loaded.edit", s.remove_entry(1, hours.id(13, 1).await).await);
    g.tried("log.loaded.reload", s.reload_loaded_hour(1, at(13), false, None).await);
    g.tried("log.loaded.reloadBad", s.reload_loaded_hour(1, at(13), true, Some("x")).await);
    g.tried(
        "log.loaded.reloadYes",
        s.reload_loaded_hour(1, at(13), true, Some("demo-reload-2")).await,
    );
    g.dto("log.loaded.hour", &hours.get(13).await);
    g.tried("log.loaded.screen", s.remove_screen_from_hour(1, at(13), 1).await);
    g.tried("log.loaded.freeBefore", s.set_hour_free(1, at(12), true).await);
    g.tried("log.loaded.free", s.set_hour_free(1, at(13), true).await);
    g.tried("log.loaded.freePast", s.set_hour_free(1, past.at(7), true).await);
    let chosen = [hours.id(13, 1).await, hours.id(14, 3).await, hours.id(14, 0).await];
    g.tried("log.loaded.bulk", s.remove_entries(1, &chosen).await);

    // Ecrans dans leur liste
    let spots = s.get_hours_of(1, at(16), at(17), 1).await.unwrap().remove(0).entries;
    g.tried("log.bulk.screen", s.remove_entries(1, &[spots[2].id, spots[1].id]).await);
    g.tried("log.export.m3u", s.export_hour(1, at(16), "M3U", 0).await);
    g.tried("log.export.xml", s.export_hour(1, at(16), "xml", 0).await);
    g.tried("log.export.none", s.export_hour(1, at(16), "xml", 2).await);
    g.tried("log.import", s.import_hour(1, at(30), "#EXTM3U\na.mp3\n\nb.mp3\n #c\n <x", 0).await);
    g.tried(
        "log.import.xml",
        s.import_hour(1, at(31), " <LogHour><Entry a/><Entry b/><Entry/></LogHour>", 2)
            .await,
    );
    g.tried("log.import.empty", s.import_hour(1, at(30), "#rien", 0).await);
    reference(g, s, day).await;
}

async fn edits(g: &mut Golden, s: &DemoLogStore, hours: &Hours<'_>, i: i64) {
    let at = hours.at(i);
    let name = |what: &str| format!("log.edit.{i}.{what}");
    let music = |e: &LogEntryDto| e.kind == ItemKind::Music;
    let in_screen = |list: i32| move |e: &LogEntryDto| e.screen_list_id == Some(list);
    let lines = hours.get(i).await.entries.len();
    g.tried(name("replace"), s.replace_entry(1, hours.id(i, 3).await).await);
    g.tried(name("removeTop"), s.remove_entry(1, hours.id(i, 0).await).await);
    g.tried(name("moveDown"), s.move_entry(1, hours.id(i, 0).await, 9).await);
    g.tried(name("moveUp"), s.move_entry(1, hours.id(i, lines - 2).await, 4).await);
    g.tried(
        name("moveSoft"),
        s.move_entry(1, hours.first_id(i, |e| e.timing == 2).await, i32::MAX).await,
    );
    g.tried(name("insert"), s.insert_entry(1, at, 5, 123_457).await);
    g.tried(name("insertEnd"), s.insert_entry(1, at, i32::MAX, -9).await);
    g.tried(name("screenLine"), s.remove_entry(1, hours.first_id(i, in_screen(1)).await).await);
    let overlay = |offset_ms| VoiceOverlayDto {
        media_item_id: Some(5),
        file_path: "/v.wav".to_owned(),
        title: "VT x".to_owned(),
        duration_ms: 9000,
        cue_in_ms: 100,
        cue_out_ms: 8900,
        offset_ms,
        ..Default::default()
    };
    g.tried(
        name("overlay"),
        s.set_overlay(1, hours.first_id(i, music).await, Some(&overlay(20_000))).await,
    );
    g.tried(
        name("overlayBad"),
        s.set_overlay(1, hours.first_id(i, music).await, Some(&overlay(2_000_000))).await,
    );
    g.tried(name("overlayOff"), s.set_overlay(1, hours.first_id(i, music).await, None).await);
    let track = VoiceTrackDto {
        media_item_id: 77,
        file_path: "/vt/77.wav".to_owned(),
        duration_ms: 12_000,
        cues: CuePointsDto {
            cue_in_ms: 100,
            cue_out_ms: Some(11_900),
            ..cues(11_000, Some(500))
        },
        recorded_at_utc: hours.day,
        recorded_by: "alice".to_owned(),
        title: "VT neuf".to_owned(),
    };
    let anchor = hours.first_id(i, |e| e.timing != 0).await;
    g.tried(name("vtBefore"), s.insert_voice_track(1, anchor, true, &track, None, None).await);
    let duck = VoiceDuckDto {
        duck_db: -9.0,
        down_ms: 300,
        up_ms: 600,
    };
    let anchor = hours.first_id(i, music).await;
    g.tried(
        name("vtAfter"),
        s.insert_voice_track(1, anchor, false, &track, Some(&cues(150_000, Some(2500))), Some(&duck))
            .await,
    );
    for position in (0..26).step_by(5) {
        g.tried(
            name(&format!("previewScreen.{position}")),
            s.preview_screen_move(1, at, 1, position).await,
        );
    }
    let second = hours.first(i, in_screen(1)).await + 1;
    g.tried(
        name("screenOff"),
        s.remove_screen_line_from_hour(1, at, 1, hours.id(i, second).await).await,
    );
    let version = Some(hours.get(i).await.version);
    g.tried(
        name("screenMove"),
        s.move_screen_in_hour(1, at, 1, 3, version, ScreenMoveTiming::Ask).await,
    );
    g.tried(
        name("screenMoveOld"),
        s.move_screen_in_hour(1, at, 1, 3, Some(1), ScreenMoveTiming::Ask).await,
    );
    g.tried(
        name("fixScreen"),
        s.move_screen_in_hour(1, at, 2, 0, None, ScreenMoveTiming::KeepFixed).await,
    );
    g.tried(name("screenGone"), s.remove_screen_from_hour(1, at, 1).await);
    let screen = hours.first(i, in_screen(2)).await;
    let mut chosen = Vec::new();
    for index in [4, 5, 0, screen] {
        chosen.push(hours.id(i, index).await);
    }
    chosen.push(424_242);
    g.tried(name("bulk"), s.remove_entries(1, &chosen).await);
    g.tried(name("free"), s.set_hour_free(1, at, true).await);
    g.tried(name("unfree"), s.set_hour_free(1, at, false).await);
}

async fn reference(g: &mut Golden, s: &DemoLogStore, day: DateTime) {
    let list = LogListDto {
        station_id: 1,
        code: "NEW".to_owned(),
        name: "Neuve".to_owned(),
        sort_order: 3,
        ..Default::default()
    };
    g.tried("ref.list.save", s.save_list(&list).await);
    g.tried("ref.list.delete", s.delete_list(1, 0).await);
    g.tried("ref.clock.delete", s.delete_clock(1, 1).await);
    let slot = |position, kind, label: &str, music_template_id| ClockSlotDto {
        position,
        kind,
        label: Some(label.to_owned()),
        music_template_id,
        ..Default::default()
    };
    let clock = |code: &str, name: &str, slots: Vec<ClockSlotDto>| ClockDto {
        station_id: 1,
        code: code.to_owned(),
        name: name.to_owned(),
        slots,
        ..Default::default()
    };
    let slots = vec![
        slot(5, ClockSlotKind::Condition, "C", None),
        slot(2, ClockSlotKind::Template, "T", Some(3)),
    ];
    g.tried("ref.clock.save", s.save_clock(&clock(" noël ", "Noël", slots)).await);
    g.tried("ref.clock.same", s.save_clock(&clock("std", "Autre", Vec::new())).await);
    g.tried("ref.clocks", s.get_clocks(1).await);
    g.tried("ref.templates", s.get_templates(1).await);
    g.tried("ref.template.delete", s.delete_template(1, 3).await);
    g.tried(
        "ref.template.save",
        s.save_template(&template(0, "éte", "Été", &[(3, 1, 2), (1, 1, 2), (9, 2, 1)]))
            .await,
    );
    g.tried("ref.template.gone", s.save_template(&template(99, "X", "X", &[(3, 1, 2)])).await);
    g.tried("ref.template.deleteOk", s.delete_template(1, 4).await);
    let cell = |rotation: &str, music_template_id| GridAssignmentDto {
        day_of_week: 1,
        hour: 1,
        clock_id: 1,
        rotation: rotation.to_owned(),
        log_list_id: 0,
        music_template_id,
    };
    g.tried("ref.grid.bad", s.set_grid(1, &[cell("zzz", None)]).await);
    g.tried("ref.grid.seq", s.set_grid(1, &[cell("default", Some(55))]).await);
    let date = |y, m, d| NaiveDate::from_ymd_opt(y, m, d).unwrap();
    let exception = GridExceptionDto {
        date: date(2026, 12, 25),
        clock_id: 2,
        ..Default::default()
    };
    g.tried("ref.exception.add", s.add_exception(1, &exception).await);
    g.tried("ref.exceptions", s.get_exceptions(1, 0).await);
    let campaign = |end_date| AdCampaignDto {
        station_id: 1,
        name: "X".to_owned(),
        media_item_id: 4,
        start_date: date(2026, 2, 2),
        end_date,
        priority: 1,
        is_active: true,
        ..Default::default()
    };
    g.tried("ref.campaign.bad", s.save_campaign(&campaign(date(2026, 2, 1))).await);
    g.tried("ref.campaign.save", s.save_campaign(&campaign(date(2026, 2, 3))).await);
    g.tried("ref.campaign.report", s.campaign_report(1, 9, day, day).await);
}
