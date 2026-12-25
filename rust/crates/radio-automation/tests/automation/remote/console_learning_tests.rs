//! Signatures masquees, reconnaissance (fronts, anti-rebond, flux brut, declencheurs types du protocole decode), apprentissage par l'exemple, numerotation des faders.

use radio_automation::remote::ConsoleFraming::{Blocks16, Dhd, Raw};
use radio_automation::remote::*;
use radio_automation::*;
use radio_contracts::DateTime;

use super::{block, hex};
use crate::common::secs;

fn t0() -> DateTime {
    DateTime::utc(2026, 9, 24, 10, 0, 0)
}

fn after(seconds: f64) -> DateTime {
    t0().plus(secs(seconds))
}

fn frame(bytes: Vec<u8>, seconds: f64, framing: ConsoleFraming) -> ConsoleFrame {
    ConsoleFrame {
        utc: after(seconds),
        bytes,
        framing,
    }
}

fn signature(bytes: &[u8]) -> ConsoleSignature {
    ConsoleSignature::new(bytes, None).unwrap()
}

// Trames de reference : faders, battement, mesureur (charge variable), touche.
fn fader(number: u8, open: bool) -> Vec<u8> {
    block(2, 0x110E_0001, &[number, u8::from(open)])
}

fn keep_alive() -> Vec<u8> {
    block(0, 1, &[])
}

fn meter(level: u8) -> Vec<u8> {
    block(4, 0x2200_0010, &[0, level, 0, level])
}

fn button() -> Vec<u8> {
    block(1, 0x110F_0007, &[1])
}

fn toggle(key: &str) -> ConsoleTrigger {
    ConsoleTrigger::learned(key, signature(&fader(1, true)), Some(signature(&fader(1, false))))
}

fn learned(key: &str, on: &[u8]) -> ConsoleTrigger {
    ConsoleTrigger::learned(key, signature(on), None)
}

/// Fronts reconnus : cle et sens.
fn feed(matcher: &ConsoleMatcher, bytes: &[u8], seconds: f64) -> Vec<(String, bool)> {
    let edges = matcher.feed(bytes, after(seconds));
    assert!(edges.iter().all(|e| e.utc == after(seconds)));
    edges.into_iter().map(|e| (e.key, e.is_on)).collect()
}

fn edge(key: &str, is_on: bool) -> [(String, bool); 1] {
    [(key.to_owned(), is_on)]
}

#[test]
fn signature_matches_exactly_or_on_masked_bytes_and_parses_back() {
    let on = fader(1, true);
    let exact = signature(&on);
    assert!(exact.matches(&on));
    assert!(!exact.matches(&fader(2, true)));
    assert!(!exact.matches(&on[..15]), "longueur differente");
    assert!(exact.is_exact());
    assert!(exact.hex().starts_with("02 00 11 0E 00 01 01 01"));

    let any_channel = exact.ignoring(6);
    assert!(any_channel.matches(&fader(2, true)), "l'octet 6 est indifferent");
    assert!(!any_channel.matches(&fader(1, false)));
    assert!(!any_channel.is_exact());

    let parsed = ConsoleSignature::parse(&any_channel.compact_hex(), Some(&any_channel.mask_hex())).unwrap();
    assert_eq!(parsed, any_channel);
    assert_eq!(
        ConsoleSignature::try_parse(Some("0102"), Some("FF")),
        None,
        "masque de longueur differente"
    );
    assert_eq!(ConsoleSignature::try_parse(Some(""), None), None);
    let dead = signature(&[0xDE, 0xAD]);
    assert_eq!(dead.index_in(&[1, 0xDE, 0xAD, 2], 0), Some(1));
    assert_eq!(dead.index_in(&[1, 0xDE, 0xAD, 2], 2), None);
}

#[test]
fn matcher_emits_one_edge_per_transition_and_ignores_bounces_under_50_ms() {
    let matcher = ConsoleMatcher::new([toggle("f1")], Blocks16);
    let (on, off) = (fader(1, true), fader(1, false));
    let edges = matcher.feed(&on, t0());
    let expected = ConsoleEdge {
        key: "f1".to_owned(),
        is_on: true,
        utc: t0(),
    };
    assert_eq!(edges, [expected]);
    assert!(
        feed(&matcher, &on, 1.0).is_empty(),
        "etat deja connu : la console repete, ce n'est pas un front"
    );
    assert!(feed(&matcher, &keep_alive(), 1.5).is_empty());
    assert_eq!(feed(&matcher, &off, 2.0), edge("f1", false));
    assert!(feed(&matcher, &on, 2.01).is_empty(), "rebond a 10 ms de la transition precedente");
    assert!(feed(&matcher, &off, 2.5).is_empty(), "etat deja connu");
    let edges = matcher.feed(&on, after(3.0));
    assert_eq!(edges.iter().map(ConsoleEdge::edge).collect::<Vec<_>>(), ["up"]);
}

