//! Memes comptes que le vrai `ClockPlanner` (`golden/clock_planner.jsonl`, 250 horloges tirees au hasard, `tools/reference-clocks`), et memes lectures
//! des heures tapees a la main (`golden/clock_text.jsonl`).

use radio_client_presentation::view_models::{
    self,
    clock_planner::{self, ClockFacts, NoFacts},
};
use radio_contracts::{ClockDto, ClockSlotDto, DateTime, LogListDto, json};
use serde_json::{Value, json};

/// Ce que le poste sait des elements, des categories, des sequences et des ecrans.
struct Facts<'a> {
    known: &'a Value,
    hour: Option<DateTime>,
}

impl Facts<'_> {
    fn text(&self, list: &str, id: i64, name: &str) -> Option<String> {
        Some(self.field(list, id, name)?.as_str()?.to_owned())
    }

    fn int(&self, list: &str, id: i64, name: &str) -> Option<i32> {
        Some(self.field(list, id, name)?.as_i64()? as i32)
    }

    fn field(&self, list: &str, id: i64, name: &str) -> Option<&Value> {
        self.known.get(list)?.as_array()?.iter().find(|row| row["id"] == id)?.get(name)
    }
}

impl ClockFacts for Facts<'_> {
    fn item_duration(&self, id: i64) -> Option<i32> {
        self.int("items", id, "durationMs")
    }

    fn item_title(&self, id: i64) -> Option<String> {
        self.text("items", id, "title")
    }

    fn category_average(&self, id: i32) -> Option<i32> {
        self.int("categories", id.into(), "averageMs")
    }

    fn category_code(&self, id: i32) -> Option<String> {
        self.text("categories", id.into(), "code")
    }

    fn category_color(&self, id: i32) -> Option<String> {
        self.text("categories", id.into(), "color")
    }

    fn template_code(&self, id: i32) -> Option<String> {
        self.text("sequences", id.into(), "code")
    }

    fn template_block_count(&self, id: i32, block: i32) -> Option<i32> {
        let count = self.field("sequences", id.into(), "blocks")?.get(block as usize - 1)?;
        Some(count.as_i64()? as i32)
    }

    fn screen_list(&self, id: i32) -> Option<(String, Option<i32>)> {
        let name = self.text("screens", id.into(), "name")?;
        Some((name, self.int("screens", id.into(), "targetMs")))
    }

    fn condition_hour(&self) -> Option<DateTime> {
        self.hour
    }
}

#[test]
fn clocks_are_counted_like_the_csharp_planner() {
    let mut lines = include_str!("../golden/clock_planner.jsonl").lines();
    let known: Value = serde_json::from_str(lines.next().unwrap()).unwrap();
    let mut count = 0;
    for line in lines {
        count += 1;
        let case: Value = serde_json::from_str(line).unwrap();
        let int = |name: &str| case[name].as_i64().unwrap() as i32;
        let slots: Vec<ClockSlotDto> = json::from_str(&case["slots"].to_string()).unwrap();
        let named: Option<LogListDto> = case.get("named").map(|list| json::from_str(&list.to_string()).unwrap());
        let facts = Facts {
            known: if case["known"] == true { &known } else { &Value::Null },
            hour: case
                .get("hour")
                .map(|hour| DateTime::local(2024, 1, 7, 0, 0, 0).add_ms(hour.as_i64().unwrap() * 3_600_000)),
        };
        let target = int("target");
        let plan = clock_planner::compute(&slots, target, &facts);
        let mut ordered = slots.clone();
        ordered.sort_by_key(|slot| slot.position);
        let clock = ClockDto {
            id: 1,
            station_id: 1,
            code: "TEST".to_owned(),
            name: "Test".to_owned(),
            slots,
            log_list_id: int("list"),
            ..ClockDto::default()
        };
        let segments = plan.segments.iter().map(|s| {
            json!([
                format!("{:?}", s.type_),
                s.slot_index,
                s.kind.value(),
                s.start_ms,
                s.end_ms,
                s.label,
                s.color_hex,
                s.brush_key,
                s.is_estimated,
                s.timing,
                s.length_ms(),
                s.tooltip()
            ])
        });
        let plans = plan.slots.iter();
        let judged = clock_planner::judge(&ordered, target, facts.hour).into_iter();
        let shifts = ordered
            .iter()
            .map(|s| clock_planner::case_shifts(s.branches.as_deref(), int("from"), int("to")));
        let own = json!({
            "segments": segments.collect::<Vec<_>>(),
            "plans": plans.map(|p| json!([p.start_ms, p.end_ms, p.is_estimated, p.gap_ms, p.length_ms()])).collect::<Vec<_>>(),
            "planned": plan.planned_ms,
            "texts": [
                plan.balance_text(),
                plan.state_label().to_owned(),
                plan.state_text(),
                clock_planner::summary(&clock, named.as_ref(), &facts),
                clock_planner::detail(&clock, named.as_ref(), &facts),
                clock_planner::summary(&clock, None, &NoFacts),
                clock_planner::detail(&clock, None, &NoFacts),
            ],
            "judged": judged.map(|v| v.map(|v| [v.offset_ms, v.branch])).collect::<Vec<_>>(),
            "shifts": shifts.collect::<Vec<_>>(),
        });
        for (name, value) in own.as_object().unwrap() {
            assert_eq!(*value, case[name], "horloge {count}, {name} : {line}");
        }
    }
    assert_eq!(count, 250);
}

#[test]
fn typed_times_are_read_like_the_csharp_ones() {
    for line in include_str!("../golden/clock_text.jsonl").lines() {
        let (function, input, expected): (String, Value, Value) = serde_json::from_str(line).unwrap();
        let text = input.as_str().unwrap_or_default();
        let ms = || input.as_i64().unwrap() as i32;
        let own = match function.as_str() {
            "depuis_le_top" => json!(clock_planner::parse_clock(text)),
            "duree" => json!(clock_planner::time(ms())),
            "minutes_secondes" => json!(clock_planner::clock(ms())),
            "ecart" => json!(clock_planner::signed(ms())),
            "heure" => json!(view_models::parse_time(text)),
            "texte_clair" => json!(view_models::is_light_on(input.as_str())),
            other => panic!("fonction inconnue : {other}"),
        };
        assert_eq!(own, expected, "{function} {input}");
    }
}
