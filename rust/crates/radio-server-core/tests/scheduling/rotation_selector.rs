//! Regles de rotation, une par une, puis l'echelle d'assouplissement. Tout est en memoire et deterministe.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use chrono::TimeDelta;
use radio_audio::TimeSpan;
use radio_contracts::{DateTime, ScheduleConflictKind, week_masks};
use radio_server_core::scheduling::DotnetRandom;
use radio_server_core::scheduling::catalog::{Candidate, MediaCatalog, keys};
use radio_server_core::scheduling::rotation_selector::{
    CategoryRules, MAX_RELAX_LEVEL, PickOutcome, PickRequest, RotationSelector, describe_level, join_fr, minutes,
};
use radio_server_core::scheduling::separation_index::SeparationIndex;
use radio_server_data::{Category, CategoryRule, PickSource, RotationRules, VirtualFolder};

use super::data::*;

const MONDAY: u32 = 1;

fn after(minutes: i64) -> DateTime {
    t0() + TimeDelta::minutes(minutes)
}

/// Catalogue, historique, regles et hasard d'un selecteur.
struct Bench {
    catalog: MediaCatalog,
    history: SeparationIndex,
    rules: RotationRules,
    category_rules: CategoryRules,
    rng: DotnetRandom,
}

impl Bench {
    fn new(items: impl IntoIterator<Item: Into<Arc<Candidate>>>, rules: RotationRules) -> Self {
        Bench {
            catalog: catalog(items),
            history: SeparationIndex::new(),
            rules,
            category_rules: CategoryRules::new(),
            rng: DotnetRandom::new(1),
        }
    }

    fn selector(&mut self) -> RotationSelector<'_> {
        RotationSelector {
            catalog: &mut self.catalog,
            history: &self.history,
            rules: &self.rules,
            category_rules: &self.category_rules,
            rng: &mut self.rng,
        }
    }

    fn pick(&mut self, request: &PickRequest) -> PickOutcome {
        self.selector().pick(request)
    }

    /// Les elements de `n` tirages.
    fn ids(&mut self, n: usize, request: &PickRequest) -> Vec<i64> {
        (0..n).map(|_| self.pick(request).item.unwrap().id).collect()
    }
}

fn request(source: &PickSource, at: DateTime) -> PickRequest<'_> {
    PickRequest::new(source, at, at.in_zone(paris()))
}

/// Titre de 3:20 de la categorie 1, partage entre plusieurs catalogues.
fn song(id: i64, artist: &str, title: &str) -> Arc<Candidate> {
    Arc::new(cand(id, artist, title, 200))
}

/// Regles sans flux d'energie, fenetre de tirage entiere.
fn wide(artist: i32, title: i32, album: i32) -> RotationRules {
    with(rules_of(artist, title, album), |r| {
        r.no_consecutive_slow = false;
        r.random_window_percent = 100;
    })
}

fn whole_window() -> RotationRules {
    with(rules(), |r| r.random_window_percent = 100)
}

fn energy(c: Candidate, energy: i32) -> Arc<Candidate> {
    Arc::new(with(c, |c| c.energy = Some(energy)))
}

#[test]
fn artist_separation_excludes_the_artist_before_the_window_and_allows_it_after() {
    let source = src(1);
    let mut b = Bench::new(
        [cand(1, "Angele", "Bruxelles", 200), cand(2, "Stromae", "Alors on danse", 200)],
        wide(60, 10, 0),
    );
    b.history.record(&cand(9, "Angele", "Balance ton quoi", 200), after(-30));
    assert_eq!(
        b.ids(20, &request(&source, t0())),
        [2; 20],
        "Angele est passee il y a 30 min, separation 60 min"
    );
    assert!(
        b.ids(40, &request(&source, after(31))).contains(&1),
        "a 61 min, Angele redevient eligible"
    );
}

