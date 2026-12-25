//! Generation d'une heure : remplissage, reperes, modeles, elements fixes, rapport de conflits.

use std::collections::HashMap;
use std::sync::Arc;

use chrono::{Days, NaiveDate, TimeDelta};
use radio_audio::TimeSpan;
use radio_automation::{EntryTiming, PlaylistEntry, backtiming};
use radio_contracts::{
    ClockSlotKind, ConflictSeverity, DateTime, ItemKind, ScheduleConflictDto, ScheduleConflictKind, schedule_conflict_text,
};
use radio_server_core::scheduling::catalog::Candidate;
use radio_server_core::scheduling::log_generator::{
    CampaignBooking, HOOK_NOMINAL_MS, HOUR_MS, HourPlan, HourRequest, HourTiming, LogGenerator, PlannedEntry,
};
use radio_server_data::{Clock, ClockSlot, MusicTemplate, MusicTemplateSlot, PickSource};

use super::data::*;
use super::scenario::{clock_by_name, h0, scenario_context};

const JINGLE: i64 = 9000;

fn library_with_jingle(n: i32) -> Vec<Candidate> {
    let mut list = library(n, 40);
    list.push(jingle(JINGLE, "Jingle station", 8));
    list
}

fn after(minutes: i64) -> DateTime {
    t0() + TimeDelta::minutes(minutes)
}

/// Une heure a T0, sur un generateur neuf.
fn one_hour(items: impl IntoIterator<Item: Into<Arc<Candidate>>>, clock: &Arc<Clock>) -> HourPlan {
    generate(&mut LogGenerator::new(context(items, rules())), t0(), clock)
}

fn conflicts(list: &[ScheduleConflictDto], kind: ScheduleConflictKind) -> Vec<&ScheduleConflictDto> {
    list.iter().filter(|c| c.kind == kind).collect()
}

#[track_caller]
fn single(list: &[ScheduleConflictDto], kind: ScheduleConflictKind) -> &ScheduleConflictDto {
    let found = conflicts(list, kind);
    assert_eq!(found.len(), 1, "{kind} : {list:#?}");
    found[0]
}

#[track_caller]
fn assert_no_error(list: &[ScheduleConflictDto]) {
    let errors: Vec<_> = list.iter().filter(|c| c.severity == ConflictSeverity::Error).collect();
    assert!(errors.is_empty(), "{errors:#?}");
}

fn categories(entries: &[PlannedEntry]) -> Vec<i32> {
    entries.iter().map(|e| e.category_id.unwrap()).collect()
}

/// L'heure est remplie : jamais courte, au plus un titre de debordement.
fn is_filled(plan: &HourPlan) -> bool {
    (-30_000..=240_000).contains(&plan.delta_ms)
}

#[test]
fn standard_clock_fills_the_hour_with_fixed_top_soft_markers_and_no_conflict() {
    let plan = one_hour(library_with_jingle(300), &standard_clock(JINGLE, &src(1)));
    assert_eq!(problems(&plan), Vec::<String>::new());
    let first = &plan.entries[0];
    assert_eq!((first.kind, first.timing), (ItemKind::Jingle, EntryTiming::Hard));
    assert_eq!((first.fixed_time_utc, first.scheduled_at_utc), (Some(t0()), t0()));
    assert!(is_filled(&plan), "{}", plan.delta_ms);

    let softs: Vec<_> = plan.entries.iter().filter(|e| e.timing == EntryTiming::Soft).collect();
    let fixed: Vec<_> = softs.iter().map(|e| e.fixed_time_utc.unwrap()).collect();
    assert_eq!(fixed, [after(20), after(40)]);
    assert!(softs.iter().all(|e| e.kind == ItemKind::Jingle));
    // Un repere souple attend son heure : l'element est planifie a l'heure du repere ou apres, jamais avant.
    assert!(softs.iter().all(|e| Some(e.scheduled_at_utc) >= e.fixed_time_utc));

    for pair in plan.entries.windows(2) {
        let end = pair[0].scheduled_at_utc.add_ms(pair[0].air_length_ms.into());
        assert!(pair[1].scheduled_at_utc >= end, "pas de chevauchement");
    }
    let relaxed = plan.entries.iter().find(|e| e.kind == ItemKind::Music && e.note.is_some());
    assert!(relaxed.is_none(), "aucune regle assouplie avec 300 titres : {relaxed:?}");
}

