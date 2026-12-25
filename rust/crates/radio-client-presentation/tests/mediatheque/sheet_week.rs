//! Masque de diffusion de la fiche : l'en-tete d'un jour ouvre ou ferme toute la colonne et dit ce qu'il fera ; sans le droit de modifier, il le dit aussi.

use std::rc::Rc;

use radio_client_presentation::view_models::MediaDetailViewModel;
use radio_contracts::UserRole;

use crate::{
    library::Library,
    support::{run, run_with},
};

fn column(sheet: &MediaDetailViewModel, day: i32) -> Vec<bool> {
    let cells = sheet.all_week_cells().filter(|cell| cell.day_of_week == day);
    cells.map(|cell| cell.is_on.get()).collect()
}

fn mask(sheet: &MediaDetailViewModel) -> Vec<bool> {
    sheet.all_week_cells().map(|cell| cell.is_on.get()).collect()
}

fn labels(sheet: &MediaDetailViewModel) -> Vec<&'static str> {
    sheet.week_days.iter().map(|day| day.label()).collect()
}

const DAYS: [&str; 7] = ["Lun", "Mar", "Mer", "Jeu", "Ven", "Sam", "Dim"];

fn open(l: &Library) -> Rc<MediaDetailViewModel> {
    l.sheet_from("Gold", &[]).0
}

#[test]
fn a_click_on_a_day_header_opens_or_closes_the_whole_column_and_the_header_says_what_it_will_do() {
    let l = Library::new();
    let sheet = open(&l);
    run(&sheet.all_week_command);
    assert_eq!(labels(&sheet), DAYS);
    let wednesday = &sheet.week_days[2];
    assert_eq!(wednesday.hint(), "Mercredi : fermer les 24 heures");

    run_with(&sheet.toggle_week_day_command, wednesday.day_of_week);
    assert_eq!(column(&sheet, 3), [false; 24], "le mercredi entier passe hors diffusion");
    let closed = mask(&sheet).into_iter().filter(|is_on| !is_on).count();
    assert_eq!(closed, 24, "les autres jours ne bougent pas");
    assert_eq!(sheet.week_summary(), "144/168 heures diffusables");
    assert!(sheet.is_dirty(), "comme une case, le masque s'enregistre avec la fiche");
    assert_eq!(
        wednesday.hint(),
        "Mercredi : ouvrir les 24 heures",
        "le libelle dit le prochain effet"
    );

    // Une colonne en partie ouverte s'ouvre entierement au clic suivant.
    sheet.week_rows[8].cells[2].is_on.set(true);
    run_with(&sheet.toggle_week_day_command, wednesday.day_of_week);
    assert_eq!(column(&sheet, 3), [true; 24]);
}

#[test]
fn without_the_right_to_edit_the_day_headers_are_plain_labels_out_of_the_tab_order_that_say_why() {
    let l = Library::of_role(UserRole::Observer);
    let sheet = open(&l);
    assert!(!sheet.can_edit(), "un observateur ne programme pas");
    let before = mask(&sheet);
    assert!(before.contains(&true), "un clic qui agirait fermerait des heures ouvertes");
    assert_eq!(labels(&sheet), DAYS);
    assert!(sheet.week_days.iter().all(|day| !day.can_edit));
    assert_eq!(
        sheet.week_days[0].hint(),
        "Lundi : lecture seule, votre compte ne peut pas modifier le masque de diffusion"
    );
    run_with(&sheet.toggle_week_day_command, 1);
    assert_eq!(mask(&sheet), before, "le clic sur l'en-tete ne change rien");
}