#[test]
fn title_separation_works_in_both_directions_of_time() {
    let source = src(1);
    let a = song(1, "A", "X");
    let mut b = Bench::new([a.clone(), song(2, "B", "Y")], wide(0, 180, 0));
    b.history.record(&a, after(120)); // planifie plus tard dans le log (regeneration d'une heure au milieu)
    assert_eq!(
        b.ids(20, &request(&source, t0())),
        [2; 20],
        "le titre 1 est planifie 2 h plus tard, separation 3 h"
    );
    assert!(
        b.ids(40, &request(&source, after(-70))).contains(&1),
        "a 190 min de distance, le titre 1 est eligible"
    );
}

#[test]
fn album_separation_is_the_first_rule_dropped_after_energy_flow() {
    let source = src(1);
    let best_of = |id, title| with(cand(id, "A", title, 200), |c| album(c, "Best of"));
    let mut b = Bench::new([best_of(1, "X"), best_of(2, "Y")], wide(0, 0, 30));
    b.history.record(&best_of(1, "X"), after(-10));
    let o = b.pick(&request(&source, t0()));
    assert!(o.success());
    assert_eq!(
        o.relax_level, 2,
        "les deux titres sont du meme album passe il y a 10 min : separation album ignoree"
    );
    assert!(o.relaxed_rules.unwrap().contains("album"));
}

#[test]
fn energy_flow_never_chains_two_slow_titles_when_an_alternative_exists() {
    let source = src(1);
    let rules = || with(rules_of(0, 0, 0), |r| r.random_window_percent = 100);
    let slow1 = energy(cand(1, "A", "Lente", 200), 2);
    let slow2 = energy(cand(2, "B", "Lente aussi", 200), 3);
    let fast = energy(cand(3, "C", "Rapide", 200), 8);
    let after_slow = with(request(&source, t0()), |r| r.previous = Some(&*slow1));
    let mut b = Bench::new([slow1.clone(), slow2.clone(), fast], rules());
    for _ in 0..30 {
        let o = b.pick(&after_slow);
        assert_eq!((o.item.unwrap().id, o.relax_level), (3, 0));
    }
    let relaxed = Bench::new([slow1.clone(), slow2], rules()).pick(&after_slow);
    assert_eq!(relaxed.item.unwrap().id, 2);
    assert_eq!(relaxed.relax_level, 1, "seul palier necessaire : flux d'energie");
    assert_eq!(relaxed.relaxed_rules, Some("deux titres lents de suite acceptés"));
    assert_eq!(relaxed.violations.as_deref(), Some("deux titres lents de suite"));
}

#[test]
fn dayparting_and_validity_dates_are_hard_filters_never_relaxed() {
    let source = src(1);
    let now = request(&source, t0());
    let day = |n: i64| Some(t0() + TimeDelta::days(n));
    let refused = shared([
        with(cand(1, "A", "Nuit", 200), |c| {
            c.daypart_hours_mask = keys::hours_mask(&[0, 1, 2, 3, 4, 5])
        }), // 12:00 Paris : exclu
        with(cand(2, "B", "Week-end", 200), |c| c.daypart_days_mask = keys::days_mask(&[6, 0])), // lundi : exclu
        with(cand(3, "C", "Expire", 200), |c| c.end_date = day(-1)),
        with(cand(4, "D", "Futur", 200), |c| c.start_date = day(1)),
    ]);
    let ok = with(cand(5, "E", "Ok", 200), |c| {
        c.daypart_hours_mask = keys::hours_mask(&[12]);
        c.daypart_days_mask = keys::days_mask(&[MONDAY]);
        (c.start_date, c.end_date) = (day(-1), day(1));
    });
    let mut b = Bench::new(refused.iter().cloned().chain([Arc::new(ok)]), whole_window());
    assert_eq!(b.ids(20, &now), [5; 20]);

    // Masque 168 h (ADR-0028) : prioritaire sur les anciens masques heures × jours quand il existe
    let only_monday_12 = week_masks::set(Some(&"0".repeat(168)), 1, 12, true);
    let masked = Arc::new(with(cand(6, "F", "Masque", 200), |c| c.week_mask = Some(only_monday_12.clone())));
    let blocked = with(cand(7, "G", "Bloqué", 200), |c| {
        c.week_mask = Some(week_masks::set(Some(&week_masks::full()), 1, 12, false));
        c.daypart_hours_mask = keys::hours_mask(&[12]);
    });
    let mut b = Bench::new([masked.clone(), Arc::new(blocked)], whole_window());
    assert_eq!(b.ids(20, &now), [6; 20], "seul le masque 168 h compte quand il existe");
    let local = t0().in_zone(paris());
    assert!(!masked.is_available_at(local + TimeDelta::hours(1)));
    assert!(masked.is_available_at(local + TimeDelta::days(7)));
    assert_eq!(week_masks::count(Some(&only_monday_12)), 1);
    assert_eq!(week_masks::normalize(Some(&week_masks::full())), None);
    let legacy = week_masks::from_legacy(keys::hours_mask(&[12]), keys::days_mask(&[MONDAY]));
    assert_eq!(legacy, only_monday_12);

    let o = Bench::new(refused, whole_window()).pick(&now);
    assert!(!o.success());
    assert_eq!(o.failure_kind, Some(ScheduleConflictKind::NoCandidate));
    let failure = o.failure.unwrap();
    assert!(failure.contains("masque de diffusion"), "{failure}");
    assert!(
        failure.contains("le lundi à 12:00"),
        "l'echec est dit en heure locale et en mots : {failure}"
    );
    assert!(!failure.contains("UTC"), "{failure}");
    assert_eq!(o.relax_level, MAX_RELAX_LEVEL);
}