#[test]
fn separation_rules_hold_across_a_whole_day_with_a_sufficient_library() {
    let mut generator = LogGenerator::new(context(library_with_jingle(400), rules()));
    let clock = standard_clock(JINGLE, &src(1));
    let mut music = Vec::new();
    for h in 0..24 {
        let plan = generate(&mut generator, after(60 * h), &clock);
        assert_no_error(&plan.conflicts);
        music.extend(plan.entries.into_iter().filter(|e| e.kind == ItemKind::Music));
    }
    assert!(music.len() > 24 * 12);
    // Verification independante des separations sur le log produit.
    let check = |minutes: i64, key: &dyn Fn(&PlannedEntry) -> String| {
        let mut last: HashMap<String, DateTime> = HashMap::new();
        for e in &music {
            if let Some(before) = last.insert(key(e), e.scheduled_at_utc) {
                assert!(e.scheduled_at_utc - before >= TimeDelta::minutes(minutes), "{}", key(e));
            }
        }
    };
    check(60, &|e| format!("artiste {}", e.artist));
    check(180, &|e| format!("titre {:?}", e.media_item_id));
    // Flux d'energie : jamais deux lents consecutifs (energie <= 3), y compris a cheval sur deux heures.
    let slow = |e: &PlannedEntry| e.candidate.as_ref().unwrap().is_slow(3);
    assert!(!music.windows(2).any(|p| slow(&p[0]) && slow(&p[1])));
}

/// 6 titres, 2 artistes : impossible de tenir 60 min d'artiste.
fn tiny_library() -> Vec<Candidate> {
    let mut list = library(6, 2);
    list.push(jingle(JINGLE, "Jingle", 8));
    list
}

#[test]
fn too_small_library_relaxes_rules_and_says_so_never_silently() {
    let plan = one_hour(tiny_library(), &standard_clock(JINGLE, &src(1)));
    let relaxed = conflicts(&plan.conflicts, ScheduleConflictKind::RuleRelaxed);
    assert!(!relaxed.is_empty());
    assert!(
        relaxed.iter().all(|c| c.position.is_some() && c.message.contains(" : ")),
        "{relaxed:#?}"
    );
    assert!(plan.entries.iter().any(|e| e.note.is_some()), "la ligne porte la regle assouplie");
    assert!(is_filled(&plan), "l'heure est quand meme remplie : {}", plan.delta_ms);
}

#[test]
fn empty_source_gives_explicit_conflict_and_hour_underrun() {
    let clock = clock("X", vec![marker(0, 0, 1), item_slot(1, JINGLE, None), fill(2, src(42))]);
    let plan = one_hour(library_with_jingle(300), &clock);
    let empty = conflicts(&plan.conflicts, ScheduleConflictKind::EmptySource);
    assert!(empty.iter().any(|c| c.severity == ConflictSeverity::Error));
    let short = conflicts(&plan.conflicts, ScheduleConflictKind::HourUnderrun);
    assert!(short.iter().any(|c| c.message.starts_with("Il manque")));
    assert_eq!(plan.entries.len(), 1);
}

fn lost_jingle() -> Candidate {
    with(jingle(9001, "Jingle perdu", 8), |c| c.is_missing = true)
}

#[test]
fn missing_or_unknown_fixed_item_is_reported_and_skipped() {
    let mut list = library_with_jingle(300);
    list.push(lost_jingle());
    let slots = vec![
        item_slot(0, 9001, Some("Perdu")),
        item_slot(1, 9999, Some("Inconnu")),
        fill(2, src(1)),
    ];
    let plan = one_hour(list, &clock("X", slots));
    let says = |kind, name: &str| conflicts(&plan.conflicts, kind).iter().any(|c| c.message.contains(name));
    assert!(says(ScheduleConflictKind::MissingFile, "Perdu"));
    assert!(says(ScheduleConflictKind::ItemUnavailable, "Inconnu"));
    assert!(plan.entries.iter().all(|e| e.kind == ItemKind::Music));
}

fn without_clock(hour_start_utc: DateTime) -> HourRequest<'static> {
    HourRequest {
        hour_start_utc,
        ..Default::default()
    }
}

#[test]
fn no_clock_in_grid_is_an_error_with_an_empty_hour() {
    let plan = LogGenerator::new(context(library_with_jingle(300), rules())).generate_hour(without_clock(t0()));
    assert!(plan.entries.is_empty());
    assert_eq!(
        single(&plan.conflicts, ScheduleConflictKind::NoClock).severity,
        ConflictSeverity::Error
    );
    assert_eq!(plan.delta_ms, -HOUR_MS);
}

/// Sequence dont chaque creneau est (libelle, categorie, bloc).
fn sequence(id: i32, code: &str, slots: &[(&str, i32, i32)]) -> Arc<MusicTemplate> {
    let slot = |((label, category, block), position): (&(&str, i32, i32), i32)| MusicTemplateSlot {
        position,
        label: Some((*label).into()),
        source: src(*category),
        block: *block,
        ..Default::default()
    };
    Arc::new(MusicTemplate {
        id,
        station_id: 1,
        code: code.into(),
        name: code.into(),
        slots: slots.iter().zip(0..).map(slot).collect(),
        ..Default::default()
    })
}

