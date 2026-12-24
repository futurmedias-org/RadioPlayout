//! En-tête d'un écran dans l'heure (`ScreenGroupsTests`) ; les en-têtes calculés par la vue se testent avec le poste.

use radio_contracts::screen_group_text::header;

#[test]
fn screen_header_text_is_the_name_in_capitals_and_the_air_time_of_the_group() {
    assert_eq!(header("Ecran pub H15", 95_000), "ECRAN PUB H15 · 1:35");
    assert_eq!(header("Écran pub H45", 79_600), "ÉCRAN PUB H45 · 1:20", "arrondi a la seconde");
    assert_eq!(header("", 5_000), "ÉCRAN · 0:05");
}