#[test]
fn max_air_length_constraint_selects_a_shorter_item() {
    let source = src(1);
    let at_most = |ms| with(request(&source, t0()), |r| r.max_air_length_ms = Some(ms));
    let mut b = Bench::new([cand(1, "A", "Long", 300), cand(2, "B", "Court", 90)], whole_window());
    assert_eq!(b.ids(10, &at_most(120_000)), [2; 10]);
    assert!(b.pick(&at_most(60_000)).failure.unwrap().contains("ne tient dans"));
}

#[test]
fn category_subtree_folder_subtree_year_energy_and_genre_filters_apply() {
    let category = |id, code: &str, name: &str, parent_id| Category {
        id,
        code: code.into(),
        name: name.into(),
        station_id: 1,
        parent_id,
        ..Default::default()
    };
    let folder = |id, path: &str, parent_id| VirtualFolder {
        id,
        station_id: 1,
        path: path.into(),
        parent_id,
        ..Default::default()
    };
    let categories = [
        category(1, "MUS", "", None),
        category(2, "CLASSIQUES", "", Some(1)),
        category(3, "JIN", "", None),
    ];
    let folders = [
        folder(10, "/Musique", None),
        folder(11, "/Musique/80s", Some(10)),
        folder(12, "/Habillage", None),
    ];
    let in_dir = |id, title, category, folder, year, energy| {
        with(cand(id, "A", title, 200), |c| {
            c.category_id = Some(category);
            c.folder_ids = vec![folder];
            c.year = Some(year);
            c.genre = Some("Pop".into());
            c.energy = Some(energy);
        })
    };
    let in_folder = with(cand(3, "C", "Jingle", 200), |c| {
        c.category_id = Some(3);
        c.folder_ids = vec![12];
    });
    let mut b = Bench::new(
        [
            in_dir(1, "Classiques 80s", 2, 11, 1985, 5),
            in_dir(2, "Current", 1, 10, 2025, 9),
            in_folder,
        ],
        whole_window(),
    );
    b.catalog = b.catalog.with_categories(&categories).with_folders(&folders);
    let any = PickSource::default;
    let from_folder = |id| with(any(), |s| s.virtual_folder_id = Some(id));
    let cases = [
        (src(1), vec![1, 2], "la sous-categorie CLASSIQUES est incluse dans MUS"),
        (src(2), vec![1], "la sous-categorie seule"),
        (from_folder(10), vec![1, 2], "le sous-dossier /Musique/80s est inclus"),
        (from_folder(11), vec![1], "le sous-dossier seul"),
        (
            with(src(1), |s| (s.year_from, s.year_to) = (Some(1980), Some(1989))),
            vec![1],
            "annees",
        ),
        (with(src(1), |s| s.energy_min = Some(8)), vec![2], "energie"),
        (
            with(any(), |s| s.genre = Some("pop".into())),
            vec![1, 2],
            "genre insensible a la casse",
        ),
        (any(), vec![1, 2, 3], "source vide = toute la mediatheque"),
    ];
    for (source, expected, because) in cases {
        assert_eq!(matching(&mut b.catalog, &source), expected, "{because}");
    }
    assert_eq!(b.ids(1, &request(&src(3), t0())), [3]);
    let empty = b.pick(&request(&src(99), t0()));
    assert_eq!(empty.failure_kind, Some(ScheduleConflictKind::EmptySource));
    assert_eq!(empty.failure.as_deref(), Some("La catégorie n° 99 ne contient aucun titre actif."));
    // Le nom de la categorie est dit quand le catalogue le connait, jamais l'identifiant nu.
    let mut b = Bench::new(shared([]), whole_window());
    b.catalog = b.catalog.with_categories(&[category(7, "CLASSIQUES", "Classiques 80s", None)]);
    let failure = b.pick(&request(&src(7), t0())).failure;
    assert_eq!(
        failure.as_deref(),
        Some("La catégorie Classiques 80s ne contient aucun titre actif.")
    );
}

