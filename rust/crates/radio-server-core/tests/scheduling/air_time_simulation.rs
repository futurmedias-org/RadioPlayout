//! Duree d'antenne effective (complement ADR-0011 du 2026-09-29) : une heure generee, passee par le chemin de l'antenne (ligne de log, ligne de playlist, insertion a
//! sa place), est rejouee par le vrai moteur sur une horloge manuelle et un bus sans carte son, du top au top suivant. La fin reelle de l'heure (instant ou l'antenne
//! n'a plus rien a enchainer, ou reste de ce qui deborde au top) doit etre celle du plan, et le plan doit finir dans la fenetre du top : jamais plus de 5 s avant, au
//! plus 10 s apres.

use std::sync::Arc;

use chrono::{TimeDelta, Timelike as _};
use radio_audio::TimeSpan;
use radio_automation::{EntryRef, EntryTiming, PlaylistEntry, air_time};
use radio_contracts::{DateTime, ItemKind};
use radio_server_core::scheduling::log_generator::{HourPlan, LogGenerator};
use radio_server_data::Clock;

use super::air::*;
use super::data::*;
use super::scenario::{JINGLES, TOPS, clock_by_name, h0, scenario_context, template_fill, to_playlist};

fn hour(k: usize) -> DateTime {
    h0() + TimeDelta::hours(k as i64)
}

fn secs(seconds: i64) -> TimeDelta {
    TimeDelta::seconds(seconds)
}

/// Des heures d'affilee, chacune chargee dans la playlist 15 minutes avant son top, comme le chargeur d'antenne.
struct Show {
    sim: AirSimulation,
    plans: Vec<HourPlan>,
    watch: TopWatch,
    /// Lignes de playlist de chaque heure chargee.
    lines: Vec<Vec<EntryRef>>,
}

impl Show {
    fn play(seed: i32, clocks: &[Arc<Clock>], forget_played: bool) -> Self {
        let mut generator = LogGenerator::new(scenario_context(seed));
        let plans: Vec<HourPlan> = (0..).zip(clocks).map(|(k, c)| generate(&mut generator, hour(k), c)).collect();
        let tops: Vec<DateTime> = (1..plans.len()).map(hour).collect();
        let mut sim = AirSimulation::new(h0());
        let mut watch = TopWatch::default();
        let mut lines = vec![sim.playlist.insert_hour(h0(), to_playlist(&plans[0]))];
        sim.engine.play_next();
        sim.run_with(*tops.last().unwrap() + secs(20), |s| {
            let next = lines.len();
            if next < plans.len() && s.now() >= hour(next) - TimeDelta::minutes(15) {
                lines.push(s.playlist.insert_hour(hour(next), to_playlist(&plans[next])));
            }
            // Les lignes jouees partent de la memoire.
            let time = s.now().naive().time();
            if forget_played && time.nanosecond() == 0 && time.num_seconds_from_midnight().is_multiple_of(600) {
                let old = s.now() - TimeDelta::minutes(20);
                s.playlist.remove_played(|e| e.ended_at_utc().is_some_and(|end| end < old));
            }
            watch.observe(s, &tops);
        });
        Show { sim, plans, watch, lines }
    }

    /// La fin reelle de l'heure `k` (ms autour du top suivant) est celle de son plan ; le top suivant part a l'heure.
    fn assert_top_after(&self, k: usize, name: &str) -> i64 {
        let top = hour(k + 1);
        let real = self.watch.end_offset[&top];
        let planned = i64::from(self.plans[k].delta_ms);
        println!("{name} {k} : plan {planned} ms, fin reelle {real} ms");
        assert!(
            (real - planned).abs() <= 1000,
            "{name} : la fin reelle de l'heure {k} est celle du plan ({planned}) : {real}"
        );
        assert_starts(&self.sim, self.lines[k + 1][0].id(), top, 50);
        real
    }

    /// Chaque ligne de l'heure `k` prevue avant le top suivant part a son heure planifiee.
    fn assert_lines_on_time(&self, k: usize, name: &str) {
        let lines = self.lines[k].iter().zip(&self.plans[k].entries);
        let (drift, title) = worst_drift(&self.sim, lines.filter(|(_, planned)| planned.scheduled_at_utc < hour(k + 1)));
        assert!(drift < 1000, "{name} : « {title} » part a {drift} ms de son heure planifiee");
    }
}

#[test]
fn generated_hour_ends_on_air_where_it_was_planned_within_the_window_of_the_next_top() {
    for name in ["MUSIQUE", "JOURNEE", "ELECTRO", "HABILLAGE"] {
        let clock = clock_by_name(name);
        let show = Show::play(11, &[clock.clone(), clock], false);
        let real = show.assert_top_after(0, name);
        assert!(real >= -5_000, "{name} : jamais plus de 5 s de trou avant le top : {real}");
        assert!(real <= 10_000, "{name} : au plus 10 s coupees en fondu par le top : {real}");
        show.assert_lines_on_time(0, name);
        assert_starts(&show.sim, show.lines[0][0].id(), h0(), 50);
    }
}

#[test]
fn six_consecutive_hours_leave_no_gap_before_a_top_and_no_top_late() {
    let names = ["JOURNEE", "JOURNEE", "ELECTRO", "HABILLAGE", "MUSIQUE", "JOURNEE", "JOURNEE"];
    let show = Show::play(23, &names.map(clock_by_name), true);
    for (k, name) in names[..6].iter().enumerate() {
        let real = show.assert_top_after(k, name);
        assert!(real >= -10_000, "aucun trou de plus de 10 s avant le top {} : {real}", k + 1);
    }
}