#[test]
fn template_expands_its_slots_in_order_and_fill_cycles_through_them() {
    let list = shared(library_of(100, 40, 1, 1).into_iter().chain(library_of(100, 40, 2, 1000)));
    let ab = sequence(7, "AB", &[("A", 1, 1), ("B", 2, 1)]);
    let run = |slots| {
        let ctx = with(context(list.clone(), rules()), |c| c.templates = templates([ab.clone()]));
        generate(&mut LogGenerator::new(ctx), t0(), &clock("T", slots))
    };
    let plan = run(vec![template_slot(0, 7), template_slot(1, 7)]);
    assert_eq!(categories(&plan.entries), [1, 2, 1, 2]);
    let labels: Vec<_> = plan.entries.iter().map(|e| e.source_label.as_deref().unwrap()).collect();
    assert_eq!(labels, ["A", "B", "A", "B"]);

    let filled = run(vec![with(fill(0, PickSource::default()), |s| s.music_template_id = Some(7))]);
    assert!(filled.entries.len() > 10);
    let expected: Vec<i32> = [1, 2].into_iter().cycle().take(filled.entries.len()).collect();
    assert_eq!(categories(&filled.entries), expected, "alternance A/B en boucle");
    assert!(is_filled(&filled), "{}", filled.delta_ms);

    let missing = one_hour(list.clone(), &clock("M", vec![template_slot(0, 99)]));
    let unknown = conflicts(&missing.conflicts, ScheduleConflictKind::ItemUnavailable);
    assert!(
        unknown
            .iter()
            .any(|c| c.message.contains("séquence musicale n° 99") && c.advice.as_ref().unwrap().contains("SÉQUENCES"))
    );
}

#[test]
fn fill_respects_max_items_and_explicit_target() {
    let half = 30 * 60_000;
    let slots = vec![
        with(fill(0, src(1)), |s| s.max_items = Some(3)),
        fill_until(1, src(1), half),
        marker(2, half, 1),
        item_slot(3, JINGLE, None),
        fill(4, src(1)),
    ];
    let plan = one_hour(library_with_jingle(300), &clock("X", slots));
    assert!(plan.entries[..3].iter().all(|e| e.kind == ItemKind::Music));
    let hard: Vec<_> = plan.entries.iter().filter(|e| e.timing == EntryTiming::Hard).collect();
    assert_eq!(hard.len(), 1);
    assert_eq!((hard[0].fixed_time_utc, hard[0].scheduled_at_utc), (Some(after(30)), after(30)));
    let gaps = conflicts(&plan.conflicts, ScheduleConflictKind::MarkerGap);
    assert!(gaps.is_empty(), "le remplissage cible le repere a 30 min : {gaps:?}");
    assert!(is_filled(&plan), "{}", plan.delta_ms);
}

fn planned(c: Candidate) -> PlannedEntry {
    PlannedEntry::from_candidate(&Arc::new(c))
}

fn planned_at(c: Candidate, timing: EntryTiming, at: DateTime) -> PlannedEntry {
    PlannedEntry {
        timing,
        fixed_time_utc: Some(at),
        ..planned(c)
    }
}

/// Heure fixe :20 (le precedent deborde de 5 min : coupe), heure souple :40 (trou de 18 min), derniere ligne qui depasse l'heure.
fn uneven_hour() -> [PlannedEntry; 5] {
    [
        planned(cand(1, "A", "Long", 25 * 60)),
        planned_at(cand(2, "B", "Fixe", 60), EntryTiming::Hard, after(20)),
        planned(cand(3, "C", "Court", 60)),
        planned_at(cand(4, "D", "Souple", 60), EntryTiming::Soft, after(40)),
        planned(cand(5, "E", "Final", 30 * 60)),
    ]
}

#[test]
fn hour_timing_reports_marker_overrun_gap_and_hour_overrun_explicitly() {
    let mut entries = uneven_hour();
    let mut found: Vec<ScheduleConflictDto> = Vec::new();
    let (planned_ms, delta_ms) = HourTiming::new(t0(), TimeSpan::from_secs(30)).apply(&mut entries, &mut found);

    let says = |kind, position: Option<i32>, texts: [&str; 2]| {
        let c = single(&found, kind);
        assert!(texts.iter().all(|t| c.message.contains(t)), "{c:?}");
        if position.is_some() {
            assert_eq!(c.position, position);
        }
        c.severity
    };
    says(ScheduleConflictKind::MarkerOverrun, Some(1), ["5:00", "coupé"]);
    says(ScheduleConflictKind::MarkerGap, Some(3), ["18:00", "silence"]);
    let overrun = says(ScheduleConflictKind::HourOverrun, None, ["11:00", ""]);
    assert_eq!(overrun, ConflictSeverity::Warning);
    let starts: Vec<_> = entries[1..].iter().map(|e| e.scheduled_at_utc).collect();
    assert_eq!(starts, [after(20), after(21), after(40), after(41)]);
    assert_eq!((planned_ms, delta_ms), (71 * 60_000, 11 * 60_000));
}

#[test]
fn previous_item_from_history_drives_energy_flow_of_the_first_pick() {
    let energy = |id, artist, title, energy| with(cand(id, artist, title, 200), |c| c.energy = Some(energy));
    let list = [energy(1, "A", "Lent", 2), energy(2, "B", "Rapide", 9)];
    let ctx = context(list, with(rules_of(0, 0, 0), |r| r.random_window_percent = 100));
    let mut generator = LogGenerator::new(ctx);
    generator.previous = Some(Arc::new(energy(500, "Z", "Lent precedent", 1)));
    let plan = generate(&mut generator, t0(), &clock("X", vec![pick(0, src(1), None)]));
    assert_eq!(plan.entries[0].media_item_id, Some(2));
}