#[test]
fn relaxation_ladder_stops_at_the_lowest_level_that_yields_a_candidate() {
    let source = src(1);
    // Un seul artiste, deux titres : `minutes` depuis son dernier passage.
    let solo = |minutes: i64| {
        let mut b = Bench::new([cand(1, "Solo", "Un", 200), cand(2, "Solo", "Deux", 200)], wide(60, 180, 0));
        b.history.record(&cand(3, "Solo", "Trois", 200), after(-minutes));
        let o = b.pick(&request(&source, t0()));
        assert!(o.success());
        o
    };
    // Il y a 20 min : niveau 3 (artiste / 2 = 30 min) ne suffit pas, niveau 4 (artiste / 4 = 15 min) oui.
    let o = solo(20);
    assert_eq!(o.relax_level, 4);
    assert_eq!(o.relaxed_rules, Some("séparations réduites : titre de moitié, artiste au quart"));

    // Il y a 5 min : meme le niveau 4 echoue, niveau 5 = toutes les regles ignorees (et c'est dit, en mots puis en chiffres).
    let o = solo(5);
    assert_eq!(o.relax_level, MAX_RELAX_LEVEL);
    assert_eq!(o.relaxed_rules, Some("toutes les règles ignorées"));
    assert_eq!(o.violations.as_deref(), Some("même artiste il y a 5 min (minimum 1 h)"));
    let detail = o.detail.unwrap();
    assert!(detail.contains("palier 5/5"), "{detail}");
    assert!(detail.contains("artiste à 5 min (fenêtre 60 min, pénalité 46)"), "{detail}");
    assert_eq!(o.eligible, 2, "les deux titres sont eligibles au dernier palier");
}