#[test]
fn a_condition_slot_at_a_fixed_time_plays_at_its_time_and_leaves_neither_gap_nor_orphan_marker_when_its_case_has_nothing() {
    // Creneau Condition a heure fixe 30:00 (complement ADR-0011 du 2026-11-11) : de 08:00 a 09:00 en semaine un jingle, sinon rien. L'heure de 08:00 le joue a
    // 08:30:00 ; l'heure de 09:00 n'a rien a 09:30 : le bloc d'avant finit quand meme a 30:00, la suite enchaine sans attendre un repere que personne ne porte, et les
    // tops suivants partent a l'heure.
    let cases = [when(WEEK_DAYS, 8 * 60, 9 * 60, Case::Pick(src(JINGLES))), otherwise(Case::Nothing)];
    let slots = vec![
        marker(0, 0, 1),
        pick(1, src(TOPS), Some("Top")),
        template_fill(2, 1, None),
        labelled(timed(condition(3, cases), 1, 30 * 60_000), "Jingle de la demie"),
        template_fill(4, 1, None),
    ];
    let clock = clock("CONDITION", slots);
    let show = Show::play(31, &[clock.clone(), clock.clone(), clock], false); // lundi 08:00 a Paris
    for plan in &show.plans {
        assert_eq!(problems(plan), Vec::<String>::new());
    }
    let half_past = h0() + TimeDelta::minutes(30);
    let first = &show.plans[0].entries;
    let half: Vec<usize> = (0..first.len()).filter(|i| first[*i].fixed_time_utc == Some(half_past)).collect();
    assert_eq!(half.len(), 1);
    assert_eq!(
        (first[half[0]].kind, first[half[0]].timing),
        (ItemKind::Jingle, EntryTiming::Hard),
        "08:30 : le cas vaut"
    );
    let second = &show.plans[1].entries;
    let timed: Vec<_> = second
        .iter()
        .filter(|e| e.timing != EntryTiming::Normal)
        .map(|e| e.fixed_time_utc)
        .collect();
    assert_eq!(
        timed,
        [Some(hour(1))],
        "09:30 : rien, et aucune heure fixe laissée à une autre ligne"
    );
    assert!(second.iter().all(|e| e.kind != ItemKind::Jingle));

    // Le jingle du cas part a son heure fixe.
    assert_starts(&show.sim, show.lines[0][half[0]].id(), half_past, 50);
    for k in 0..2 {
        let real = show.assert_top_after(k, "CONDITION");
        assert!(real >= -5_000, "jamais plus de 5 s de trou avant le top : {real}");
    }
    // L'heure sans contenu a 30:00 : chaque ligne part a son heure planifiee, aucune n'attend.
    show.assert_lines_on_time(1, "CONDITION");
}

// ------------------------------------------------------------------ enchainement manque (moteur)

/// Joue ces lignes depuis H0 pendant `seconds` ; rend leurs identifiants.
fn on_air(lines: Vec<PlaylistEntry>, seconds: i64) -> (AirSimulation, Vec<i64>) {
    let mut sim = AirSimulation::new(h0());
    let ids = lines.into_iter().map(|l| sim.playlist.append(l).id()).collect();
    sim.engine.play_next();
    sim.run_until(h0() + secs(seconds));
    (sim, ids)
}

#[test]
fn next_starts_as_soon_as_a_player_frees_up_when_every_player_was_busy_at_the_segue() {
    // Titre en fondu de 4 s, puis deux jingles « sur intro » (le suivant part 0,3 s apres eux) : au segue du second, les trois players sont pris (fondu du titre, fondu du
    // premier jingle, second jingle qui joue encore 7,7 s de fin). Le top attendait la fin du second jingle (8 s) ; il part des qu'un player se libere, a la fin du fondu
    // du premier jingle.
    let lines = vec![
        segue(line("Titre", ItemKind::Music, 20_000), 16_000, 4_000),
        segue(line("Jingle 1", ItemKind::Jingle, 8_000), 300, 1_000),
        segue(line("Jingle 2", ItemKind::Jingle, 8_000), 300, 0),
        line("Top", ItemKind::Id, 5_000),
        line("Suite", ItemKind::Music, 30_000),
    ];
    let (sim, ids) = on_air(lines, 30);
    assert_starts(&sim, ids[0], h0(), 50);
    assert!(sim.start_of(ids[1]).is_some());
    assert_starts(&sim, ids[2], h0().add_ms(16_300), 50);
    // Le player du premier jingle se libere a la fin de son fondu : le top part la, pas 7,7 s plus tard.
    assert_starts(&sim, ids[3], h0().add_ms(16_000 + 300 + 1_000), 100);
}

#[test]
fn soft_marker_due_during_the_outro_starts_at_its_time_not_at_the_end_of_the_line() {
    // Regle unique (`air_time::next_start_at`) : un repere souple part au segue de la ligne, jamais avant son heure. Segue a +60 s, heure souple a +65 s, fin du titre a
    // +70 s : le repere part a +65 s (il partait a +70 s, a la fin du titre).
    let due = h0() + secs(65);
    let soft = with(line("Jingle souple", ItemKind::Jingle, 5_000), |l| {
        (l.timing, l.fixed_time_utc) = (EntryTiming::Soft, Some(due));
    });
    let lines = vec![
        segue(line("Titre", ItemKind::Music, 70_000), 60_000, 0),
        soft,
        line("Suite", ItemKind::Music, 30_000),
    ];
    let (sim, ids) = on_air(lines, 80);
    assert_starts(&sim, ids[1], due, 50);
    assert_starts(&sim, ids[2], h0() + secs(70), 50);
    let expected = air_time::next_start_at(h0(), TimeSpan::from_secs(60), EntryTiming::Soft, Some(due));
    assert_eq!(expected, due, "le moteur suit la regle partagee");
}