#[test]
fn matcher_pulse_trigger_fires_on_every_press_after_the_debounce_window() {
    let matcher = ConsoleMatcher::new([learned("btn", &button())], Blocks16);
    assert_eq!(feed(&matcher, &button(), 0.0), edge("btn", true));
    assert!(feed(&matcher, &button(), 0.02).is_empty());
    assert_eq!(feed(&matcher, &button(), 0.1), edge("btn", true));
    let why = "pas de signature de relachement : jamais de front descendant";
    assert!(feed(&matcher, &fader(1, false), 0.2).is_empty(), "{why}");
}

#[test]
fn matcher_reloads_triggers_and_forgets_removed_states() {
    let matcher = ConsoleMatcher::new([toggle("f1")], Blocks16);
    assert_eq!(feed(&matcher, &fader(1, true), 0.0), edge("f1", true));
    matcher.set_triggers([learned("f2", &fader(2, true))]);
    assert!(feed(&matcher, &fader(1, true), 1.0).is_empty(), "le declencheur f1 n'existe plus");
    assert_eq!(feed(&matcher, &fader(2, true), 1.0), edge("f2", true));
    assert_eq!(matcher.triggers().len(), 1);
}

#[test]
fn matcher_raw_mode_finds_patterns_across_reads_and_orders_hits_by_position() {
    let triggers = [learned("a", &[0xDE, 0xAD, 0xBE, 0xEF]), learned("b", &[0xCA, 0xFE])];
    let matcher = ConsoleMatcher::new(triggers, Raw);
    assert!(feed(&matcher, &[0x01, 0x02, 0xDE, 0xAD], 0.0).is_empty(), "motif incomplet");
    assert_eq!(feed(&matcher, &[0xBE, 0xEF, 0x03], 0.1), edge("a", true));
    assert!(
        feed(&matcher, &[0x00], 0.2).is_empty(),
        "une occurrence deja vue ne compte pas deux fois"
    );
    let both = feed(&matcher, &[0xCA, 0xFE, 0x00, 0xDE, 0xAD, 0xBE, 0xEF], 1.0);
    assert_eq!(both, [edge("b", true), edge("a", true)].concat());
}

#[test]
fn learn_session_filters_baseline_noise_and_learns_a_toggle_in_two_steps() {
    let mut session = LearnSession::default();
    session.start(t0());
    assert_eq!(session.phase(), LearnPhase::Baseline);
    assert_eq!(session.baseline_ends_utc(), after(2.0));
    for bytes in [keep_alive(), meter(10), keep_alive(), meter(12), meter(11)] {
        assert!(!session.feed(&frame(bytes, 0.0, Blocks16)));
    }
    assert_eq!(session.baseline_frames(), 5);

    session.begin_gesture();
    let mut hears = |bytes: Vec<u8>, seconds: f64| session.feed(&frame(bytes, seconds, Blocks16));
    assert!(!hears(keep_alive(), 0.0), "trame identique au bruit");
    assert!(!hears(meter(42), 0.0), "famille a charge variable vue pendant l'ecoute");
    assert!(hears(fader(1, true), 2.3));
    assert!(!hears(fader(1, true), 2.4), "deja candidate");
    assert!(
        hears(button(), 2.5),
        "une seconde trame nouvelle (LED, afficheur) est aussi candidate"
    );
    assert_eq!(session.first_candidate_utc(), Some(after(2.3)));
    assert_eq!(session.candidates().len(), 2);

    assert_eq!(session.next_step(), [signature(&fader(1, true)), signature(&button())]);
    assert!(session.candidates().is_empty());
    assert_eq!(session.step(), 2);

    // Fermeture : l'etat « ouvert » repete n'est plus une nouveaute, la trame de fermeture l'est.
    session.begin_gesture();
    assert!(!session.feed(&frame(fader(1, true), 0.0, Blocks16)));
    assert!(session.feed(&frame(fader(1, false), 5.2, Blocks16)));
    assert_eq!(session.next_step(), [signature(&fader(1, false))]);
}