#[test]
fn explain_speaks_like_an_operator_before_and_after_the_instant() {
    let source = src(1);
    let now = request(&source, t0());
    let a = Arc::new(with(cand(1, "Angele", "Bruxelles", 200), |c| album(c, "Brol")));
    let mut b = Bench::new([a.clone()], with(wide(60, 180, 30), |r| r.no_consecutive_slow = true));
    b.history.record(&a, after(-90)); // meme fichier, meme titre, meme album, meme artiste : il y a 1 h 30
    b.history.record(&cand(9, "Angele", "Balance ton quoi", 200), after(34)); // meme artiste, planifie 34 min plus tard
    assert_eq!(
        b.selector().explain(&a, &now),
        "même fichier il y a 1 h 30 (minimum 3 h), même titre il y a 1 h 30 (minimum 3 h) et même artiste 34 min plus tard (minimum 1 h)"
    );
    assert_eq!(
        b.selector().explain_detail(&a, &now),
        "piste à 90 min (fenêtre 180 min, pénalité 50), titre à 90 min (fenêtre 180 min, pénalité 40), artiste à 34 min (fenêtre 60 min, pénalité 22)"
    );

    let slow = energy(cand(2, "B", "Lente", 200), 2);
    let mut b = Bench::new([slow.clone()], with(wide(0, 0, 0), |r| r.no_consecutive_slow = true));
    let cap = CategoryRule {
        category_id: 1,
        max_per_hour: Some(2),
        ..Default::default()
    };
    b.category_rules.insert(1, cap);
    let previous = energy(cand(3, "C", "Lente aussi", 200), 1);
    let counts = HashMap::from([(1, 2)]);
    let full = with(now, |r| (r.previous, r.hour_category_counts) = (Some(&*previous), Some(&counts)));
    assert_eq!(
        b.selector().explain(&slow, &full),
        "deux titres lents de suite et plafond de 2 par heure déjà atteint"
    );
    assert_eq!(b.selector().explain(&slow, &now), "aucune règle enfreinte");

    let spoken = [
        (0.4, "moins d'une minute"),
        (34.0, "34 min"),
        (60.0, "1 h"),
        (150.0, "2 h 30"),
        (125.0, "2 h 05"),
    ];
    for (value, text) in spoken {
        assert_eq!(minutes(value), text);
    }
    assert_eq!(join_fr(["a", "b", "c"]), "a, b et c");
    assert_eq!(describe_level(0), "toutes les règles respectées");
    assert_eq!(describe_level(3), "séparation artiste réduite de moitié");
}

// ------------------------------------------------------------------ penalites et separation piste (ADR-0027)

#[test]
fn penalty_budget_accepts_graded_violations_and_prefers_the_least_penalized() {
    let source = src(1);
    let now = request(&source, t0());
    let budget = |max| with(wide(60, 0, 0), |r| r.max_penalty = max);
    // Artiste A passe il y a 45 min (fenetre 60, penalite 50) : penalite graduee 50 × 15/60 = 12,5.
    let (a, b) = (song(1, "A", "Un"), song(2, "B", "Deux"));
    let other = cand(9, "A", "Autre", 200);
    let mut bench = Bench::new([a.clone(), b.clone()], budget(20));
    bench.history.record(&other, after(-45));
    bench.history.record(&b, after(-400));
    let picks: Vec<PickOutcome> = (0..40).map(|_| bench.pick(&now)).collect();
    assert!(
        picks.iter().all(|o| o.relax_level == 0),
        "la penalite tient dans le budget de 20 : aucun assouplissement"
    );
    let of = |id: i64| picks.iter().filter(move |o| o.item.as_ref().unwrap().id == id);
    assert!(of(1).any(|o| {
        (o.penalty - 12.5).abs() < 0.01
            && o.violations.as_deref() == Some("même artiste il y a 45 min (minimum 1 h)")
            && o.detail
                .as_ref()
                .unwrap()
                .contains("artiste à 45 min (fenêtre 60 min, pénalité 13)")
    }));
    assert!(of(2).any(|o| o.penalty == 0.0 && o.violations.is_none()));

    // Passe il y a 10 min : penalite 41,7 > budget 20 → l'artiste B sort seul au palier 0
    let mut bench = Bench::new([a, b], budget(20));
    bench.history.record(&other, after(-10));
    for _ in 0..20 {
        let o = bench.pick(&now);
        assert_eq!((o.item.unwrap().id, o.relax_level, o.penalty), (2, 0, 0.0));
    }

    // Fenetre de tirage : les moins penalises d'abord (fenetre 34 % de trois titres = 1 candidat). Tous ont la meme penalite artiste (le passage le plus proche est a
    // 10 min pour tous) ; on les distingue par la piste : le titre 11 lui-meme est passe il y a 100 min.
    let c1 = song(11, "Z", "Dix");
    let window = with(budget(100), |r| (r.random_window_percent, r.track_separation_min) = (34, 180));
    let mut bench = Bench::new([c1.clone(), song(12, "Z", "Trente"), song(13, "Z", "Cinquante")], window);
    for (id, minutes) in [(91, 10), (92, 30), (93, 50)] {
        bench.history.record(&cand(id, "Z", &format!("x{id}"), 200), after(-minutes));
    }
    bench.history.record(&c1, after(-100));
    let o = bench.pick(&now);
    assert_ne!(
        o.item.unwrap().id,
        11,
        "il cumule artiste + piste : le plus penalise, hors de la fenetre des moins penalises"
    );
    assert_eq!(o.relax_level, 0);
}