// ------------------------------------------------------------------ sequences musicales par case de grille

#[test]
fn grid_sequence_feeds_template_and_fill_slots_block_by_block() {
    let list = shared(
        [(1, 1), (2, 1000), (3, 2000)]
            .into_iter()
            .flat_map(|(category, first)| library_of(100, 40, category, first)),
    );
    let day = sequence(11, "JOURNEE", &[("A1", 1, 1), ("B1", 2, 1), ("C2", 3, 2)]);
    let night = sequence(12, "NUIT", &[("", 3, 1)]);
    let run = |clock: Arc<Clock>, grid_template: Option<Arc<MusicTemplate>>| {
        let ctx = with(context(list.clone(), rules()), |c| {
            c.templates = templates([day.clone(), night.clone()])
        });
        LogGenerator::new(ctx).generate_hour(HourRequest {
            clock: Some(clock),
            grid_template,
            ..without_clock(t0())
        })
    };
    // L'horloge ne porte aucune sequence : bloc 1 en tete, bloc 2 en remplissage
    let limit = 20 * 60_000;
    let slots = vec![
        grid_template(0, 1),
        grid_fill(1, 2, Some(limit)),
        marker(2, limit, 2),
        grid_template(3, 3),
        grid_fill(4, 2, None),
    ];
    let plan = run(clock("STRUCT", slots), Some(day.clone()));
    assert!(Arc::ptr_eq(plan.music_template.as_ref().unwrap(), &day));
    let drawn = categories(&plan.entries);
    assert_eq!(drawn[..2], [1, 2], "bloc 1 de la sequence");
    let filled = drawn[2..].iter().take_while(|c| **c == 3).count();
    assert!(filled > 3, "le remplissage boucle sur le bloc 2 (categorie 3)");
    // Bloc 3 absent de la sequence : tous les creneaux de la sequence, dans l'ordre
    assert_eq!(drawn[2 + filled..][..3], [1, 2, 3]);
    assert_no_error(&plan.conflicts);

    // Sans sequence de grille ni sequence propre : conflit ecrit, heure courte
    let none = run(clock("STRUCT", vec![grid_template(0, 1)]), None);
    assert!(none.entries.is_empty());
    let unavailable = conflicts(&none.conflicts, ScheduleConflictKind::ItemUnavailable);
    assert!(
        unavailable
            .iter()
            .any(|c| c.message.contains("attend une séquence musicale mais n'en a aucune"))
    );

    // Une sequence propre au creneau l'emporte sur celle de la grille
    let own = run(clock("OWN", vec![template_slot(0, 12)]), Some(day.clone()));
    assert_eq!(categories(&own.entries), [3]);
}

// ------------------------------------------------------------------ « extraits à venir » (ADR-0029)

#[test]
fn auto_hook_slot_places_a_placeholder_with_a_nominal_duration() {
    let hooks = ClockSlot {
        id: 105,
        position: 1,
        kind: ClockSlotKind::AutoHook,
        label: Some("Dans un instant".into()),
        max_items: Some(2),
        ..Default::default()
    };
    let clock = clock("HOOK", vec![item_slot(0, JINGLE, None), hooks, fill(2, src(1))]);
    let plan = one_hour(library_with_jingle(300), &clock);
    let hook = &plan.entries[1];
    assert_eq!((hook.kind, hook.media_item_id), (ItemKind::Hook, None));
    assert_eq!((hook.file_path.as_str(), hook.air_length_ms), ("hook:2", 2 * HOOK_NOMINAL_MS));
    assert_eq!(
        (hook.title.as_str(), hook.source_label.as_deref()),
        ("Dans un instant", Some("Dans un instant"))
    );
    assert_eq!(hook.scheduled_at_utc, t0().add_ms(plan.entries[0].air_length_ms.into()));
    assert!(plan.entries.len() > 3, "le remplissage suit");
    assert_no_error(&plan.conflicts);
}

// ------------------------------------------------------------------ ecrans pub et campagnes