#[test]
fn seed_baseline_keeps_repeated_beats_and_continuous_meters_but_not_isolated_gestures() {
    let mut recent = vec![keep_alive(); 3];
    recent.extend(vec![fader(1, true); 2]); // le fader a ete manipule deux fois dans la minute
    recent.extend((0..12).map(|i| meter(i % 4))); // mesureur nourri en continu, quatre charges
    recent.extend((0..3).map(|i| block(1, 0x110F_0007, &[i]))); // trois touches d'une meme famille
    let recent: Vec<_> = recent.into_iter().map(|b| frame(b, 0.0, Blocks16)).collect();
    let mut session = LearnSession::default();
    session.seed_baseline(&recent, LearnSession::MIN_REPEATS);
    assert!(session.is_noise(&keep_alive()));
    assert!(
        !session.is_noise(&fader(1, true)),
        "deux passages seulement : un geste, pas un battement"
    );
    assert!(session.is_noise(&meter(99)), "famille de mesureur");
    assert!(
        !session.is_noise(&block(1, 0x110F_0007, &[9])),
        "trois touches ne font pas un mesureur"
    );
    assert!(session.noise_count() > 0);
}

// ------------------------------------------------------------------ declencheurs types (protocole decode)

const METERS: &str = "FD 0E 50 00 80 BD DB DD 80 BA 6B A6 80 BA 6B A6";
const FADER_VALUE: &str = "FD 06 C8 02 03 44 00 12";

fn state(fader: u8, state: u16) -> Vec<u8> {
    let [high, low] = state.to_be_bytes();
    vec![0xFD, 0x06, 0xC9, fader, high, low, 0x00, 0x0C]
}

fn key(id: u16, pressed: bool) -> Vec<u8> {
    let [high, low] = id.to_be_bytes();
    vec![0xFD, 0x04, 0x47, high, low, u8::from(pressed)]
}

#[test]
fn typed_fader_on_air_trigger_fires_on_rising_and_falling_edges_of_the_on_air_bit() {
    let matcher = ConsoleMatcher::new([ConsoleTrigger::for_fader("f2", 2, true, true)], Blocks16);
    assert!(feed(&matcher, &hex(METERS), 0.0).is_empty(), "les mesureurs ne declenchent jamais");
    assert!(feed(&matcher, &state(3, 0x6028), 0.0).is_empty(), "un autre fader");
    assert_eq!(feed(&matcher, &state(2, 0x6028), 1.0), edge("f2", true));
    assert!(
        feed(&matcher, &state(2, 0x6028), 2.0).is_empty(),
        "le meme message ne declenche pas deux fois"
    );
    assert_eq!(
        feed(&matcher, &state(2, 0x2028), 3.0),
        edge("f2", false),
        "fader referme, voie encore ON"
    );
    assert!(feed(&matcher, &state(2, 0x0028), 4.0).is_empty(), "OFF apres ferme : deja relache");
    assert_eq!(feed(&matcher, &state(2, 0x6028), 5.0), edge("f2", true));
    assert_eq!(
        feed(&matcher, &state(2, 0x0028), 6.0),
        edge("f2", false),
        "OFF direct depuis l'antenne"
    );
    assert!(feed(&matcher, &hex(FADER_VALUE), 7.0).is_empty(), "la valeur C8 est informative");
}

#[test]
fn typed_trigger_with_unknown_state_releases_on_a_closed_message_and_debounces() {
    let matcher = ConsoleMatcher::new([ConsoleTrigger::for_fader("f1", 1, true, true)], Blocks16);
    assert_eq!(
        feed(&matcher, &state(1, 0x2028), 0.0),
        edge("f1", false),
        "etat inconnu → ferme : un STOP inoffensif"
    );
    assert!(
        feed(&matcher, &state(1, 0x6028), 0.02).is_empty(),
        "rebond a 20 ms de la transition precedente"
    );
    assert!(feed(&matcher, &state(1, 0x0028), 1.0).is_empty(), "deja ferme");
    assert_eq!(feed(&matcher, &state(1, 0x6028), 2.0), edge("f1", true));
    assert!(feed(&matcher, &state(1, 0x0028), 2.01).is_empty(), "rebond");
    assert_eq!(feed(&matcher, &state(1, 0x0028), 3.0), edge("f1", false));
}

#[test]
fn typed_fader_on_trigger_follows_the_on_bit_and_pulse_triggers_only_fire_on_activation() {
    let on = ConsoleTrigger::for_fader("on2", 2, false, true);
    let pulse = ConsoleTrigger::for_fader("pulse2", 2, true, false);
    let matcher = ConsoleMatcher::new([on, pulse], Blocks16);
    let why = "ON allume, fader ferme : l'impulsion ne fait rien d'un etat ferme";
    assert_eq!(feed(&matcher, &state(2, 0x2028), 0.0), edge("on2", true), "{why}");
    assert_eq!(
        feed(&matcher, &state(2, 0x6028), 1.0),
        edge("pulse2", true),
        "ON deja connu ; le fader s'ouvre"
    );
    let why = "fermeture : pas de relachement pour une impulsion, ON inchange";
    assert!(feed(&matcher, &state(2, 0x2028), 2.0).is_empty(), "{why}");
    assert_eq!(feed(&matcher, &state(2, 0x0028), 3.0), edge("on2", false));
    let mut both = feed(&matcher, &state(2, 0x6028), 4.0);
    both.sort();
    assert_eq!(both, [edge("on2", true), edge("pulse2", true)].concat());
}