#[test]
fn track_separation_is_distinct_from_title_separation() {
    let source = src(1);
    let track = |title, track| with(wide(0, title, 0), |r| r.track_separation_min = track);
    // Deux enregistrements du meme titre (reprise) : la separation « titre » les couvre tous les deux, la separation « piste » seulement le meme fichier.
    let original = song(1, "A", "Hymne");
    let drawn = |rules| {
        let mut b = Bench::new([original.clone(), song(2, "A", "Hymne"), song(3, "B", "Autre")], rules);
        b.history.record(&original, after(-30));
        HashSet::from_iter(b.ids(40, &request(&source, t0())))
    };
    assert_eq!(
        drawn(track(0, 180)),
        HashSet::from([2, 3]),
        "seule la piste passee il y a 30 min est exclue ; la reprise (meme titre, autre fichier) reste eligible"
    );
    assert_eq!(
        drawn(track(180, 0)),
        HashSet::from([3]),
        "separation titre : la reprise est exclue aussi"
    );

    // Surcharge de categorie : piste 5 min pour les jingles (categorie 5) malgre 180 min a la station
    let jingle = Arc::new(with(cand(7, "", "Jingle", 200), |c| c.category_id = Some(5)));
    let mut b = Bench::new([jingle.clone()], track(0, 180));
    b.category_rules.extend([category_rule(5, 5)]);
    b.history.record(&jingle, after(-10));
    let o = b.pick(&request(&src(5), t0()));
    assert_eq!(o.relax_level, 0, "10 min > 5 min de separation piste pour cette categorie");
    assert_eq!(o.penalty, 0.0);
}

#[test]
fn same_seed_gives_the_same_sequence_and_least_recently_played_come_first() {
    let source = src(1);
    // Le premier : le plus ancien passe ; les autres plus recents, le deuxieme il y a 1 h. Puis trois titres jamais diffuses : ils sortent en premier.
    let run = |seed: i32| {
        let played = library(200, 40).into_iter().zip(0i64..);
        let played = played.map(|(c, i)| c.with_last_ref(Some(t0() - TimeDelta::hours(if i == 0 { 720 } else { i }))));
        let never = (1..=3).map(|i| cand(900 + i, &format!("N{i}"), &format!("Jamais {i}"), 200));
        let mut b = Bench::new(played.chain(never), with(wide(0, 0, 0), |r| r.random_window_percent = 1));
        b.rng = DotnetRandom::new(seed);
        let mut picks = Vec::new();
        for i in 0..10 {
            let at = after(4 * i);
            let c = b.pick(&request(&source, at)).item.unwrap();
            picks.push(c.id);
            b.history.record(&c, at);
            b.catalog.touch(&c, at);
        }
        picks
    };
    let first = run(7);
    let never = [901, 902, 903];
    assert!(
        never.contains(&first[0]),
        "jamais diffuses d'abord (fenetre 1 % = 3 candidats, tirage parmi eux) : {first:?}"
    );
    assert!(
        never.iter().all(|id| first[..5].contains(id)),
        "les jamais diffuses sortent tous dans les premiers tirages : {first:?}"
    );
    let distinct: HashSet<&i64> = first.iter().collect();
    assert_eq!(distinct.len(), first.len(), "chaque tirage recule l'element choisi");
    assert!(!first.contains(&2), "le plus recemment diffuse (il y a 1 h) ne sort pas");
    assert_eq!(run(7), first, "meme graine, meme resultat");
    assert_ne!(run(8), first, "graine differente, tirage different");
}