#[test]
fn ad_break_places_booked_spots_by_priority_within_the_campaign_period_and_the_screen_target() {
    let short = |id, artist: &str, title: &str, seconds, category, item| {
        with(cand(id, artist, title, seconds), |c| {
            kind(c, item);
            c.category_id = Some(category);
        })
    };
    let mut list = library(50, 40);
    list.extend([
        short(7001, "Annonceur A", "Spot A", 20, 4, ItemKind::Ad),
        short(7002, "Annonceur B", "Spot B", 25, 4, ItemKind::Ad),
        short(7003, "Annonceur C", "Spot C", 15, 4, ItemKind::Ad),
        jingle(JINGLE, "Jingle pub", 5),
    ]);
    list.extend((0..8).map(|i| short(8000 + i, &format!("Medley {i}"), &format!("Comblage {i}"), 10, 5, ItemKind::Other)));
    let mut list = shared(list);
    let monday = NaiveDate::from_ymd_opt(2026, 9, 21).unwrap();
    // Lundi 12 h a Paris.
    let booking = |id, name: &str, media_item_id, priority, start_date, log_list_id| CampaignBooking {
        campaign_id: id,
        name: format!("Campagne {name}"),
        media_item_id,
        priority,
        start_date,
        end_date: monday + Days::new(6),
        day_of_week: 1,
        hour: 12,
        log_list_id,
        count: 1,
    };
    let campaigns = [
        booking(1, "A", 7001, 5, monday, 7), // ecran 7, prioritaire
        booking(2, "B", 7002, 1, monday, 7),
        booking(3, "C", 7003, 9, monday + Days::new(1), 7), // hors periode ce lundi
        booking(4, "D", 7001, 9, monday, 0),                // liste principale : pas cet ecran
    ];
    let screen = |items: Vec<Arc<Candidate>>, rules, hour_start_utc, slots| {
        let ctx = with(context(items, rules), |c| c.campaigns = campaigns.to_vec());
        LogGenerator::new(ctx).generate_hour(HourRequest {
            clock: Some(clock("PUB", slots)),
            log_list_id: 7,
            target_ms: Some(80_000),
            ..without_clock(hour_start_utc)
        })
    };
    let ads = |max_items| vec![ad_break(0, Some("Écran"), max_items)];

    // Ecran de 80 s : jingle, spots reserves, comblage jusqu'a 75 s, jingle de fermeture
    let slots = vec![
        item_slot(0, JINGLE, Some("Ouverture")),
        ad_break(1, Some("Écran"), None),
        fill_until(2, src(5), 75_000),
        item_slot(3, JINGLE, Some("Fermeture")),
    ];
    let strict = with(rules(), |r| r.hour_tolerance_sec = 2);
    let plan = screen(list.clone(), strict, t0(), slots);
    let ids: Vec<_> = plan.entries.iter().filter_map(|e| e.media_item_id).collect();
    assert_eq!(ids[..3], [JINGLE, 7001, 7002]);
    let spots = plan.entries.iter().filter(|e| e.kind == ItemKind::Ad);
    let labels: Vec<_> = spots.map(|e| e.source_label.as_deref().unwrap()).collect();
    assert_eq!(labels, ["PUB · Campagne A", "PUB · Campagne B"]);
    assert_eq!(ids.last(), Some(&JINGLE));
    let filler = plan.entries.iter().filter(|e| e.kind == ItemKind::Other).count();
    assert!((2..=3).contains(&filler), "comblage de 25 s en comblages de 10 s : {filler}");
    assert_no_error(&plan.conflicts);
    assert!(
        conflicts(&plan.conflicts, ScheduleConflictKind::HourUnderrun).is_empty(),
        "la cible est l'ecran de 80 s, pas l'heure"
    );
    assert!((75_000..=95_000).contains(&plan.planned_ms), "{}", plan.planned_ms);

    let says = |plan: &HourPlan, severity, texts: &[&str]| {
        let mut of_severity = plan.conflicts.iter().filter(|c| c.severity == severity);
        let found = of_severity.find(|c| texts.iter().all(|t| c.message.contains(t)));
        found.unwrap_or_else(|| panic!("{texts:?} : {:#?}", plan.conflicts)).kind
    };
    // Plafond de spots : le surplus est signale, jamais perdu en silence
    let capped = screen(list.clone(), rules(), t0(), ads(Some(1)));
    let ids: Vec<_> = capped.entries.iter().map(|e| e.media_item_id).collect();
    assert_eq!(ids, [Some(7001)]);
    let full = says(&capped, ConflictSeverity::Warning, &["plein", "Campagne B"]);
    assert_eq!(
        full,
        ScheduleConflictKind::ScreenFull,
        "un ecran plein n'est pas une heure trop longue"
    );

    // Aucune reservation a cette heure : information ecrite, ecran vide, ecart mesure sur la cible (avertissement, pas erreur)
    let none = screen(list.clone(), rules(), after(60), ads(None));
    assert!(none.entries.is_empty());
    says(&none, ConflictSeverity::Info, &["aucune campagne"]);
    assert_eq!(none.delta_ms, -80_000);
    let short = says(&none, ConflictSeverity::Warning, &["écran"]);
    assert_eq!(short, ScheduleConflictKind::HourUnderrun);

    // Spot retire de la mediatheque : erreur ecrite avec le nom de la campagne
    list.retain(|c| c.id != 7002);
    let gone = screen(list, rules(), t0(), ads(None));
    says(&gone, ConflictSeverity::Error, &["Campagne B", "introuvable"]);
}

// ------------------------------------------------------------------ conflits lisibles (2026-09-23 : « on comprend rien »)