#[test]
fn typed_key_trigger_fires_on_press_and_release_and_learned_rules_keep_working_alongside() {
    let typed = ConsoleTrigger::for_key("k", 0x0123, true);
    let old = toggle("old");
    assert!(typed.has_release() && typed.is_typed());
    assert!(old.has_release());
    assert!(!learned("btn", &button()).has_release());

    let matcher = ConsoleMatcher::new([typed, old], Blocks16);
    assert_eq!(feed(&matcher, &key(0x0123, true), 0.0), edge("k", true));
    assert!(feed(&matcher, &key(0x0123, true), 1.0).is_empty(), "appui repete sans relachement");
    assert!(feed(&matcher, &key(0x0124, false), 1.5).is_empty(), "une autre touche");
    assert_eq!(feed(&matcher, &key(0x0123, false), 2.0), edge("k", false));
    let why = "les regles apprises continuent de fonctionner";
    assert_eq!(feed(&matcher, &fader(1, true), 3.0), edge("old", true), "{why}");
    assert_eq!(feed(&matcher, &fader(1, false), 4.0), edge("old", false));

    let on_key = ConsoleKey::on_key_id(2).unwrap();
    let pulse = ConsoleMatcher::new([ConsoleTrigger::for_key("p", on_key.into(), false)], Blocks16);
    assert_eq!(feed(&pulse, &key(0x000F, true), 0.0), edge("p", true));
    assert!(
        feed(&pulse, &key(0x000F, false), 1.0).is_empty(),
        "impulsion : le relachement ne compte pas"
    );
    assert_eq!(feed(&pulse, &key(0x000F, true), 2.0), edge("p", true), "chaque appui agit");
}

#[test]
fn learn_session_in_dhd_mode_treats_meters_and_fader_values_as_noise_even_at_new_levels() {
    let mut session = LearnSession::new(Dhd, LearnSession::DEFAULT_BASELINE_DURATION);
    session.start(t0());
    session.feed(&frame(hex(METERS), 0.0, Dhd));
    session.begin_gesture();
    let mut hears = |bytes: Vec<u8>, seconds: f64| session.feed(&frame(bytes, seconds, Dhd));
    let louder = hex("FD 0E 50 00 80 D1 FD 1F 80 BA 6B A6 80 BA 6B A6");
    assert!(!hears(louder, 2.1), "mesureurs a un niveau jamais vu : du bruit quand meme");
    assert!(!hears(hex(FADER_VALUE), 2.2), "valeur de fader : informative");
    let why = "une touche de la section centrale s'apprend encore par l'exemple";
    assert!(hears(key(0x0123, true), 2.3), "{why}");
    let learned: Vec<_> = session.next_step().iter().map(ConsoleSignature::hex).collect();
    assert_eq!(learned, ["FD 04 47 01 23 01"]);
}

#[test]
fn channel_inference_from_faders_1_and_2_proposes_faders_3_to_16() {
    use channel_inference::{detect, propose_all};
    let first = signature(&fader(1, true));
    let field = detect(&first, &signature(&fader(2, true))).unwrap();
    assert_eq!((field.byte_index, field.step, field.base_value), (6, 1, 1));
    let proposals = propose_all(&first, &field, 3..=16);
    assert_eq!(proposals.iter().map(|(c, _)| *c).collect::<Vec<_>>(), (3..=16).collect::<Vec<_>>());
    for (channel, s) in &proposals {
        assert_eq!(s.bytes(), fader(*channel as u8, true));
    }

    let why = "un seul octet differe aussi, meme si ce n'est pas la voie : l'operateur juge";
    assert!(detect(&first, &signature(&fader(1, false))).is_some(), "{why}");
    assert_eq!(detect(&first, &signature(&fader(2, false))), None, "deux octets different");
    assert_eq!(detect(&first, &first), None, "aucune difference");
    assert_eq!(detect(&first, &signature(&[1, 2])), None, "longueurs differentes");

    let high = signature(&block(1, 0x110E_0001, &[0xF0]));
    let wide = detect(&high, &signature(&block(1, 0x110E_0001, &[0xF4]))).unwrap();
    assert_eq!(wide.step, 4);
    let why = "au-dela de 255 la numerotation s'arrete (voies 3 et 4 seulement : 248, 252)";
    assert_eq!(propose_all(&high, &wide, 3..=16).len(), 2, "{why}");
}
