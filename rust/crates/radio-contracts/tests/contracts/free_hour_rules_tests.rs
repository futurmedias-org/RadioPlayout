//! Regles partagees de l'heure libre (contrat 1.29) : le compte des lignes de l'heure suivante qui ne passent pas (le chargeur
//! d'antenne et le bandeau du poste utilisent la meme regle), la duree affichee et les phrases pour l'operateur.

use chrono::TimeDelta;
use radio_contracts::free_hour_rules::*;
use radio_contracts::{DateTime, contract_version};

use crate::utc;

fn y(seconds: i64) -> DateTime {
    utc(2026, 11, 11, 20, 0, 0).add_ms(seconds * 1000)
}

#[test]
fn the_lines_whose_next_should_already_have_started_do_not_pass() {
    // Top 8 s, jingle 30 s, titre 177 s, titre 200 s.
    let hour = [(y(0), 8_000), (y(8), 30_000), (y(38), 177_000), (y(215), 200_000)];
    for (seconds, expected) in [
        (0, 0),   // a l'heure : rien ne saute
        (4, 0),   // pendant le top : le top part, sans son heure fixe
        (8, 1),   // pile a la fin du top : le jingle part
        (200, 2), // 21:03:20 : le titre prevu a cet instant (parti a +00:38) part, le top et le jingle sautent
        (215, 3),
        (414, 3), // pendant le dernier titre
        (415, 4), // fin du dernier titre : toute l'heure est couverte
        (4000, 4),
    ] {
        assert_eq!(expired_count(&hour, y(seconds)), expected, "+{seconds} s");
    }
}

#[test]
fn an_empty_hour_and_lines_without_length_are_handled() {
    assert_eq!(expired_count(&[], y(0)), 0);
    assert_eq!(
        expired_count(&[(y(0), 0)], y(0)),
        1,
        "une ligne sans duree est finie des son depart"
    );
    assert_eq!(expired_count(&[(y(0), -5)], y(-1)), 0);
}

#[test]
fn the_length_reads_in_minutes_and_seconds() {
    for (ms, expected) in [(3_800_000, "63:20"), (3_480_000, "58:00"), (7_355_000, "122:35"), (59_600, "1:00")] {
        assert_eq!(length(TimeDelta::milliseconds(ms)), expected);
    }
}

#[test]
fn the_sentences_say_what_will_happen_in_the_operator_s_words() {
    let long = TimeDelta::seconds(3800);
    let resume = Some("21:03:20");
    assert_eq!(
        overrun(long, "21:03:20"),
        "Heure libre : elle dure 63:20 et passera en entier. L'heure suivante reprendra à 21:03:20, sur ce qui est prévu à cet instant."
    );
    assert_eq!(
        banner(long, "21 h", resume, Some("Artiste — Titre"), &["Top", "Jingle"], 14, false),
        "Heure libre : elle dure 63:20 et passera en entier. L'heure de 21 h reprendra à 21:03:20 sur « Artiste — Titre » ; 2 lignes de 21 h ne passeront pas (« Top », « Jingle »)."
    );
    let title = Some("Titre");
    assert!(banner(long, "21 h", resume, title, &["Top"], 14, false).ends_with("; 1 ligne de 21 h ne passera pas (« Top »)."));
    assert!(
        banner(long, "21 h", resume, title, &["A", "B", "C", "D", "E", "F"], 14, false)
            .ends_with("6 lignes de 21 h ne passeront pas (« A », « B », « C », « D », 2 autres).")
    );
    let none: &[&str] = &[];
    assert!(
        banner(long, "21 h", resume, None, none, 0, false).ends_with("L'heure de 21 h reprendra à 21:03:20."),
        "heure suivante pas encore generee"
    );
    assert_eq!(
        banner(TimeDelta::minutes(58), "21 h", None, None, none, 14, false),
        "Heure libre : elle dure 58:00 et passera en entier. L'heure de 21 h partira à son heure."
    );
    assert!(
        banner(long, "21 h", resume, None, &["A", "B"], 2, false)
            .ends_with("Elle couvre toute l'heure de 21 h : aucune de ses 2 lignes ne passera.")
    );
    assert!(
        banner(long, "21 h", resume, None, none, 9, true)
            .ends_with("L'heure de 21 h, libre elle aussi, partira à la suite, à 21:03:20, en entier.")
    );
    const { assert!(FIRST_CONTRACT_MINOR <= contract_version::MINOR) };
}