/// Tout conflit ecrit par le generateur est lisible par un operateur : heure locale (jamais d'UTC), un conseil, un detail technique a part.
#[test]
fn every_conflict_has_local_time_advice_and_technical_detail() {
    let mut list = tiny_library();
    list.push(lost_jingle());
    let mut generator = LogGenerator::new(context(list, rules()));
    let clocks = [
        // regles assouplies / ignorees
        standard_clock(JINGLE, &src(1)),
        // source vide, heure courte
        clock("X", vec![marker(0, 0, 1), item_slot(1, JINGLE, None), fill(2, src(42))]),
        // fichier, element, sequence
        clock(
            "Y",
            vec![
                item_slot(0, 9001, Some("Perdu")),
                item_slot(1, 9999, Some("Inconnu")),
                template_slot(2, 99),
                fill(3, src(1)),
            ],
        ),
    ];
    let mut all = Vec::new();
    for (clock, h) in clocks.iter().zip(0..) {
        all.extend(generate(&mut generator, after(60 * h), clock).conflicts);
    }
    all.extend(generator.generate_hour(without_clock(after(180))).conflicts);
    // trou avant repere, heure courte
    let gap = clock(
        "G",
        vec![item_slot(0, JINGLE, None), marker(1, 30 * 60_000, 2), item_slot(2, JINGLE, None)],
    );
    all.extend(generate(&mut generator, after(240), &gap).conflicts);
    // Un seul artiste, passe il y a 20 min : palier 4 (avertissement) ; passe il y a 5 min : toutes les regles ignorees (erreur).
    for minutes in [20, 5] {
        let rules = with(rules_of(60, 180, 0), |r| {
            r.no_consecutive_slow = false;
            r.random_window_percent = 100;
        });
        let mut ctx = context([cand(1, "Solo", "Un", 200), cand(2, "Solo", "Deux", 200)], rules);
        ctx.history.record(&cand(3, "Solo", "Trois", 200), after(-minutes));
        let plan = generate(&mut LogGenerator::new(ctx), t0(), &clock("W", vec![pick(0, src(1), None)]));
        all.extend(plan.conflicts.into_iter().filter(|c| c.kind == ScheduleConflictKind::RuleRelaxed));
    }

    assert!(all.len() > 8);
    use ScheduleConflictKind as Kind;
    for kind in [
        Kind::RuleRelaxed,
        Kind::EmptySource,
        Kind::HourUnderrun,
        Kind::MissingFile,
        Kind::ItemUnavailable,
        Kind::NoClock,
        Kind::MarkerGap,
    ] {
        assert!(!conflicts(&all, kind).is_empty(), "{kind}");
    }
    for c in &all {
        let jargon = ["UTC", "RuleRelaxed", "#"].iter().any(|j| c.message.contains(j));
        assert!(!jargon, "ni jargon ni identifiant nu dans la phrase : {}", c.message);
        assert!(c.message.ends_with('.'), "une phrase : {}", c.message);
        let filled = |t: &Option<String>| t.as_ref().is_some_and(|t| !t.trim().is_empty());
        assert!(filled(&c.advice), "un conseil par conflit : {}", c.message);
        assert!(filled(&c.detail), "le detail technique existe, a part : {}", c.message);
        assert!(!schedule_conflict_text::label(c.kind, c.severity).trim().is_empty());
    }
    // Heure locale de la station (Paris = UTC+2 le 21/09) : la grille vide est datee « lundi 21/09 à 15 h », pas 13 h.
    assert_eq!(
        single(&all, Kind::NoClock).message,
        "La grille n'a pas d'horloge pour le lundi 21/09 à 15 h : rien ne peut être programmé."
    );
    // Trou avant le repere souple de 16:30:00 (14:30 UTC), en heure locale, avec la duree du silence.
    let gap = single(&all, Kind::MarkerGap);
    let silence = "Rien n'est prévu pendant 29:52 avant le repère souple de 16:30:00 : silence à l'antenne";
    assert!(gap.message.starts_with(silence), "{}", gap.message);
    assert!(gap.advice.as_ref().unwrap().contains("remplissage"));
    let detail = gap.detail.as_ref().unwrap();
    assert!(detail.contains("trou 29:52") && detail.contains("tolérance 30 s"), "{detail}");
    // Source vide : la source est nommee, le conseil renvoie a l'onglet HORLOGES.
    let empty = single(&all, Kind::EmptySource);
    assert_eq!(
        empty.message,
        "Le remplissage (créneau 3) tire dans la catégorie n° 42, qui ne contient aucun titre actif : rien n'a été programmé."
    );
    assert!(empty.advice.as_ref().unwrap().contains("HORLOGES"));
    // Heure courte : la cible et le manque en m:ss, la consequence a l'antenne.
    let short = &conflicts(&all, Kind::HourUnderrun)[0].message;
    let (missing, rest) = short.strip_prefix("Il manque ").unwrap().split_once(' ').unwrap();
    assert!(
        rest.starts_with("pour arriver à 60:00 : l'heure suivante partira en avance"),
        "{short}"
    );
    let (minutes, seconds) = missing.split_once(':').unwrap();
    assert!(
        minutes.parse::<u32>().is_ok() && seconds.len() == 2 && seconds.parse::<u32>().is_ok(),
        "{short}"
    );
    // Regles : la phrase nomme le titre et dit la regle en mots ; le detail garde palier, penalites et fenetres.
    let relaxed = conflicts(&all, Kind::RuleRelaxed);
    for c in &relaxed {
        let rules = ["même artiste", "même titre", "même fichier", "même album", "lents"];
        assert!(rules.iter().any(|r| c.message.contains(r)), "{}", c.message);
        let detail = c.detail.as_ref().unwrap();
        assert!(["palier", "pénalité", "éligible"].iter().all(|t| detail.contains(t)), "{detail}");
    }
    let of = |severity| {
        let list: Vec<&str> = relaxed
            .iter()
            .filter(|c| c.severity == severity)
            .map(|c| c.message.as_str())
            .collect();
        assert!(!list.is_empty(), "{severity}");
        list
    };
    let warnings = of(ConflictSeverity::Warning);
    assert!(warnings.iter().all(|m| m.contains(" pour trouver un titre — ")), "{warnings:#?}");
    let errors = of(ConflictSeverity::Error);
    let ignored = "Aucun titre ne respectait les règles : ";
    assert!(
        errors.iter().all(|m| m.starts_with(ignored) && m.contains(" passe alors que ")),
        "{errors:#?}"
    );
    let either = |list: &[&str], text: &dyn Fn(&str) -> String| ["Un", "Deux"].iter().any(|t| list.contains(&text(t).as_str()));
    assert!(either(&warnings, &|t| format!(
        "Solo - {t} : séparations réduites : titre de moitié, artiste au quart pour trouver un titre — même artiste il y a 20 min (minimum 1 h)."
    )));
    assert!(either(&errors, &|t| format!(
        "{ignored}Solo - {t} passe alors que même artiste il y a 5 min (minimum 1 h) (aucun des 2 titres disponibles ne convenait)."
    )));
}