#[test]
fn category_rule_overrides_separation_and_caps_the_count_per_hour() {
    let source = src(5);
    let ad = |id, artist, title| with(cand(id, artist, title, 200), |c| c.category_id = Some(5));
    let mut b = Bench::new(
        [ad(1, "A", "Pub 1"), ad(2, "B", "Pub 2"), cand(3, "C", "Musique", 200)],
        wide(0, 180, 0),
    );
    let (id, rule) = category_rule(5, 5);
    b.category_rules.insert(id, with(rule, |r| r.max_per_hour = Some(1)));
    b.history.record(&ad(1, "A", "Pub 1"), after(-10));
    // Separation titre de la categorie 5 = 5 min : la pub 1 est de nouveau eligible malgre les 180 min globales.
    assert!(b.ids(30, &request(&source, t0())).contains(&1));
    // Plafond par heure atteint : la categorie ne fournit plus qu'en dernier recours (niveau 5).
    let counts = HashMap::from([(5, 1)]);
    let o = b.pick(&with(request(&source, t0()), |r| r.hour_category_counts = Some(&counts)));
    assert_eq!(o.relax_level, MAX_RELAX_LEVEL, "MaxPerHour n'est ignore qu'au dernier palier");
}

#[test]
fn never_the_same_item_twice_in_a_row_even_with_all_rules_relaxed() {
    let source = src(1);
    let (x, y) = (song(1, "A", "X"), song(2, "A", "Y"));
    let mut b = Bench::new([x.clone(), y.clone()], wide(60, 180, 0));
    b.history.record(&x, after(-1));
    b.history.record(&y, after(-2));
    let o = b.pick(&with(request(&source, t0()), |r| r.previous = Some(&*x)));
    assert_eq!((o.item.unwrap().id, o.relax_level), (2, MAX_RELAX_LEVEL));
}

#[test]
fn separation_index_finds_the_nearest_occurrence_on_either_side() {
    let span = |minutes: i64| TimeSpan::from_secs(minutes * 60);
    let mut index = SeparationIndex::new();
    index.add("k", t0());
    index.add("k", after(180));
    assert_eq!(index.nearest_distance("k", after(20)), Some(span(20)));
    assert_eq!(index.nearest_distance("k", after(170)), Some(span(10)));
    assert_eq!(index.nearest_distance("k", after(-300)), Some(span(300)));
    assert_eq!(index.nearest_distance("autre", t0()), None);
    assert!(!index.has_within("k", after(20), span(20)), "strictement inferieur");
    assert!(index.has_within("k", after(20), span(21)));
    assert!(index.remove("k", t0()));
    assert_eq!(index.nearest_distance("k", after(20)), Some(span(160)));
}

#[test]
fn air_length_filter_and_relax_ceiling_are_hard_limits_for_the_end_of_a_fill() {
    let source = src(1);
    let mut b = Bench::new([cand(1, "A", "Court", 150), cand(2, "B", "Long", 290)], wide(60, 10, 0));
    let in_range = |ms: i32| (280_000..=300_000).contains(&ms);
    let fits = with(request(&source, t0()), |r| r.air_length_ok = Some(&in_range));
    assert_eq!(b.ids(10, &fits), [2; 10], "seul le titre de 4:50 finit l'heure dans la fenetre");

    b.history.record(&cand(9, "B", "Autre", 200), after(-10)); // l'artiste B est passe il y a 10 min
    let exact = b.pick(&with(fits, |r| r.max_relax_level = Some(0)));
    assert!(!exact.success(), "tentative de fin exacte : les regles ne s'assouplissent pas");
    let relaxed = b.pick(&fits);
    assert_eq!(relaxed.item.unwrap().id, 2);
    assert!(
        relaxed.relax_level > 0,
        "sans plafond, l'echelle d'assouplissement reste celle de toujours"
    );
}