#[test]
fn line_note_is_the_short_readable_form_of_the_relaxed_rule() {
    let plan = one_hour(tiny_library(), &standard_clock(JINGLE, &src(1)));
    let notes: Vec<&str> = plan.entries.iter().filter_map(|e| e.note.as_deref()).collect();
    assert!(!notes.is_empty());
    let starts = ["séparation", "règles ignorées : ", "deux titres lents", "écart accepté : "];
    for note in notes {
        assert!(starts.iter().any(|s| note.starts_with(s)), "{note}");
        assert!(["même ", "lents", "plafond"].iter().any(|t| note.contains(t)), "{note}");
        let figures = ["pénalité", "fenêtre", "½", "palier"].iter().any(|t| note.contains(t));
        assert!(
            !figures,
            "les chiffres restent dans le detail du conflit, pas dans la colonne note : {note}"
        );
    }
}

#[test]
fn marker_and_hour_conflicts_are_written_in_station_local_time() {
    let mut found = Vec::new();
    let timing = HourTiming::new(t0(), TimeSpan::from_secs(30)).tz(paris()); // 10:00 UTC = 12:00 Paris
    timing.apply(&mut uneven_hour(), &mut found);
    let expected = [
        (
            ScheduleConflictKind::MarkerOverrun,
            "A - Long déborde de 5:00 sur le repère fixe de 12:20:00 : il sera coupé en fondu.",
        ),
        (
            ScheduleConflictKind::MarkerGap,
            "Rien n'est prévu pendant 18:00 avant le repère souple de 12:40:00 : silence à l'antenne si le repère attend son heure.",
        ),
        (
            ScheduleConflictKind::HourOverrun,
            "L'heure planifiée dépasse 60:00 de 11:00 : le dernier titre sera coupé par le repère de l'heure suivante ou la décalera.",
        ),
    ];
    for (kind, message) in expected {
        assert_eq!(single(&found, kind).message, message);
    }
    for c in &found {
        assert!(c.advice.as_ref().is_some_and(|a| !a.is_empty()), "{c:?}");
        assert!(c.detail.as_ref().unwrap().contains("tolérance 30 s"), "{c:?}");
    }
    assert_eq!(
        single(&found, ScheduleConflictKind::HourOverrun).detail.as_deref(),
        Some("planifié 1:11:00 · cible 60:00 · écart +11:00 · tolérance 30 s")
    );

    // Écran de 80 s trop court : le libelle du catalogue devient « Écran incomplet » (avertissement), la phrase parle de l'ecran.
    let mut screen = Vec::new();
    let timing = HourTiming::new(t0(), TimeSpan::from_secs(2)).tz(paris()).target_ms(80_000);
    timing.apply(&mut [planned(cand(6, "", "Spot", 20))], &mut screen);
    let under = single(&screen, ScheduleConflictKind::HourUnderrun);
    assert_eq!(under.severity, ConflictSeverity::Warning);
    assert_eq!(
        under.message,
        "Il manque 1:00 pour arriver à la durée cible de l'écran (1:20) : l'antenne reprendra plus tôt que prévu."
    );
    assert_eq!(schedule_conflict_text::label(under.kind, under.severity), "Écran incomplet");
}

// ------------------------------------------------------------------ duree d'antenne effective (complement ADR-0011 du 2026-09-29)

#[test]
fn fill_ends_every_hour_between_five_seconds_short_and_ten_seconds_long_without_relaxing_rules() {
    // Station realiste (marqueurs varies, jingles « sur intro », titres electro de 6 a 10 min), trois jours d'heures d'affilee.
    for name in ["MUSIQUE", "JOURNEE", "ELECTRO", "HABILLAGE"] {
        let mut generator = LogGenerator::new(scenario_context(11));
        let clock = clock_by_name(name);
        let mut total = 0;
        for h in 0..72 {
            let plan = generate(&mut generator, h0() + TimeDelta::hours(h), &clock);
            assert!(
                in_window(plan.delta_ms),
                "{name} : l'heure finit dans la fenetre du top, mesuree au temps d'antenne effectif : {}",
                plan.delta_ms
            );
            let relaxed = problems(&plan).into_iter().find(|p| p.starts_with("RuleRelaxed"));
            assert_eq!(
                relaxed, None,
                "{name} : viser la fin de l'heure ne se paie pas en regles de rotation"
            );
            total += plan.delta_ms;
        }
        assert!(
            total > 0,
            "{name} : mieux vaut finir un peu long (coupe en fondu par le top) que court (bouche-trou)"
        );
    }
}

#[test]
fn fill_measures_songs_to_their_segue_not_to_their_cue_out() {
    // Titres de 3:20 dont le suivant part 12 s avant la fin : l'heure est remplie au segue (sinon 18 titres × 12 s = 3:36 de trou).
    let song = |i: i64| {
        with(cand(i, &format!("Artiste {}", i % 50), &format!("Titre {i}"), 1), |c| {
            let ms = 180_000 + (i * 997 % 40_000) as i32;
            c.duration_ms = ms;
            (c.cues.cue_out_ms, c.cues.segue_ms) = (Some(ms), Some(ms - 12_000));
            kind(c, ItemKind::Music);
        })
    };
    let plan = one_hour((1..=200).map(song), &clock("F", vec![marker(0, 0, 1), fill(1, src(1))]));
    assert!(in_window(plan.delta_ms), "{}", plan.delta_ms);
    assert!(
        plan.entries
            .iter()
            .all(|e| Some(e.air_length_ms + e.cues.cue_in_ms) == e.cues.segue_ms)
    );
    let files: i32 = plan.entries.iter().filter_map(|e| e.cues.cue_out_ms).sum();
    assert!(
        files > HOUR_MS + 150_000,
        "la duree des fichiers deborde largement : seul le segue compte"
    );
}

#[test]
fn fill_leaves_room_for_the_fixed_items_that_close_the_hour() {
    let slots = vec![
        marker(0, 0, 1),
        item_slot(1, JINGLE, Some("Top")),
        fill(2, src(1)),
        item_slot(3, JINGLE, Some("Jingle de fin")),
    ];
    let clock = clock("FIN", slots);
    let mut generator = LogGenerator::new(context(library_with_jingle(300), rules()));
    for h in 0..12 {
        let plan = generate(&mut generator, after(60 * h), &clock);
        assert_eq!(
            plan.entries.last().unwrap().media_item_id,
            Some(JINGLE),
            "le jingle de fin ferme l'heure"
        );
        assert!(
            in_window(plan.delta_ms),
            "le remplissage s'arrete assez tot pour que le jingle finisse au top : {}",
            plan.delta_ms
        );
    }
}

#[test]
fn hour_timing_and_backtiming_use_the_same_air_time_rule() {
    let second = |s: i64| t0() + TimeDelta::seconds(s);
    let mut entries = [
        planned(cand(1, "A", "Premier", 200)),
        planned_at(cand(2, "B", "Souple", 60), EntryTiming::Soft, second(230)),
        planned(with(cand(3, "C", "Commande", 30), |c| kind(c, ItemKind::Command))),
        planned_at(cand(4, "D", "Fixe", 60), EntryTiming::Hard, second(300)),
    ];
    HourTiming::new(t0(), TimeSpan::from_secs(30)).apply(&mut entries, &mut Vec::new());
    let line = |(e, id): (&PlannedEntry, i64)| PlaylistEntry {
        id,
        kind: e.kind,
        title: e.title.clone(),
        file_path: e.file_path.clone(),
        duration_ms: e.duration_ms,
        cues: e.cues.clone(),
        timing: e.timing,
        fixed_time_utc: e.fixed_time_utc,
        ..Default::default()
    };
    let mut playlist: Vec<PlaylistEntry> = entries.iter().zip(1..).map(line).collect();
    backtiming::compute(&mut playlist, t0(), None, &Default::default());
    let starts = [0, 230, 290, 300].map(second);
    assert_eq!(entries.each_ref().map(|e| e.scheduled_at_utc), starts);
    let projected: Vec<_> = playlist.iter().map(|p| p.scheduled_at_utc.unwrap()).collect();
    assert_eq!(projected, starts);
    assert_eq!(entries[2].air_length_ms, 0, "une commande ne prend pas l'antenne");
}
